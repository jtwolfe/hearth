use std::process::Command;

pub fn update_available() -> bool {
    if let Ok(out) = Command::new("omarchy-update").args(["--check"]).output() {
        if out.status.success() {
            let text = String::from_utf8_lossy(&out.stdout);
            return text.contains("available") || text.contains("yes");
        }
    }
    Command::new("checkupdates")
        .output()
        .ok()
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false)
}

pub fn apply_update() -> anyhow::Result<String> {
    let out = Command::new("omarchy-update")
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
