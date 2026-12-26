use serde::Serialize;
use std::{path::PathBuf, process::Command};
use weclipsync_core::{FileAction, Policy, Status, TransferPhase, file_info};

#[derive(Serialize)]
pub struct Selection {
    pub name: String,
    pub bytes: u64,
    #[serde(skip)]
    path: PathBuf,
}

impl Selection {
    pub fn from_paths(mut paths: Vec<PathBuf>) -> Result<Self, String> {
        if paths.len() != 1 {
            return Err("每次请选择一个文件。".into());
        }
        let path = paths.remove(0);
        let (name, bytes) = file_info(&path)?;
        Ok(Self { name, bytes, path })
    }

    pub fn send(&self, target: String) -> Result<FileAction, String> {
        let (name, size) = file_info(&self.path)?;
        if size != self.bytes || name != self.name {
            return Err("文件已发生变化，请重新选择。".into());
        }
        Ok(FileAction::Send {
            target,
            path: self.path.clone(),
        })
    }
}

pub fn available(status: &Status, policy: &Policy) -> bool {
    status.online
        && !policy.paused
        && !status.peers.is_empty()
        && matches!(status.pairing, weclipsync_core::Pairing::Idle)
        && !matches!(
            status.file.phase,
            TransferPhase::Waiting
                | TransferPhase::Invited
                | TransferPhase::Connecting
                | TransferPhase::Sending
                | TransferPhase::Receiving
        )
}

pub fn show_folder(status: &Status, policy: &Policy) -> std::io::Result<()> {
    let folder = status
        .file
        .saved
        .as_deref()
        .and_then(|path| path.parent())
        .or(policy.download_dir.as_deref())
        .ok_or(std::io::ErrorKind::NotFound)?;
    std::fs::create_dir_all(folder)?;
    #[cfg(windows)]
    let mut command = Command::new("explorer.exe");
    #[cfg(target_os = "macos")]
    let mut command = Command::new("/usr/bin/open");
    command.arg(folder).spawn()?;
    Ok(())
}
