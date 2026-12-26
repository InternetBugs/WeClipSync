mod transport;

use crate::{Clip, Clipboard, Policy, sync::Sync};
use serde::Serialize;
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    time::Duration,
};
use tokio::{sync::watch, task::JoinHandle, time::Instant};
use wx_ime_sdk::{Client, FileInvite};

#[derive(Clone, PartialEq, Serialize)]
pub struct Device {
    // Keep 64-bit identifiers lossless across the JavaScript boundary.
    pub id: String,
    pub name: String,
}

#[derive(Clone, Copy, PartialEq, Debug, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum TransferPhase {
    #[default]
    Idle,
    Invited,
    Waiting,
    Connecting,
    Sending,
    Receiving,
    Sent,
    Received,
    Cancelled,
    Failed,
}

#[derive(Clone, PartialEq, Default, Serialize)]
pub struct FileStatus {
    pub phase: TransferPhase,
    pub token: String,
    pub peer: String,
    pub name: String,
    pub bytes: u64,
    pub total: Option<u64>,
    pub rate: u64,
    pub message: String,
    pub copied: bool,
    pub discovery_error: bool,
    #[serde(skip)]
    pub saved: Option<PathBuf>,
}

impl FileStatus {
    fn fail(&mut self, reason: impl Into<String>) {
        self.phase = TransferPhase::Failed;
        self.rate = 0;
        self.message = reason.into();
    }
}

pub enum FileAction {
    Send { target: String, path: PathBuf },
    Accept(String),
    Cancel(String),
}

pub fn file_info(path: &Path) -> Result<(String, u64), String> {
    let meta = fs::symlink_metadata(path).map_err(|_| "文件不可访问，请重新选择。")?;
    if !meta.is_file() || !path.is_absolute() {
        return Err("请选择一个普通文件。".into());
    }
    if meta.len() > 1024 * 1024 * 1024 {
        return Err("单个文件最大为 1 GiB。".into());
    }
    let name = path
        .file_name()
        .and_then(|v| v.to_str())
        .ok_or("文件名无法识别。")?;
    if name.len() > 240 || name.contains([':', '/', '\\']) || name.chars().any(char::is_control) {
        return Err("文件名过长或含有不支持的字符。".into());
    }
    Ok((name.into(), meta.len()))
}

struct Job {
    handle: JoinHandle<Result<FileStatus, String>>,
    updates: watch::Receiver<FileStatus>,
    clipboard_revision: Option<u64>,
}

impl Drop for Job {
    fn drop(&mut self) {
        // Dropping the SDK transfer/receiver releases the connection and staging files.
        self.handle.abort();
    }
}

pub(crate) struct Files {
    pub state: FileStatus,
    job: Option<Job>,
    invite: Option<FileInvite>,
    last: String,
    last_path: PathBuf,
    poll_at: Instant,
    expires: Instant,
    next_id: u64,
}

impl Files {
    pub fn new(directory: &Path) -> Self {
        let last_path = directory.join("last-file-invite");
        Self {
            state: FileStatus::default(),
            job: None,
            invite: None,
            last: fs::read_to_string(&last_path).unwrap_or_default(),
            last_path,
            poll_at: Instant::now(),
            expires: Instant::now(),
            next_id: 0,
        }
    }

    pub fn busy(&self) -> bool {
        self.invite.is_some() || self.job.is_some()
    }

    fn remember(&mut self) -> std::io::Result<()> {
        self.last = self.state.token.clone();
        let mut file =
            tempfile::NamedTempFile::new_in(self.last_path.parent().expect("identity directory"))?;
        file.write_all(self.last.as_bytes())?;
        file.persist(&self.last_path)?;
        Ok(())
    }

    pub fn cancel(&mut self) {
        if self.invite.take().is_some() {
            let _ = self.remember();
        }
        self.job = None;
        self.state.phase = TransferPhase::Cancelled;
        self.state.rate = 0;
    }

