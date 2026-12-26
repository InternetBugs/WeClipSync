use arboard::{Clipboard as SystemBoard, ImageData};
use image::{ExtendedColorType, ImageEncoder, ImageReader, Limits, codecs::png::PngEncoder};
use std::io::Cursor;
use weclipsync_core::{Clip, Clipboard, ClipboardError, Policy};

#[cfg(windows)]
#[path = "windows.rs"]
mod platform;
#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod platform;

pub struct Desktop;

fn encode(image: ImageData<'_>) -> Result<Vec<u8>, ClipboardError> {
    if image.bytes.len() > 128 * 1024 * 1024 {
        return Err(ClipboardError::TooLarge);
    }
    let mut output = Vec::new();
    PngEncoder::new(&mut output)
        .write_image(
            &image.bytes,
            image.width as u32,
            image.height as u32,
            ExtendedColorType::Rgba8,
        )
        .map_err(|_| ClipboardError::Unsupported)?;
    Ok(output)
}

fn decode(data: &[u8]) -> Result<ImageData<'static>, ClipboardError> {
    let mut reader = ImageReader::new(Cursor::new(data))
        .with_guessed_format()
        .map_err(|_| ClipboardError::Unsupported)?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(16384);
    limits.max_image_height = Some(16384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().map_err(|_| ClipboardError::Unsupported)?;
    if u64::from(image.width()) * u64::from(image.height()) > 32 * 1024 * 1024 {
        return Err(ClipboardError::TooLarge);
    }
    let pixels = image.into_rgba8();
    Ok(ImageData {
        width: pixels.width() as usize,
        height: pixels.height() as usize,
        bytes: pixels.into_raw().into(),
    })
}

fn excluded(name: &str, policy: &Policy) -> bool {
    let app = name.to_lowercase();
    let normalized = app.trim_end_matches(".exe").trim_end_matches(".app");
    policy.excluded_apps.iter().any(|entry| {
        let candidate = entry.trim().to_lowercase();
        !candidate.is_empty()
            && candidate.trim_end_matches(".exe").trim_end_matches(".app") == normalized
    })
}

fn read_clip(policy: &Policy) -> Result<Option<Clip>, ClipboardError> {
    if platform::private(policy) {
        return Ok(None);
    }
    let mut board = SystemBoard::new().map_err(|_| ClipboardError::Busy)?;
    if platform::has_files() {
        if policy.copy_target.is_none() {
            return Ok(None);
        }
        let paths = board.get().file_list().map_err(|_| ClipboardError::Busy)?;
        return match paths.as_slice() {
            [path] if path.is_absolute() => Ok(Some(Clip::File(path.clone()))),
            _ => Err(ClipboardError::Unsupported),
        };
    }
    match board.get_text() {
        Ok(text) if !text.is_empty() => return Ok(Some(Clip::Text(text))),
        Err(arboard::Error::ClipboardOccupied) => return Err(ClipboardError::Busy),
        _ => {}
    }
    #[cfg(target_os = "macos")]
    if let Some(png) = platform::png() {
        return Ok(Some(Clip::Image(png)));
    }
    match board.get_image() {
        Ok(image) => encode(image).map(|png| Some(Clip::Image(png))),
        Err(arboard::Error::ContentNotAvailable) => Ok(None),
        Err(arboard::Error::ClipboardOccupied) => Err(ClipboardError::Busy),
        Err(_) => Err(ClipboardError::Unsupported),
    }
}

fn write_clip(clip: Clip) -> Result<(), ClipboardError> {
    let mut board = SystemBoard::new().map_err(|_| ClipboardError::Busy)?;
    match clip {
        Clip::File(path) => board.set().file_list(&[path]),
        Clip::Text(text) => board.set_text(text),
        Clip::Image(bytes) => board.set_image(decode(&bytes)?),
    }
    .map_err(|_| ClipboardError::Busy)
}

impl Clipboard for Desktop {
    fn revision(&self) -> u64 {
        platform::revision()
    }

    fn read(&self, policy: &Policy) -> Result<Option<Clip>, ClipboardError> {
        #[cfg(target_os = "macos")]
        return objc2::rc::autoreleasepool(|_| read_clip(policy));
        #[cfg(windows)]
        read_clip(policy)
    }

