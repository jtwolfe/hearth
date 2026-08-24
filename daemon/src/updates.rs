use std::process::{Command, Stdio};

/// Omarchy's updater is `omarchy-update`; a dry check is `omarchy-update-available`
/// (exit 0 = updates exist). `omarchy-update --check` is not a real flag — it
/// starts the interactive updater and can hang a systemd unit on `gum confirm`.
pub fn update_available() -> bool {
    match Command::new("omarchy-update-available")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(status) => return status.success(),
        Err(_) => {}
    }
    Command::new("checkupdates")
        .arg("--nocolor")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
        .ok()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

pub fn apply_update() -> anyhow::Result<String> {
    let out = Command::new("omarchy-update")
        .arg("-y")
        .stdin(Stdio::null())
        .output()
        .map_err(|e| anyhow::anyhow!("omarchy-update: {e}"))?;
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    let stderr = String::from_utf8_lossy(&out.stderr).to_string();
    if out.status.success() {
        Ok(stdout)
    } else {
        Err(anyhow::anyhow!(stderr))
    }
}
