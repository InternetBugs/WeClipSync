//! WeClipSync shared pairing and clipboard transport.

mod files;
mod service;
mod sync;

pub use files::{Device, FileAction, FileStatus, TransferPhase, file_info};
pub use service::{Command, Pairing, Status, run};
pub use sync::{Clip, Clipboard, ClipboardError, IMAGE_LIMIT, Policy, TEXT_LIMIT};
