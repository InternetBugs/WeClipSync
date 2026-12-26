//! WeClipSync shared pairing and clipboard transport.

mod service;
mod sync;

pub use service::{Command, Pairing, Status, run};
pub use sync::{Clip, Clipboard, ClipboardError, IMAGE_LIMIT, Policy, TEXT_LIMIT};
