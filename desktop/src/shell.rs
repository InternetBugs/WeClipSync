use crate::{
    clipboard::Desktop,
    file_panel::{self, Selection},
    settings,
};
use serde::{Deserialize, Serialize};
use std::{fs, path::PathBuf, sync::Arc, time::Duration};
use tao::{
    dpi::LogicalSize,
    event::{Event, StartCause, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Window, WindowBuilder},
};
use tokio::sync::{mpsc, watch};
use tray_icon::{
    TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
};
use weclipsync_core::{Command, FileAction, Policy, Status, TransferPhase};
use wry::{WebContext, WebView, WebViewBuilder};

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Deserialize)]
#[serde(tag = "action", rename_all = "camelCase")]
enum Action {
    Ready,
    Issue,
    Join { code: String },
    Confirm,
    Cancel,
    Retry,
    Pause,
    Autostart { enabled: bool },
    Exclude { names: String },
    Show,
    PickFile,
    ClearFile,
    SendFile { target: String },
    AcceptFile { token: String },
    CancelFile { token: String },
    Trust { peer: String, enabled: bool },
    CopyTarget { peer: Option<String> },
    OpenDownloads,
    Quit,
}

enum Message {
    Action(Action),
    Updated(Box<Status>),
    Drop(Vec<PathBuf>),
    Drag(bool),
    Stopped,
}

#[derive(Serialize)]
struct View {
    selection: Option<Selection>,
    status: Status,
    policy: Policy,
    autostart: bool,
    device: String,
    notice: Option<String>,
}

struct App {
    view: View,
    directory: PathBuf,
    policy: watch::Sender<Policy>,
    commands: mpsc::UnboundedSender<Command>,
    pause: MenuItem,
    send_file: MenuItem,
    window: Window,
    webview: WebView,
}

impl App {
    fn render(&self) {
        let button = if self.view.policy.paused {
            "恢复同步"
        } else {
            "暂停同步"
        };
        self.pause.set_text(button);
        self.send_file
            .set_enabled(file_panel::available(&self.view.status, &self.view.policy));
        if let Ok(state) = serde_json::to_string(&self.view) {
            let _ = self
                .webview
                .evaluate_script(&format!("window.render?.({state})"));
        }
    }

    fn show(&self) {
        self.window.set_visible(true);
        self.window.set_minimized(false);
        self.window.set_focus();
    }

    fn update(&mut self, policy: Policy) {
        // A pause takes effect immediately even if the settings file cannot be saved.
        if settings::save(&self.directory, &policy).is_err() {
            self.view.notice = Some("设置仅在本次运行生效，请检查目录权限。".into());
        }
        self.policy.send_replace(policy.clone());
        self.view.policy = policy;
    }

    fn select(&mut self, paths: Vec<PathBuf>) {
        if !file_panel::available(&self.view.status, &self.view.policy) {
            self.view.notice = Some("请先配对设备并恢复同步，等待当前传输结束。".into());
        } else {
            self.view.selection = None;
            match Selection::from_paths(paths) {
                Ok(file) => {
                    self.view.selection = Some(file);
                    self.view.notice = None;
                }
                Err(reason) => self.view.notice = Some(reason),
            }
        }
        self.show();
    }

