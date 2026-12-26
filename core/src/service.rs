use crate::{
    Clipboard, ClipboardError, Policy,
    files::{Device, FileAction, FileStatus, Files},
    sync::{Activity, Failure, Sync},
};
use serde::Serialize;
use std::{path::PathBuf, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::{self, Instant, MissedTickBehavior},
};
use wx_ime_sdk::{Client, ClientOptions, Error, Group, PairingCode, PairingSession, PairingUpdate};

pub enum Command {
    File(FileAction),
    Issue,
    Join(String),
    Confirm,
    Cancel,
    Retry,
    Stop,
}

#[derive(Clone, PartialEq, Default, Serialize)]
#[serde(tag = "step", rename_all = "camelCase")]
pub enum Pairing {
    #[default]
    Idle,
    Starting,
    Issued {
        code: String,
    },
    Joining,
    Confirm {
        peer: String,
    },
}

#[derive(Clone, PartialEq, Default, Serialize)]
pub struct Status {
    pub connecting: bool,
    pub online: bool,
    pub peers: Vec<Device>,
    pub file: FileStatus,
    pub pairing: Pairing,
    pub activity: String,
    pub error: Option<String>,
}

impl Status {
    fn update_group(&mut self, group: Option<&Group>, own: u64) -> Option<u64> {
        self.peers = group
            .into_iter()
            .flat_map(|g| &g.devices)
            .filter(|d| d.uin != own)
            .map(|d| Device {
                id: d.uin.to_string(),
                name: d.name.clone(),
            })
            .collect();
        if self.peers.is_empty() {
            None
        } else {
            group.map(|g| g.id)
        }
    }

    fn fail(&mut self, error: Error) {
        self.error = Some(match error {
            Error::IdentityInUse => "此设备已在运行，请从托盘或菜单栏打开。".into(),
            Error::NotPaired => "请重新配对设备。".into(),
            Error::Business { status, .. } => {
                format!("服务拒绝了请求（{status}），请核对配对码或稍后重试。")
            }
            Error::CodeUnavailable => "配对码已失效，请重新生成。".into(),
            Error::OutcomeUnknown => "发送结果未知。若对方未收到，请重新复制。".into(),
            Error::State(_) | Error::Io(_) => "本地设备数据读写失败，请检查磁盘和目录权限。".into(),
            Error::Invalid(reason) => format!("数据无效（{reason}）。"),
            _ => "连接同步服务失败，请检查网络后重试。".into(),
        });
    }

    fn record(&mut self, result: Result<Activity, Failure>) -> bool {
        match result {
            Ok(Activity::Idle | Activity::SendFile(..)) => return true,
            Ok(Activity::Skipped) => self.activity = "已跳过过期或不支持的内容".into(),
            Ok(Activity::Sent) => self.activity = "已发送到同步服务".into(),
            Ok(Activity::Received(source)) => self.activity = format!("已接收来自 {source} 的内容"),
            Err(Failure::Clipboard(ClipboardError::Busy)) => return true,
            Err(Failure::Clipboard(ClipboardError::TooLarge)) => {
                self.activity = "内容超出同步上限，已跳过".into()
            }
            Err(Failure::Clipboard(ClipboardError::Unsupported)) => {
                self.activity = "格式不支持，已跳过".into()
            }
            Err(Failure::Transport(error)) => {
                let reconnect = matches!(
                    error,
                    Error::Transport
                        | Error::Http(_)
                        | Error::Protocol(_)
                        | Error::Timeout(_)
                        | Error::Closed
                );
                self.fail(error);
                return !reconnect;
            }
        }
        self.error = None;
        true
    }
}

struct Transaction {
    session: PairingSession,
    expires: Instant,
}

impl Transaction {
    async fn start(
        client: &Client,
        code: Option<String>,
        status: &mut Status,
    ) -> wx_ime_sdk::Result<Self> {
        let session = match code {
            Some(code) => client.join(PairingCode::parse(code)?).await?,
            None => client.request_pairing_code().await?,
        };
        status.pairing = match session.code() {
            Some(code) => Pairing::Issued {
                code: code.expose().to_owned(),
            },
            None => Pairing::Joining,
        };
        Ok(Self {
            session,
            expires: Instant::now() + Duration::from_secs(60),
        })
    }

