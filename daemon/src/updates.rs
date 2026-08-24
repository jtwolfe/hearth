use std::process::{Command, Stdio};
use std::time::Duration;

/// Omarchy's updater is `omarchy-update`; a dry check is `omarchy-update-available`
/// (exit 0 = updates exist). `omarchy-update --check` is not a real flag — it
/// starts the interactive updater and can hang a systemd unit on `gum confirm`.
pub const AVAILABLE_BIN: &str = "omarchy-update-available";
pub const APPLY_BIN: &str = "omarchy-update";
pub const APPLY_FLAG: &str = "-y";
pub const CHECK_EVERY: Duration = Duration::from_secs(30 * 60);
pub const CHECK_TIMEOUT: Duration = Duration::from_secs(20);

pub fn update_available() -> bool {
    if let Ok(status) = Command::new(AVAILABLE_BIN)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        return status.success();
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
    let out = Command::new(APPLY_BIN)
        .arg(APPLY_FLAG)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_uses_check_flag() {
        assert_ne!(APPLY_FLAG, "--check");
        assert_eq!(AVAILABLE_BIN, "omarchy-update-available");
        assert_eq!(APPLY_BIN, "omarchy-update");
        assert_eq!(APPLY_FLAG, "-y");
    }

    #[test]
    fn check_every_is_thirty_minutes() {
        assert_eq!(CHECK_EVERY, Duration::from_secs(30 * 60));
    }
}