    fn action(&mut self, action: Action) {
        self.view.notice = None;
        let command = match action {
            Action::PickFile => {
                self.show();
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("选择要发送的文件")
                    .set_parent(&self.window)
                    .pick_file()
                {
                    self.select(vec![path]);
                }
                None
            }
            Action::ClearFile => {
                self.view.selection = None;
                None
            }
            Action::SendFile { target } => {
                if !file_panel::available(&self.view.status, &self.view.policy) {
                    self.view.notice = Some("请等待当前操作完成。".into());
                    None
                } else if let Some(selected) = self.view.selection.take() {
                    match selected.send(target) {
                        Ok(action) => Some(Command::File(action)),
                        Err(reason) => {
                            self.view.notice = Some(reason);
                            None
                        }
                    }
                } else {
                    None
                }
            }
            Action::AcceptFile { token } => Some(Command::File(FileAction::Accept(token))),
            Action::CancelFile { token } => Some(Command::File(FileAction::Cancel(token))),
            Action::Trust { peer, enabled } => {
                let mut policy = self.view.policy.clone();
                policy.trusted_senders.retain(|id| id != &peer);
                if enabled && self.view.status.peers.iter().any(|d| d.id == peer) {
                    policy.trusted_senders.push(peer);
                }
                self.update(policy);
                None
            }
            Action::CopyTarget { peer } => {
                let mut policy = self.view.policy.clone();
                policy.copy_target =
                    peer.filter(|id| self.view.status.peers.iter().any(|d| d.id == *id));
                self.update(policy);
                None
            }
            Action::OpenDownloads => {
                if file_panel::show_folder(&self.view.status, &self.view.policy).is_err() {
                    self.view.notice = Some("无法打开接收文件夹。".into());
                }
                None
            }
            Action::Show => {
                self.show();
                None
            }
            Action::Ready => None,
            Action::Issue => Some(Command::Issue),
            Action::Join { code } => {
                if code.len() == 6 && code.bytes().all(|n| n.is_ascii_digit()) {
                    Some(Command::Join(code))
                } else {
                    self.view.notice = Some("请输入六位数字。".into());
                    None
                }
            }
            Action::Confirm => Some(Command::Confirm),
            Action::Cancel => Some(Command::Cancel),
            Action::Retry => Some(Command::Retry),
            Action::Quit => Some(Command::Stop),
            Action::Pause => {
                let mut policy = self.view.policy.clone();
                policy.paused = !policy.paused;
                self.update(policy);
                None
            }
            Action::Exclude { names } => {
                let mut policy = self.view.policy.clone();
                policy.excluded_apps = names
                    .split([',', '，', '\n'])
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(str::to_owned)
                    .collect();
                self.update(policy);
                None
            }
            Action::Autostart { enabled } => {
                let result = settings::launcher().and_then(|launcher| {
                    if enabled {
                        launcher.enable()?;
                    } else {
                        launcher.disable()?;
                    }
                    Ok(launcher.is_enabled()?)
                });
                match result {
                    Ok(value) if value == enabled => self.view.autostart = value,
                    _ => self.view.notice = Some("登录启动设置失败，请检查系统权限。".into()),
                }
                None
            }
        };
        if let Some(command) = command
            && self.commands.send(command).is_err()
        {
            self.view.notice = Some("同步进程已停止，请重新打开应用。".into());
        }
        self.render();
    }
}

fn decode_png_rgba(bytes: &[u8]) -> (Vec<u8>, u32, u32) {
    let image = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
        .expect("embedded PNG icon is valid")
        .into_rgba8();
    let (width, height) = image.dimensions();
    (image.into_raw(), width, height)
}

fn window_icon_rgba() -> (Vec<u8>, u32, u32) {
    decode_png_rgba(include_bytes!("../assets/icon-128.png"))
}