    async fn poll(&mut self, status: &mut Status) -> wx_ime_sdk::Result<Option<Group>> {
        if Instant::now() >= self.expires {
            return Err(Error::CodeUnavailable);
        }
        // Freeze the exact peer shown to the user until an explicit decision.
        if matches!(status.pairing, Pairing::Confirm { .. }) {
            return Ok(None);
        }
        match self.session.next_update().await? {
            PairingUpdate::AwaitingPeer => Ok(None),
            PairingUpdate::ConfirmationRequired { peer_name, .. } => {
                status.pairing = Pairing::Confirm { peer: peer_name };
                Ok(None)
            }
            PairingUpdate::Paired { group, .. } => Ok(Some(group)),
            PairingUpdate::Cancelled | PairingUpdate::Expired | PairingUpdate::CodeUnavailable => {
                Err(Error::CodeUnavailable)
            }
        }
    }
}

async fn cancel(pairing: &mut Option<Transaction>, status: &mut Status) {
    status.pairing = Pairing::Idle;
    let Some(mut active) = pairing.take() else {
        return;
    };
    if !matches!(
        time::timeout(Duration::from_secs(3), active.session.cancel()).await,
        Ok(Ok(()))
    ) {
        status.error = Some("取消请求未确认，配对码将自动过期。".into());
    }
}

enum Next {
    Stop,
    Reconnect,
}

struct Service<C, F> {
    clipboard: C,
    directory: PathBuf,
    commands: mpsc::UnboundedReceiver<Command>,
    policy: watch::Receiver<Policy>,
    report: F,
    status: Status,
}

impl<C: Clipboard, F: Fn(Status)> Service<C, F> {
    async fn connected(
        &mut self,
        client: &Client,
        initial: Option<Command>,
    ) -> wx_ime_sdk::Result<Next> {
        let own = client.local_device().await?.uin;
        let mut group = self
            .status
            .update_group(client.group().await?.as_ref(), own);
        self.status.online = true;
        self.status.connecting = false;
        self.status.error = None;
        let mut sync = Sync::default();
        let mut files = Files::new(&self.directory);
        sync.reset(&self.clipboard);
        let mut pairing: Option<Transaction> = None;
        let mut clock = time::interval(Duration::from_millis(400));
        clock.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut poll_at = Instant::now();
        let mut group_at = Instant::now() + Duration::from_secs(30);
        let mut previous = None;
        let mut pending = initial;

        loop {
            let current = self.policy.borrow().clone();
            files.advance(&self.clipboard, &mut sync, &current).await;
            self.status.file = files.state.clone();
            if previous.as_ref() != Some(&self.status) {
                (self.report)(self.status.clone());
                previous = Some(self.status.clone());
            }
            let command = if pending.is_some() {
                pending.take()
            } else {
                tokio::select! {
                    biased;
                    result = self.policy.changed() => {
                        if result.is_err() { return Ok(Next::Stop); }
                        if self.policy.borrow_and_update().paused && files.busy() { files.cancel(); }
                        sync.reset(&self.clipboard);
                        continue;
                    }
                    action = self.commands.recv() => Some(action.unwrap_or(Command::Stop)),
                    _ = clock.tick() => None,
                }
            };
            let result = match command {
                Some(Command::File(action)) => {
                    if pairing.is_none() {
                        files.action(action, client, &self.status.peers, &self.policy.borrow());
                    }
                    continue;
                }
                Some(Command::Stop) => {
                    cancel(&mut pairing, &mut self.status).await;
                    return Ok(Next::Stop);
                }
                Some(Command::Retry) => {
                    cancel(&mut pairing, &mut self.status).await;
                    self.status.error = None;
                    return Ok(Next::Reconnect);
                }
                Some(Command::Cancel) => {
                    cancel(&mut pairing, &mut self.status).await;
                    continue;
                }
                Some(action @ (Command::Issue | Command::Join(_))) => {
                    if pairing.is_some() || files.busy() {
                        continue;
                    }
                    let code = match action {
                        Command::Join(code) => Some(code),
                        _ => None,
                    };
                    self.status.pairing = Pairing::Starting;
                    self.status.error = None;
                    (self.report)(self.status.clone());
                    match Transaction::start(client, code, &mut self.status).await {
                        Ok(transaction) => {
                            pairing = Some(transaction);
                            poll_at = Instant::now() + Duration::from_secs(2);
                        }
                        Err(error) => {
                            self.status.pairing = Pairing::Idle;
                            self.status.fail(error);
                        }
                    }
                    continue;
                }
                Some(Command::Confirm) => {
                    let Some(active) = pairing.as_mut() else {
                        continue;
                    };
                    if !matches!(self.status.pairing, Pairing::Confirm { .. }) {
                        continue;
                    }
                    active
                        .session
                        .confirm()
                        .await
                        .map(|(members, _)| Some(members))
                }
                None => {
                    if let Some(active) = pairing.as_mut() {
                        if Instant::now() < poll_at {
                            continue;
                        }
                        poll_at = Instant::now() + Duration::from_secs(2);
                        active.poll(&mut self.status).await
                    } else {
                        if !files.busy() && Instant::now() >= group_at {
                            let updated = self
                                .status
                                .update_group(client.group().await?.as_ref(), own);
                            if updated != group {
                                sync.reset(&self.clipboard);
                            }
                            group = updated;
                            group_at = Instant::now() + Duration::from_secs(30);
                        }
                        let Some(id) = group else { continue };
                        if self.policy.borrow().paused {
                            continue;
                        }
                        let sent = sync
                            .send(client, &self.clipboard, &self.policy, &self.directory)
                            .await;
                        if let Ok(Activity::SendFile(path, target)) = sent {
                            if files.busy() {
                                self.status.activity = "文件传输中，请稍后重新复制。".into();
                            } else {
                                files.action(
                                    FileAction::Send { path, target },
                                    client,
                                    &self.status.peers,
                                    &self.policy.borrow(),
                                );
                            }
                        } else if !self.status.record(sent) {
                            return Ok(Next::Reconnect);
                        }
                        if !self.policy.has_changed().unwrap_or(true) {
                            files.poll(client, &self.status.peers, &self.policy).await;
                        }
                        if !files.busy()
                            && Instant::now() >= poll_at
                            && !self.policy.has_changed().unwrap_or(true)
                        {
                            let received = sync
                                .receive(client, &self.clipboard, &self.policy, id)
                                .await;
                            if !self.status.record(received) {
                                return Ok(Next::Reconnect);
                            }
                            poll_at = Instant::now() + Duration::from_secs(2);
                        }
                        continue;
                    }
                }
            };
            match result {
                Ok(Some(members)) => {
                    pairing = None;
                    self.status.pairing = Pairing::Idle;
                    self.status.error = None;
                    group = self.status.update_group(Some(&members), own);
                    self.status.activity = "配对成功".into();
                    sync.reset(&self.clipboard);
                    poll_at = Instant::now();
                }
                Ok(None) => {}
                Err(error) => {
                    cancel(&mut pairing, &mut self.status).await;
                    self.status.fail(error);
                }
            }
        }
    }
}

