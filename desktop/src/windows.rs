use super::excluded;
use std::path::Path;
use weclipsync_core::Policy;
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::{
        DataExchange::{
            GetClipboardOwner, GetClipboardSequenceNumber, IsClipboardFormatAvailable,
            RegisterClipboardFormatW,
        },
        Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW},
    },
    UI::WindowsAndMessaging::GetWindowThreadProcessId,
};

pub fn revision() -> u64 {
    // No handles or clipboard data are retained by this query.
    unsafe { GetClipboardSequenceNumber().into() }
}

fn owner() -> Option<String> {
    let mut pid = 0;
    let mut path = [0u16; 32768];
    let mut len = path.len() as u32;
    // The path buffer and PID outlive the Win32 calls. Close the owned
    // process query handle before decoding the path, including on failure.
    unsafe {
        let window = GetClipboardOwner();
        if window.is_null() || GetWindowThreadProcessId(window, &mut pid) == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let success = QueryFullProcessImageNameW(process, 0, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        if success == 0 {
            return None;
        }
    }
    let path = String::from_utf16_lossy(&path[..len as usize]);
    Some(Path::new(&path).file_name()?.to_string_lossy().into_owned())
}

pub fn has_files() -> bool {
    const CF_HDROP: u32 = 15;
    // This query doesn't open the clipboard or return a live handle.
    unsafe { IsClipboardFormatAvailable(CF_HDROP) != 0 }
}

pub fn private(policy: &Policy) -> bool {
    for marker in [
        "ExcludeClipboardContentFromMonitorProcessing",
        "CanUploadToCloudClipboard",
        "CanIncludeInClipboardHistory",
    ] {
        let name: Vec<u16> = marker.encode_utf16().chain([0]).collect();
        // Skip content explicitly tagged for clipboard privacy.
        unsafe {
            let format = RegisterClipboardFormatW(name.as_ptr());
            if format != 0 && IsClipboardFormatAvailable(format) != 0 {
                return true;
            }
        }
    }
    !policy.excluded_apps.is_empty() && owner().is_none_or(|name| excluded(&name, policy))
}
