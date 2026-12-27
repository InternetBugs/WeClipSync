use std::{
    env, fs,
    path::{Path, PathBuf},
    process::Command,
};

fn find_windows_rc(target_arch: &str) -> Option<PathBuf> {
    if let Ok(path) = env::var("RC")
        && !path.is_empty()
        && Path::new(&path).is_file()
    {
        return Some(PathBuf::from(path));
    }
    if Command::new("rc.exe")
        .arg("/?")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok()
    {
        return Some(PathBuf::from("rc.exe"));
    }

    let arch_dir = match target_arch {
        "aarch64" => "arm64",
        "x86" => "x86",
        _ => "x64",
    };
    let roots = [
        env::var_os("ProgramFiles(x86)").map(PathBuf::from),
        env::var_os("ProgramFiles").map(PathBuf::from),
    ];
    let mut versions = Vec::new();
    for root in roots.into_iter().flatten() {
        let kits_bin = root.join("Windows Kits").join("10").join("bin");
        let Ok(entries) = fs::read_dir(&kits_bin) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path().join(arch_dir).join("rc.exe");
            if path.is_file() {
                versions.push(path);
            }
        }
        let flat = kits_bin.join(arch_dir).join("rc.exe");
        if flat.is_file() {
            versions.push(flat);
        }
    }
    versions.sort();
    versions.pop()
}

fn main() {
    println!("cargo:rerun-if-changed=assets/WeClipSync.ico");
    println!("cargo:rerun-if-changed=assets/weclipsync.rc");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let assets_dir = manifest_dir.join("assets");
    let rc_file = assets_dir.join("weclipsync.rc");
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let target_arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();

    if target_env == "msvc" {
        let Some(rc) = find_windows_rc(&target_arch) else {
            println!("cargo:warning=Windows SDK rc.exe not found; skipping executable icon resource");
            return;
        };
        let res_file = out_dir.join("weclipsync.res");
        let status = Command::new(&rc)
            .arg("/nologo")
            .arg("/I")
            .arg(&assets_dir)
            .arg("/fo")
            .arg(&res_file)
            .arg(&rc_file)
            .status();
        match status {
            Ok(code) if code.success() => {
                println!("cargo:rustc-link-arg-bin=weclipsync={}", res_file.display());
            }
            Ok(code) => {
                println!("cargo:warning=rc.exe exited with {code}; skipping executable icon resource");
            }
            Err(err) => {
                println!("cargo:warning=failed to run rc.exe ({err}); skipping executable icon resource");
            }
        }
    } else if target_env == "gnu" {
        let obj_file = out_dir.join("weclipsync.res.o");
        let status = Command::new("windres")
            .arg("-I")
            .arg(&assets_dir)
            .arg(&rc_file)
            .arg("-O")
            .arg("coff")
            .arg("-o")
            .arg(&obj_file)
            .status();
        if let Ok(code) = status
            && code.success()
        {
            println!("cargo:rustc-link-arg-bin=weclipsync={}", obj_file.display());
        }
    }
}