/// Runs on the host's worker thread. A fresh install contacts the service only
/// after a pairing action. Exit by sending Stop or dropping the commands sender.
pub async fn run(
    directory: PathBuf,
    device: String,
    clipboard: impl Clipboard,
    commands: mpsc::UnboundedReceiver<Command>,
    policy: watch::Receiver<Policy>,
    report: impl Fn(Status),
) {
    let mut service = Service {
        clipboard,
        directory,
        commands,
        policy,
        report,
        status: Status::default(),
    };
    let mut initial = None;
    if !service.directory.join("identity.json").is_file() {
        initial = match service.commands.recv().await {
            None | Some(Command::Stop) => return,
            action => action,
        };
    }
    loop {
        service.status.connecting = true;
        service.status.online = false;
        service.status.peers.clear();
        service.status.file = FileStatus::default();
        service.status.pairing = Pairing::Idle;
        service.status.error = None;
        (service.report)(service.status.clone());
        let options = ClientOptions::new(&service.directory, &device);
        match Client::open(options).await {
            Ok(client) => {
                let next = service.connected(&client, initial.take()).await;
                let _ = client.shutdown().await;
                match next {
                    Ok(Next::Stop) => return,
                    Ok(Next::Reconnect) if service.status.error.is_none() => continue,
                    Ok(Next::Reconnect) => {}
                    Err(error) => service.status.fail(error),
                }
            }
            Err(error) => service.status.fail(error),
        }
        service.status.online = false;
        service.status.connecting = false;
        service.status.pairing = Pairing::Idle;
        (service.report)(service.status.clone());
        initial = tokio::select! {
            action = service.commands.recv() => match action {
                None | Some(Command::Stop) => return,
                Some(Command::Join(code)) => Some(Command::Join(code)),
                Some(Command::Issue) => Some(Command::Issue),
                _ => None,
            },
            _ = time::sleep(Duration::from_secs(10)) => None,
        };
    }
}
