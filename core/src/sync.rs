use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
};
use tokio::sync::watch;
use wx_ime_sdk::{Client, ClipboardContent, ReceivedClipboard, ReceivedId};

pub const TEXT_LIMIT: usize = 1024 * 1024;
pub const IMAGE_LIMIT: usize = 16 * 1024 * 1024;

#[derive(Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Policy {
    pub paused: bool,
    pub excluded_apps: Vec<String>,
    pub trusted_senders: Vec<String>,
    pub copy_target: Option<String>,
    #[serde(skip)]
    pub download_dir: Option<PathBuf>,
}

pub enum Clip {
    Text(String),
    Image(Vec<u8>),
    File(PathBuf),
}

impl Clip {
    fn valid(&self) -> bool {
        match self {
            Self::Text(text) => {
                !text.is_empty() && text.len() <= TEXT_LIMIT && !text.contains('\0')
            }
            Self::Image(bytes) => !bytes.is_empty() && bytes.len() <= IMAGE_LIMIT,
            Self::File(path) => path.is_absolute(),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ClipboardError {
    Busy,
    Unsupported,
    TooLarge,
}

/// The host supplies a monotonic change token and encoded image bytes.
/// No windowing or desktop clipboard types cross this boundary.
pub trait Clipboard {
    fn revision(&self) -> u64;
    fn read(&self, policy: &Policy) -> Result<Option<Clip>, ClipboardError>;
    fn write(&self, clip: Clip) -> Result<(), ClipboardError>;
}

#[derive(Default)]
pub(crate) struct Sync {
    observed: Option<u64>,
    incoming: Option<ReceivedClipboard>,
    committed: Option<ReceivedId>,
    sent: Option<(u64, u64)>,
}

pub(crate) enum Activity {
    SendFile(PathBuf, String),
    Sent,
    Received(String),
    Skipped,
    Idle,
}

pub(crate) enum Failure {
    Clipboard(ClipboardError),
    Transport(wx_ime_sdk::Error),
}

impl From<wx_ime_sdk::Error> for Failure {
    fn from(error: wx_ime_sdk::Error) -> Self {
        Self::Transport(error)
    }
}

impl From<ClipboardError> for Failure {
    fn from(error: ClipboardError) -> Self {
        Self::Clipboard(error)
    }
}

impl Sync {
    pub fn reset(&mut self, clipboard: &impl Clipboard) {
        self.observed = Some(clipboard.revision());
    }

    fn read_change(
        &mut self,
        clipboard: &impl Clipboard,
        policy: &Policy,
    ) -> Result<Option<Clip>, ClipboardError> {
        let revision = clipboard.revision();
        if self.observed.is_none() || policy.paused {
            self.observed = Some(revision);
            return Ok(None);
        }
        if self.observed == Some(revision) {
            return Ok(None);
        }
        let result = clipboard.read(policy);
        if clipboard.revision() != revision || matches!(result, Err(ClipboardError::Busy)) {
            return Err(ClipboardError::Busy);
        }
        self.observed = Some(revision);
        let clip = result?;
        if clip.as_ref().is_some_and(|value| !value.valid()) {
            return Err(ClipboardError::TooLarge);
        }
        Ok(clip)
    }

    pub async fn send(
        &mut self,
        client: &Client,
        clipboard: &impl Clipboard,
        policy: &watch::Receiver<Policy>,
        directory: &Path,
    ) -> Result<Activity, Failure> {
        let current = policy.borrow().clone();
        let Some(change) = self.read_change(clipboard, &current)? else {
            return Ok(Activity::Idle);
        };
        if policy.has_changed().unwrap_or(true) {
            return Ok(Activity::Skipped);
        }
        let receipt = match change {
            Clip::File(path) => {
                return Ok(match current.copy_target {
                    Some(target) => Activity::SendFile(path, target),
                    None => Activity::Idle,
                });
            }
            Clip::Text(text) => client.send_text(&text).await?,
            Clip::Image(bytes) => {
                let mut file = tempfile::Builder::new()
                    .suffix(".png")
                    .tempfile_in(directory)
                    .map_err(wx_ime_sdk::Error::Io)?;
                file.write_all(&bytes).map_err(wx_ime_sdk::Error::Io)?;
                client.send_image(file.path()).await?
            }
        };
        self.sent = Some((receipt.group, receipt.version));
        Ok(Activity::Sent)
    }

    pub fn commit(&mut self, clipboard: &impl Clipboard, clip: Clip) -> Result<(), ClipboardError> {
        if !clip.valid() {
            return Err(ClipboardError::Unsupported);
        }
        if self.observed != Some(clipboard.revision()) {
            return Err(ClipboardError::Busy);
        }
        clipboard.write(clip)?;
        self.reset(clipboard);
        Ok(())
    }

    pub async fn receive(
        &mut self,
        client: &Client,
        clipboard: &impl Clipboard,
        policy: &watch::Receiver<Policy>,
        group: u64,
    ) -> Result<Activity, Failure> {
        // An ack can fail after a successful write. Only retry the ack in that case.
        if let Some(id) = &self.committed {
            client.acknowledge(id.clone()).await?;
            self.committed = None;
        }
        if self.incoming.is_none() {
            self.incoming = client.poll_clipboard_once().await?;
        }
        if policy.has_changed().unwrap_or(true) || policy.borrow().paused {
            return Ok(Activity::Idle);
        }
        let Some(item) = &self.incoming else {
            return Ok(Activity::Idle);
        };
        let superseded = item.id.group() != group
            || self.sent.is_some_and(|(sent_group, version)| {
                item.id.group() == sent_group && item.id.version() <= version
            });
        let expired = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .is_ok_and(|now| now.as_secs() >= item.expire_at);
        let activity = if superseded || expired {
            Activity::Skipped
        } else {
            let source = item.source.name.clone();
            let content = match &item.content {
                ClipboardContent::Text(value) => Clip::Text(value.clone()),
                ClipboardContent::Image(file) => {
                    Clip::Image(std::fs::read(&file.path).map_err(wx_ime_sdk::Error::Io)?)
                }
            };
            // Malformed or unsupported images must not block the only receive slot.
            match self.commit(clipboard, content) {
                Ok(()) => Activity::Received(source),
                Err(ClipboardError::Busy) => return Err(Failure::Clipboard(ClipboardError::Busy)),
                Err(_) => Activity::Skipped,
            }
        };
        self.committed = self.incoming.take().map(|item| item.id);
        if let Some(id) = &self.committed {
            client.acknowledge(id.clone()).await?;
            self.committed = None;
        }
        Ok(activity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[derive(Default)]
    struct Board {
        revision: Cell<u64>,
        busy: Cell<bool>,
        reads: Cell<u32>,
    }

    impl Clipboard for Board {
        fn revision(&self) -> u64 {
            self.revision.get()
        }

        fn read(&self, _: &Policy) -> Result<Option<Clip>, ClipboardError> {
            self.reads.set(self.reads.get() + 1);
            if self.busy.get() {
                return Err(ClipboardError::Busy);
            }
            Ok(Some(Clip::Text("测试".into())))
        }

        fn write(&self, _: Clip) -> Result<(), ClipboardError> {
            if self.busy.get() {
                return Err(ClipboardError::Busy);
            }
            self.revision.set(self.revision.get() + 1);
            Ok(())
        }
    }

    #[test]
    fn ignores_initial_contents_and_own_writes_but_allows_recopy() {
        let mut sync = Sync::default();
        let board = Board::default();
        let policy = Policy::default();
        assert!(sync.read_change(&board, &policy).unwrap().is_none());
        sync.commit(&board, Clip::Text("测试".into())).unwrap();
        assert!(sync.read_change(&board, &policy).unwrap().is_none());
        assert_eq!(board.reads.get(), 0);
        board.revision.set(2);
        assert!(sync.read_change(&board, &policy).unwrap().is_some());
        assert!(sync.read_change(&board, &policy).unwrap().is_none());
    }

    #[test]
    fn newer_local_copy_wins_and_busy_reads_retry() {
        let mut sync = Sync::default();
        let board = Board::default();
        let policy = Policy::default();
        sync.reset(&board);
        board.revision.set(1);
        assert_eq!(
            sync.commit(&board, Clip::Text("remote".into())),
            Err(ClipboardError::Busy)
        );
        board.busy.set(true);
        assert!(matches!(
            sync.read_change(&board, &policy),
            Err(ClipboardError::Busy)
        ));
        board.busy.set(false);
        assert!(sync.read_change(&board, &policy).unwrap().is_some());
    }

    #[test]
    fn pause_discards_local_changes() {
        let mut sync = Sync::default();
        let board = Board::default();
        sync.reset(&board);
        board.revision.set(1);
        let paused = Policy {
            paused: true,
            ..Policy::default()
        };
        assert!(sync.read_change(&board, &paused).unwrap().is_none());
        assert!(
            sync.read_change(&board, &Policy::default())
                .unwrap()
                .is_none()
        );
        assert_eq!(board.reads.get(), 0);
    }
}
