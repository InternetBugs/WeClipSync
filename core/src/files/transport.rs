use super::{FileStatus, TransferPhase, file_info};
use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    time::Duration,
};
use tempfile::{TempDir, TempPath};
use tokio::{
    sync::watch,
    time::{self, Instant},
};
use wx_ime_sdk::{Client, Error, FileInvite, FileReceiveOptions, FileTransferProgress};

type Result<T> = std::result::Result<T, String>;

fn addresses() -> Result<Vec<IpAddr>> {
    let mut lan = Vec::new();
    for interface in if_addrs::get_if_addrs().map_err(|_| "无法获取本机网络地址")? {
        let IpAddr::V4(ip) = interface.ip() else {
            continue;
        };
        let name = interface.name.to_ascii_lowercase();
        if ip.is_private()
            && interface.is_oper_up()
            && !interface.is_p2p()
            && ![
                "utun",
                "tun",
                "tap",
                "docker",
                "veth",
                "vmnet",
                "vethernet",
                "virtualbox",
                "tailscale",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
            && !lan.contains(&interface.ip())
        {
            lan.push(interface.ip());
        }
    }
    if lan.is_empty() {
        return Err("找不到局域网地址，请连接同一 Wi-Fi 或有线网络。".into());
    }
    lan.truncate(32);
    Ok(lan)
}

fn failure(error: Error) -> String {
    match error {
        Error::NotPaired => "设备已离开配对组，请重新配对。".into(),
        Error::FileRejected => "对方已拒绝接收。".into(),
        Error::Canceled | Error::FilePeerDisconnected => "对方已取消或断开连接。".into(),
        Error::Timeout(_) => "等待超时，请确认对方在线且在同一局域网。".into(),
        Error::Io(_) => "文件读写失败，请检查权限和可用空间。".into(),
        Error::Business { status, .. } => format!("文件邀请未获服务确认（{status}），请重新发送。"),
        _ => "传输中断，请检查两台设备的局域网连接和防火墙。".into(),
    }
}

struct Meter {
    previous: Instant,
    bytes: u64,
}

impl Meter {
    fn new() -> Self {
        Self {
            previous: Instant::now(),
            bytes: 0,
        }
    }

    fn update(&mut self, status: &mut FileStatus, bytes: u64) {
        let elapsed = self.previous.elapsed();
        if elapsed >= Duration::from_millis(300) {
            status.rate = (bytes.saturating_sub(self.bytes) as f64 / elapsed.as_secs_f64()) as u64;
            self.previous = Instant::now();
            self.bytes = bytes;
        }
        status.bytes = bytes;
    }
}

pub(super) async fn upload(
    client: Client,
    peer: u64,
    path: PathBuf,
    progress: watch::Sender<FileStatus>,
) -> Result<FileStatus> {
    let mut status = progress.borrow().clone();
    let mut transfer = client
        .send_file(peer, &path, &addresses()?)
        .await
        .map_err(failure)?;
    let mut meter = Meter::new();
    while transfer.progress_changed().await {
        match transfer.progress() {
            FileTransferProgress::AwaitingPeer => continue,
            FileTransferProgress::Connecting => status.phase = TransferPhase::Connecting,
            FileTransferProgress::Sending {
                acknowledged_bytes,
                total_bytes,
                ..
            } => {
                status.phase = TransferPhase::Sending;
                status.total = Some(total_bytes);
                meter.update(&mut status, acknowledged_bytes);
            }
        }
        progress.send_replace(status.clone());
    }
    let receipt = transfer.wait().await.map_err(failure)?;
    status.phase = TransferPhase::Sent;
    status.bytes = receipt.bytes;
    status.total = Some(receipt.bytes);
    status.rate = 0;
    Ok(status)
}

// The SDK exposes the final receipt on download. Measure only this transfer's
// own staging directory while waiting for it, never the user's download tree.
fn staged_bytes(staging: &Path) -> Option<u64> {
    let folder = fs::read_dir(staging).ok()?.next()?.ok()?.path();
    let file = fs::read_dir(folder).ok()?.next()?.ok()?;
    Some(file.metadata().ok()?.len())
}

pub(super) async fn download(
    client: Client,
    invite: FileInvite,
    folder: PathBuf,
    progress: watch::Sender<FileStatus>,
) -> Result<FileStatus> {
    let mut status = progress.borrow().clone();
    let lan = addresses()?;
    fs::create_dir_all(&folder).map_err(|_| "无法创建接收文件夹。")?;
    let staging = tempfile::Builder::new()
        .prefix(".weclip-")
        .tempdir_in(&folder)
        .map_err(|_| "接收文件夹不可写。")?;
    let options = FileReceiveOptions {
        bind_address: (Ipv4Addr::UNSPECIFIED, 0).into(),
        advertised_ips: lan,
        download_dir: staging.path().to_owned(),
    };
    let mut receiver = client
        .receive_file(invite.sender_uin, &invite.code, options)
        .await
        .map_err(failure)?;
    let mut meter = Meter::new();
    let mut last_data = Instant::now();
    let file = {
        let receive = receiver.receive();
        tokio::pin!(receive);
        loop {
            tokio::select! {
                result = &mut receive => break result.map_err(failure)?,
                _ = time::sleep(Duration::from_millis(400)) => {
                    if let Some(bytes) = staged_bytes(staging.path()) {
                        if bytes > status.bytes { last_data = Instant::now(); }
                        meter.update(&mut status, bytes);
                        progress.send_replace(status.clone());
                    }
                    if last_data.elapsed() > Duration::from_secs(90) {
                        return Err("长时间没有收到数据，接收已停止。".into());
                    }
                }
            }
        }
    };
    // Keep the connection alive briefly so the final range acknowledgment can drain.
    tokio::spawn(async move {
        time::sleep(Duration::from_millis(500)).await;
        drop(receiver);
    });
    let (name, bytes) = file_info(&file.path)?;
    if bytes != file.bytes {
        return Err("接收的文件大小异常。".into());
    }
    let saved =
        publish(staging, &file.path, &folder).map_err(|_| "文件保存失败，请检查接收目录。")?;
    status.name = saved
        .file_name()
        .and_then(|v| v.to_str())
        .unwrap_or(&name)
        .to_owned();
    status.saved = Some(saved);
    status.phase = TransferPhase::Received;
    status.bytes = bytes;
    status.total = Some(bytes);
    status.rate = 0;
    Ok(status)
}

fn publish(staging: TempDir, path: &Path, folder: &Path) -> io::Result<PathBuf> {
    // Both locations share a filesystem. An atomic, no-replace move also
    // handles another process creating the candidate between two attempts.
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .ok_or(io::ErrorKind::InvalidInput)?;
    let suffix = path
        .extension()
        .map(|s| format!(".{}", s.to_string_lossy()))
        .unwrap_or_default();
    let mut file = TempPath::try_from_path(path)?;
    for index in 0..10_000 {
        let filename = if index == 0 {
            format!("{stem}{suffix}")
        } else {
            format!("{stem} ({index}){suffix}")
        };
        let destination = folder.join(filename);
        match file.persist_noclobber(&destination) {
            Ok(()) => return Ok(destination),
            Err(err) if err.error.kind() == io::ErrorKind::AlreadyExists => file = err.path,
            Err(err) => {
                // The SDK already acknowledged durable data. Retain the verified
                // original in its own directory if the final move was denied.
                file = err.path;
                break;
            }
        }
    }
    let original = file.keep().map_err(|e| e.error)?;
    let _ = staging.keep();
    Ok(original)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preserves_originals_and_extensions() {
        let root = tempfile::tempdir().unwrap();
        for name in ["报告.1.pdf", "报告.1 (1).pdf"] {
            fs::write(root.path().join(name), b"prior").unwrap();
        }
        let staging = tempfile::tempdir_in(root.path()).unwrap();
        let input = staging.path().join("报告.1.pdf");
        fs::write(&input, b"new").unwrap();
        let saved = publish(staging, &input, root.path()).unwrap();
        assert_eq!(saved, root.path().join("报告.1 (2).pdf"));
        assert_eq!(fs::read(saved).unwrap(), b"new");
        assert_eq!(fs::read(root.path().join("报告.1.pdf")).unwrap(), b"prior");
    }
}