fn tray_icon_rgba() -> (Vec<u8>, u32, u32) {
    #[cfg(target_os = "macos")]
    {
        decode_png_rgba(include_bytes!("../assets/tray-template-44.png"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        decode_png_rgba(include_bytes!("../assets/tray-color-64.png"))
    }
}

#[cfg(target_os = "macos")]
fn edit_menu() -> Result<Menu> {
    use tray_icon::menu::Submenu;
    let edit = Submenu::with_items(
        "编辑",
        true,
        &[
            &PredefinedMenuItem::undo(None),
            &PredefinedMenuItem::redo(None),
            &PredefinedMenuItem::separator(),
            &PredefinedMenuItem::cut(None),
            &PredefinedMenuItem::copy(None),
            &PredefinedMenuItem::paste(None),
            &PredefinedMenuItem::select_all(None),
        ],
    )?;
    let menu = Menu::with_items(&[&Submenu::new("WeClipSync", true), &edit])?;
    menu.init_for_nsapp();
    Ok(menu)
}

pub fn launch() -> Result<()> {
    let directory = dirs::data_local_dir()
        .ok_or("用户数据目录不可用")?
        .join("WeClipSync");
    fs::create_dir_all(&directory)?;
    let lock = fs::OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(directory.join("app.lock"))?;
    if lock.try_lock().is_err() {
        fs::write(directory.join("show"), b"")?;
        return Ok(());
    }
    let _ = fs::remove_file(directory.join("show"));
    let mut policy = settings::load(&directory).unwrap_or_else(|_| Policy {
        paused: true,
        ..Policy::default()
    });
    policy.download_dir = dirs::download_dir().map(|dir| dir.join("WeClipSync"));
    let platform = if cfg!(windows) { "Windows" } else { "Mac" };
    let device = format!("WeClipSync · {platform}");
    let autostart = settings::launcher()
        .and_then(|v| Ok(v.is_enabled()?))
        .unwrap_or(false);
    let background = std::env::args().any(|arg| arg == "--background");

    let event_loop = EventLoopBuilder::<Message>::with_user_event().build();
    #[cfg(target_os = "macos")]
    let event_loop = {
        use tao::platform::macos::{ActivationPolicy, EventLoopExtMacOS};
        let mut event_loop = event_loop;
        event_loop.set_activation_policy(ActivationPolicy::Accessory);
        event_loop
    };
    let (icon_rgba, icon_w, icon_h) = window_icon_rgba();
    let window = WindowBuilder::new()
        .with_title("WeClipSync")
        .with_inner_size(LogicalSize::new(450, 594))
        .with_min_inner_size(LogicalSize::new(350, 425))
        .with_visible(!background)
        .with_focused(!background)
        .with_window_icon(Some(tao::window::Icon::from_rgba(icon_rgba, icon_w, icon_h)?))
        .build(&event_loop)?;

    let ipc = event_loop.create_proxy();
    let drag = event_loop.create_proxy();
    let mut context = WebContext::new(Some(directory.join("webview")));
    let html = include_str!("../ui/index.html")
        .replace("/* stylesheet */", include_str!("../ui/style.css"))
        .replace("/* application */", include_str!("../ui/app.js"));
    let first_load = std::cell::Cell::new(true);
    let webview = WebViewBuilder::new_with_web_context(&mut context)
        .with_html(html)
        .with_devtools(false)
        .with_navigation_handler(move |url| {
            // WebView2 uses a data URL for NavigateToString, WebKit uses about:blank.
            first_load.replace(false) && (url == "about:blank" || url.starts_with("data:text/html"))
        })
        .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
        .with_drag_drop_handler(move |event| {
            let message = match event {
                wry::DragDropEvent::Drop { paths, .. } => Message::Drop(paths),
                wry::DragDropEvent::Enter { .. } => Message::Drag(true),
                wry::DragDropEvent::Leave => Message::Drag(false),
                _ => return true,
            };
            let _ = drag.send_event(message);
            true
        })
        .with_ipc_handler(move |request| {
            if let Ok(action) = serde_json::from_str(request.body()) {
                let _ = ipc.send_event(Message::Action(action));
            }
        })
        .build(&window)?;

    let pause = MenuItem::with_id("pause", "暂停同步", true, None);
    let send_file = MenuItem::with_id("file", "发送文件…", false, None);
    let mut menu = Some(Menu::with_items(&[
        &MenuItem::with_id("show", "打开 WeClipSync", true, None),
        &send_file,
        &MenuItem::with_id("downloads", "打开接收文件夹", true, None),
        &pause,
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id("quit", "退出", true, None),
    ])?);
    let tray_events = event_loop.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event| {
        let action = match event.id.as_ref() {
            "show" => Action::Show,
            "file" => Action::PickFile,
            "downloads" => Action::OpenDownloads,
            "pause" => Action::Pause,
            "quit" => Action::Quit,
            _ => return,
        };
        let _ = tray_events.send_event(Message::Action(action));
    })));
    let (settings_tx, settings_rx) = watch::channel(policy.clone());
    let (commands, receiver) = mpsc::unbounded_channel();
    let identity = directory.join("identity");
    let view = View {
        selection: None,
        status: Status::default(),
        policy,
        autostart,
        device: device.clone(),
        notice: None,
    };
    let mut app = App {
        directory,
        view,
        policy: settings_tx,
        commands,
        pause,
        send_file,
        window,
        webview,
    };
    let updates = event_loop.create_proxy();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    std::thread::Builder::new()
        .name("clipboard".into())
        .spawn(move || {
            runtime.block_on(weclipsync_core::run(
                identity,
                device,
                Desktop,
                receiver,
                settings_rx,
                |status| {
                    let _ = updates.send_event(Message::Updated(Box::new(status)));
                },
            ));
            let _ = updates.send_event(Message::Stopped);
        })?;

    let mut tray = None;
    #[cfg(target_os = "macos")]
    let mut edit = None;
    let mut quitting = None;
    let mut next_check = std::time::Instant::now();
    event_loop.run(move |event, _, control| {
        let _retain = (&lock, &context);
        #[cfg(target_os = "macos")]
        let _retain_edit = &edit;
        let now = std::time::Instant::now();
        if now >= next_check {
            if fs::remove_file(app.directory.join("show")).is_ok() {
                app.show();
            }
            next_check = now + Duration::from_secs(1);
        }
        *control = ControlFlow::WaitUntil(next_check);
        if quitting.is_some_and(|deadline| now >= deadline) {
            *control = ControlFlow::Exit;
            return;
        }
        match event {
            Event::NewEvents(StartCause::Init) => {
                #[cfg(target_os = "macos")]
                {
                    edit = edit_menu().ok();
                }
                let (tray_rgba, tray_w, tray_h) = tray_icon_rgba();
                let icon =
                    tray_icon::Icon::from_rgba(tray_rgba, tray_w, tray_h).expect("valid tray icon");
                #[cfg(windows)]
                let builder = TrayIconBuilder::new().with_icon(icon);
                #[cfg(target_os = "macos")]
                let builder = TrayIconBuilder::new().with_icon_templated(icon);
                tray = builder
                    .with_tooltip("WeClipSync")
                    .with_menu(Box::new(menu.take().expect("tray initialized once")))
                    .build()
                    .ok();
                if tray.is_none() {
                    app.show();
                }
                app.render();
            }
            Event::UserEvent(Message::Drag(enter)) => {
                let _ = app.webview.evaluate_script(&format!(
                    "document.body.classList.toggle('dragging', {enter})"
                ));
            }
            Event::UserEvent(Message::Drop(paths)) => {
                let _ = app
                    .webview
                    .evaluate_script("document.body.classList.remove('dragging')");
                app.select(paths);
                app.render();
            }
            Event::UserEvent(Message::Updated(status)) => {
                if matches!(status.pairing, weclipsync_core::Pairing::Confirm { .. })
                    || (status.file.phase == TransferPhase::Invited
                        && app.view.status.file.token != status.file.token)
                {
                    app.show();
                }
                app.view.status = *status;
                app.render();
            }
            Event::UserEvent(Message::Action(Action::Quit)) => {
                quitting = Some(now + Duration::from_secs(4));
                app.action(Action::Quit);
            }
            Event::UserEvent(Message::Action(action)) => app.action(action),
            Event::UserEvent(Message::Stopped) => *control = ControlFlow::Exit,
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if tray.is_some() {
                    app.window.set_visible(false);
                } else {
                    app.action(Action::Quit);
                    quitting = Some(now + Duration::from_secs(4));
                }
            }
            Event::Reopen { .. } => app.show(),
            Event::LoopDestroyed => {
                tray.take();
            }
            _ => {}
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_icons_decode_as_transparent_rgba() {
        let (win, w, h) = window_icon_rgba();
        assert_eq!((w, h), (128, 128));
        assert_eq!(win.len(), (w * h * 4) as usize);
        assert_eq!(win[3], 0);

        let (tray, tw, th) = tray_icon_rgba();
        assert!(tw >= 32 && th >= 32);
        assert_eq!(tray.len(), (tw * th * 4) as usize);
        assert_eq!(tray[3], 0);
    }
}
