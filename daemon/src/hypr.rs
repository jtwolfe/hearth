//! Hyprland IPC — focused window only. Never a screenshot.

use anyhow::Context;
use serde::Deserialize;
use std::env;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;

#[derive(Debug, Clone, Default)]
pub struct Focus {
    pub class: Option<String>,
    pub title: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ActiveWindow {
    class: Option<String>,
    title: Option<String>,
}

fn socket_path() -> anyhow::Result<PathBuf> {
    let runtime = env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let hypr = PathBuf::from(runtime).join("hypr");
    if let Ok(sig) = env::var("HYPRLAND_INSTANCE_SIGNATURE") {
        let path = hypr.join(sig).join(".socket.sock");
        if path.exists() {
            return Ok(path);
        }
    }
    // User systemd units do not inherit the compositor environment. Prefer
    // the env var when it is set, otherwise the newest live Hyprland socket.
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    if let Ok(entries) = std::fs::read_dir(&hypr) {
        for entry in entries.flatten() {
            let path = entry.path().join(".socket.sock");
            let Ok(meta) = path.metadata() else { continue };
            let Ok(mtime) = meta.modified() else { continue };
            if best.as_ref().map(|(t, _)| mtime > *t).unwrap_or(true) {
                best = Some((mtime, path));
            }
        }
    }
    best.map(|(_, path)| path)
        .context("not running under Hyprland")
}

pub fn active_window() -> anyhow::Result<Focus> {
    let path = socket_path()?;
    let mut stream = UnixStream::connect(path)?;
    stream.write_all(b"j/activewindow")?;
    let mut buf = String::new();
    stream.read_to_string(&mut buf)?;
    if buf.trim().is_empty() || buf.trim() == "null" {
        return Ok(Focus::default());
    }
    let parsed: ActiveWindow = serde_json::from_str(&buf)?;
    Ok(Focus {
        class: parsed.class.filter(|s| !s.is_empty()),
        title: parsed.title.filter(|s| !s.is_empty()),
    })
}

pub fn is_idle() -> bool {
    if let Ok(path) = socket_path() {
        if let Ok(mut stream) = UnixStream::connect(path) {
            let _ = stream.write_all(b"j/monitors");
            let mut buf = String::new();
            if stream.read_to_string(&mut buf).is_ok() && buf.contains("\"dpmsStatus\":false") {
                return true;
            }
        }
    }
    false
}