    fn accept(&mut self, client: &Client, policy: &Policy) {
        if Instant::now() >= self.expires && self.invite.is_some() {
            self.cancel();
            self.state.fail("邀请已过期，请让对方重新发送。");
            return;
        }
        let Some(invite) = self.invite.take() else {
            return;
        };
        if self.remember().is_err() {
            self.state.fail("无法记录接收状态，请检查磁盘权限。");
            return;
        }
        let Some(folder) = policy.download_dir.clone() else {
            self.state.fail("系统下载文件夹不可用。");
            return;
        };
        self.state.phase = TransferPhase::Receiving;
        let (progress, updates) = watch::channel(self.state.clone());
        let handle = tokio::spawn(transport::download(
            client.clone(),
            invite,
            folder,
            progress,
        ));
        self.job = Some(Job {
            handle,
            updates,
            clipboard_revision: None,
        });
    }

    pub fn action(
        &mut self,
        action: FileAction,
        client: &Client,
        peers: &[Device],
        policy: &Policy,
    ) {
        match action {
            FileAction::Cancel(token) if token == self.state.token && self.busy() => self.cancel(),
            FileAction::Accept(token) if token == self.state.token && !policy.paused => {
                self.accept(client, policy)
            }
            FileAction::Send { path, target } if !self.busy() && !policy.paused => {
                self.next_id += 1;
                self.state = FileStatus {
                    token: format!("out-{}", self.next_id),
                    ..FileStatus::default()
                };
                let Some(peer) = peers.iter().find(|peer| peer.id == target) else {
                    self.state.fail("目标设备已离开，请重新选择。");
                    return;
                };
                let (name, bytes) = match file_info(&path) {
                    Ok(info) => info,
                    Err(error) => {
                        self.state.fail(error);
                        return;
                    }
                };
                self.state.peer = peer.name.clone();
                self.state.phase = TransferPhase::Waiting;
                self.state.name = name;
                self.state.total = Some(bytes);
                let (progress, updates) = watch::channel(self.state.clone());
                let Ok(uin) = peer.id.parse() else {
                    self.state.fail("目标设备标识无效。");
                    return;
                };
                let handle = tokio::spawn(transport::upload(client.clone(), uin, path, progress));
                self.job = Some(Job {
                    handle,
                    updates,
                    clipboard_revision: None,
                });
            }
            _ => {}
        }
    }

    pub async fn advance(&mut self, clipboard: &impl Clipboard, sync: &mut Sync, policy: &Policy) {
        if let Some(job) = &mut self.job {
            let revision = *job
                .clipboard_revision
                .get_or_insert_with(|| clipboard.revision());
            self.state = job.updates.borrow().clone();
            if !job.handle.is_finished() {
                return;
            }
            match (&mut job.handle).await {
                Ok(Ok(mut status)) => {
                    if let Some(path) = &status.saved
                        && !policy.paused
                        && revision == clipboard.revision()
                    {
                        status.copied = sync.commit(clipboard, Clip::File(path.clone())).is_ok();
                    }
                    self.state = status;
                }
                Ok(Err(message)) => self.state.fail(message),
                Err(_) => self.state.fail("传输已中断。"),
            }
            self.job = None;
        }
        if self.invite.is_some() && self.expires <= Instant::now() {
            self.cancel();
            self.state.fail("邀请已过期，请让对方重新发送。");
        }
    }

    pub async fn poll(
        &mut self,
        client: &Client,
        peers: &[Device],
        policy: &watch::Receiver<Policy>,
    ) {
        if self.busy() || Instant::now() < self.poll_at {
            return;
        }
        self.poll_at = Instant::now() + Duration::from_secs(2);
        let result = client.pending_file_invite().await;
        self.state.discovery_error = result.is_err();
        let invite = match result {
            Ok(Some(invite)) => invite,
            Ok(None) => return,
            Err(_) => {
                self.poll_at = Instant::now() + Duration::from_secs(10);
                return;
            }
        };
        let token = blake3::hash(invite.code.expose().as_bytes())
            .to_hex()
            .to_string();
        if token == self.last || policy.has_changed().unwrap_or(true) {
            return;
        }
        let sender = invite.sender_uin.to_string();
        let Some(peer) = peers.iter().find(|d| d.id == sender) else {
            return;
        };
        self.state = FileStatus {
            token,
            peer: peer.name.clone(),
            phase: TransferPhase::Invited,
            ..FileStatus::default()
        };
        self.expires = Instant::now() + Duration::from_secs(60);
        self.invite = Some(invite);
        if policy.borrow().trusted_senders.contains(&sender) {
            self.accept(client, &policy.borrow());
        }
    }
}
