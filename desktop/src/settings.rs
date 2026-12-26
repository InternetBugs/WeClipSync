use auto_launch::{AutoLaunch, AutoLaunchBuilder};
use std::{
    fs,
    io::{self, Write},
    path::Path,
};
use weclipsync_core::Policy;

pub fn load(directory: &Path) -> io::Result<Policy> {
    match fs::read(directory.join("settings.json")) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes)?),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(Policy::default()),
        Err(err) => Err(err),
    }
}

pub fn save(directory: &Path, policy: &Policy) -> io::Result<()> {
    let mut temp = tempfile::NamedTempFile::new_in(directory)?;
    temp.write_all(&serde_json::to_vec_pretty(policy)?)?;
    temp.as_file().sync_all()?;
    temp.persist(directory.join("settings.json"))?;
    Ok(())
}

pub fn launcher() -> Result<AutoLaunch, Box<dyn std::error::Error>> {
    let executable = std::env::current_exe()?;
    let path = executable.to_str().ok_or("无法读取程序路径")?;
    #[cfg(windows)]
    let path = &format!("\"{path}\"");
    Ok(AutoLaunchBuilder::new()
        .set_app_name("WeClipSync")
        .set_app_path(path)
        .set_args(&["--background"])
        .set_use_launch_agent(true)
        .build()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn persists_pause_and_exclusions_and_reports_corruption() {
        let dir = tempfile::tempdir().unwrap();
        let mut policy = load(dir.path()).unwrap();
        policy.paused = true;
        policy.excluded_apps.push("Vault".into());
        save(dir.path(), &policy).unwrap();
        assert!(load(dir.path()).unwrap() == policy);
        fs::write(dir.path().join("settings.json"), b"{").unwrap();
        assert!(load(dir.path()).is_err());
    }
}
