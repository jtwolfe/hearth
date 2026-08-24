//! Desktop notifications via `omarchy-notification-send`.
//!
//! Stable for PR 7a/7b. Never log `body` at info. Never pass override
//! plaintext as headline or body.

use std::process::{Command, Stdio};
use tracing::debug;

/// Click-through opens the Hearth panel.
pub const PANEL_EXEC: &str = "omarchy-shell wolfe.hearth open";

const APP_NAME: &str = "Hearth";
const GLYPH: &str = "󰋑";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Urgency {
    Low,
    Normal,
    Critical,
}

impl Urgency {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Normal => "normal",
            Self::Critical => "critical",
        }
    }
}

/// Fire-and-forget wrapper around `omarchy-notification-send --app-name Hearth`.
pub fn send(headline: &str, body: &str, urgency: Urgency, exec: Option<&str>) {
    debug!(headline, urgency = urgency.as_str(), "notify");
    if std::env::var("HEARTH_NOTIFY").ok().as_deref() == Some("0") {
        return;
    }
    let argv = argv(headline, body, urgency, exec);
    let mut cmd = Command::new(&argv[0]);
    cmd.args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Err(e) = cmd.status() {
        debug!(error = %e, "notify skipped");
    }
}

pub fn argv(headline: &str, body: &str, urgency: Urgency, exec: Option<&str>) -> Vec<String> {
    let mut out = vec![
        "omarchy-notification-send".into(),
        "--app-name".into(),
        APP_NAME.into(),
        "-g".into(),
        GLYPH.into(),
        "-u".into(),
        urgency.as_str().into(),
    ];
    if let Some(exec) = exec.filter(|s| !s.is_empty()) {
        out.push("--exec".into());
        out.push(exec.into());
    }
    out.push(headline.into());
    if !body.is_empty() {
        out.push(body.into());
    }
    out
}

pub fn spawn(headline: String, body: String, urgency: Urgency, exec: Option<String>) {
    tokio::task::spawn_blocking(move || {
        send(&headline, &body, urgency, exec.as_deref());
    });
}

/// Chat click-through. Always `-u normal` — never critical (lock / time's-up only).
pub fn spawn_message(body: String) {
    spawn(
        "Hearth".into(),
        body,
        Urgency::Normal,
        Some(PANEL_EXEC.into()),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn argv_wraps_omarchy_notification_send() {
        let args = argv(
            "Hearth",
            "Child A asked for 30 more minutes",
            Urgency::Normal,
            Some(PANEL_EXEC),
        );
        assert_eq!(args[0], "omarchy-notification-send");
        assert_eq!(
            &args[1..9],
            [
                "--app-name",
                "Hearth",
                "-g",
                GLYPH,
                "-u",
                "normal",
                "--exec",
                PANEL_EXEC,
            ]
        );
        assert_eq!(args[9], "Hearth");
        assert_eq!(args[10], "Child A asked for 30 more minutes");
    }

    #[test]
    fn argv_omits_exec_and_empty_body() {
        let args = argv("Hearth", "", Urgency::Critical, None);
        assert!(
            !args.iter().any(|a| a == "--exec"),
            "no --exec without a command"
        );
        assert_eq!(args.last().map(String::as_str), Some("Hearth"));
        assert!(args.contains(&"critical".into()));
    }

    #[test]
    fn send_skips_when_notify_disabled() {
        std::env::set_var("HEARTH_NOTIFY", "0");
        send("Hearth", "should not pop", Urgency::Low, None);
        std::env::remove_var("HEARTH_NOTIFY");
    }

    #[test]
    fn message_uses_normal_not_critical() {
        let args = argv("Hearth", "dinner in 10", Urgency::Normal, Some(PANEL_EXEC));
        assert!(args.contains(&"normal".into()));
        assert!(!args.contains(&"critical".into()));
        assert!(args.contains(&PANEL_EXEC.into()));
        assert_eq!(args.last().map(String::as_str), Some("dinner in 10"));
    }
}