    fn write(&self, clip: Clip) -> Result<(), ClipboardError> {
        #[cfg(target_os = "macos")]
        return objc2::rc::autoreleasepool(|_| write_clip(clip));
        #[cfg(windows)]
        write_clip(clip)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_keeps_alpha_and_rejects_invalid_data() {
        let image = ImageData {
            width: 2,
            height: 1,
            bytes: vec![8, 41, 0, 77, 5, 40, 255, 255].into(),
        };
        let png = encode(image.clone()).unwrap();
        let decoded = decode(&png).unwrap();
        assert_eq!(decoded.bytes, image.bytes);
        assert_eq!(decoded.width, 2);
        assert!(decode(b"broken").is_err());
    }

    #[test]
    fn matches_full_app_names_and_bundle_ids() {
        let policy = Policy {
            excluded_apps: vec![
                "1Password".into(),
                "com.example.private".into(),
                "Vault.app".into(),
            ],
            ..Policy::default()
        };
        assert!(excluded("1password.EXE", &policy));
        assert!(excluded("com.example.private", &policy));
        assert!(excluded("Vault", &policy));
        assert!(!excluded("MyVault", &policy));
    }

    #[cfg(windows)]
    #[test]
    #[ignore = "requires an empty noninteractive Windows station"]
    fn isolated_windows_clipboard() {
        use arboard::SetExtWindows;
        use std::ptr::null;
        use windows_sys::Win32::System::StationsAndDesktops::*;
        const CHILD: &str = "WECLIPSYNC_STATION_TEST";
        // Switching the window station affects the entire process. Run only
        // this test in a fresh process and never use the interactive station.
        if std::env::var_os(CHILD).is_none() {
            let child = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "clipboard::tests::isolated_windows_clipboard",
                    "--ignored",
                    "--nocapture",
                ])
                .env(CHILD, "1")
                .status()
                .unwrap();
            assert!(child.success());
            return;
        }
        let desktop: Vec<_> = format!("WeClipSync-test-{}\0", std::process::id())
            .encode_utf16()
            .collect();
        // Windows closes these handles on process exit. Require a noninteractive,
        // empty station before writing any test content.
        unsafe {
            use windows_sys::Win32::System::DataExchange::CountClipboardFormats;
            const MAXIMUM_ALLOWED: u32 = 0x02000000;
            let station = CreateWindowStationW(null(), 0, MAXIMUM_ALLOWED, null());
            assert!(!station.is_null(), "{}", std::io::Error::last_os_error());
            let mut flags = [0u32; 3];
            let mut length = 0;
            assert_ne!(
                GetUserObjectInformationW(
                    station,
                    UOI_FLAGS,
                    flags.as_mut_ptr().cast(),
                    12,
                    &mut length
                ),
                0
            );
            assert_eq!(flags[2] & 1, 0, "station is visible");
            assert_ne!(SetProcessWindowStation(station), 0);
            let desk = CreateDesktopW(desktop.as_ptr(), null(), null(), 0, MAXIMUM_ALLOWED, null());
            assert!(!desk.is_null(), "{}", std::io::Error::last_os_error());
            assert_ne!(SetThreadDesktop(desk), 0);
            assert_eq!(GetProcessWindowStation(), station);
            assert_eq!(CountClipboardFormats(), 0);
        }
        let policy = Policy::default();
        let revision = Desktop.revision();
        Desktop
            .write(Clip::Text("WeClipSync 中文 🐾".into()))
            .unwrap();
        assert_ne!(Desktop.revision(), revision);
        assert!(
            matches!(Desktop.read(&policy).unwrap(), Some(Clip::Text(text)) if text == "WeClipSync 中文 🐾")
        );
        let image = ImageData {
            width: 1,
            height: 1,
            bytes: vec![0, 128, 200, 255].into(),
        };
        Desktop
            .write(Clip::Image(encode(image.clone()).unwrap()))
            .unwrap();
        let Some(Clip::Image(png)) = Desktop.read(&policy).unwrap() else {
            panic!("image missing")
        };
        assert_eq!(decode(&png).unwrap().bytes, image.bytes);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("剪贴板 测试.pdf");
        std::fs::write(&path, b"sample").unwrap();
        Desktop.write(Clip::File(path.clone())).unwrap();
        assert!(Desktop.read(&policy).unwrap().is_none());
        let files = Policy {
            copy_target: Some("12".into()),
            ..Policy::default()
        };
        assert!(matches!(Desktop.read(&files).unwrap(), Some(Clip::File(value)) if value == path));
        SystemBoard::new()
            .unwrap()
            .set()
            .file_list(&[&path, &path])
            .unwrap();
        assert!(matches!(
            Desktop.read(&files),
            Err(ClipboardError::Unsupported)
        ));
        SystemBoard::new()
            .unwrap()
            .set()
            .exclude_from_monitoring()
            .text("private")
            .unwrap();
        assert!(Desktop.read(&policy).unwrap().is_none());
        SystemBoard::new().unwrap().clear().unwrap();
    }
}
