//! Parental lock overlay hint. Not omarchy.lock / loginctl / omarchy-system-lock.
//!
//! Visibility is polled `status.self.locked`. `apply_overlay_hint` is optional
//! and must return without waiting on QML. Schedule reasons come from
//! `policy::evaluate`; this module applies the parent_lock bit and overlay hint.

use crate::proto::Device;
use chrono::{DateTime, Local};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::Notify;
use tracing::info;

pub const OVERLAY_HINT_EVERY: Duration = Duration::from_secs(5);

pub const REASON_BEDTIME: &str = "Bedtime";
pub const REASON_CAP: &str = "Time's up";
pub const REASON_WINDOW: &str = "Outside today's window";
pub const REASON_PARENT: &str = "Locked by parent";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LockReason {
    Bedtime,
    Window,
    Cap,
}

impl LockReason {
    pub fn label(self) -> &'static str {
        match self {
            Self::Bedtime => REASON_BEDTIME,
            Self::Cap => REASON_CAP,
            Self::Window => REASON_WINDOW,
        }
    }
}

#[derive(Debug, Clone)]
pub struct LockState {
    pub parent_lock: bool,
    pub reasons: Vec<LockReason>,
    pub override_until: Option<DateTime<Local>>,
}

pub fn is_locked(s: &LockState) -> bool {
    if s.override_until.map(|t| Local::now() < t).unwrap_or(false) {
        return false;
    }
    s.parent_lock || !s.reasons.is_empty()
}

pub fn primary_reason(s: &LockState) -> Option<&'static str> {
    if !is_locked(s) {
        return None;
    }
    if s.parent_lock {
        return Some(REASON_PARENT);
    }
    s.reasons.first().map(|r| r.label())
}

pub fn parse_override_until(raw: Option<&str>) -> Option<DateTime<Local>> {
    let raw = raw.filter(|s| !s.is_empty())?;
    DateTime::parse_from_rfc3339(raw)
        .ok()
        .map(|dt| dt.with_timezone(&Local))
}

pub fn lock_state(d: &Device) -> LockState {
    LockState {
        parent_lock: d.parent_lock,
        // Parent-lock bit only. `policy::evaluate` writes Device.locked from
        // parent_lock OR schedule reasons (and callers evaluate immediately).
        reasons: Vec::new(),
        override_until: parse_override_until(d.override_until.as_deref()),
    }
}

/// Set `parent_lock` and recompute `locked` / `lock_reason` via [`is_locked`].
pub fn apply_parent_lock(d: &mut Device, parent_lock: bool) {
    d.parent_lock = parent_lock;
    let state = lock_state(d);
    d.locked = is_locked(&state);
    d.lock_reason = primary_reason(&state).map(str::to_string);
    if d.locked {
        d.app_class = None;
        d.app_title = None;
    }
}

/// `omarchy-shell -q wolfe.hearth applyLock <json>`. Production argv.
pub fn overlay_hint_argv(locked: bool, reason: &str, gen: u64) -> Vec<String> {
    let payload = serde_json::json!({
        "locked": locked,
        "reason": reason,
        "gen": gen,
    })
    .to_string();
    vec![
        "omarchy-shell".into(),
        "-q".into(),
        "wolfe.hearth".into(),
        "applyLock".into(),
        payload,
    ]
}

/// Hint the bar overlay. Ignore a missing/failing shell — poll is truth.
pub fn apply_overlay_hint(locked: bool, reason: &str, gen: u64) -> bool {
    let argv = overlay_hint_argv(locked, reason, gen);
    let ok = match Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
    {
        Ok(st) => st.success(),
        Err(_) => false,
    };
    if ok {
        info!(reason, gen, apply = "ok", "lock");
    } else {
        info!(reason, gen, apply = "shell-missing", "lock");
    }
    ok
}

pub fn should_reassert_hint(elapsed: Duration, locked: bool, force: bool) -> bool {
    if force {
        return true;
    }
    locked && elapsed >= OVERLAY_HINT_EVERY
}

/// QML `applyLock` ignores `incoming <= last` so an in-flight lock hint cannot
/// re-show the overlay after unlock (or fail-open) already advanced `hintGen`.
pub fn hint_is_stale(incoming_gen: u64, last_gen: u64) -> bool {
    incoming_gen <= last_gen
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayHint {
    pub locked: bool,
    pub reason: String,
    pub gen: u64,
}

/// Latest-wins slot. The worker runs one `omarchy-shell` at a time; a newer
/// enqueue replaces a queued hint. In-flight commands still complete — QML
/// drops those via [`hint_is_stale`].
#[derive(Clone)]
pub struct OverlayHintTx {
    slot: Arc<std::sync::Mutex<Option<OverlayHint>>>,
    notify: Arc<Notify>,
}

impl Default for OverlayHintTx {
    fn default() -> Self {
        Self::new()
    }
}

impl OverlayHintTx {
    pub fn new() -> Self {
        Self {
            slot: Arc::new(std::sync::Mutex::new(None)),
            notify: Arc::new(Notify::new()),
        }
    }

    pub fn start() -> Self {
        let tx = Self::new();
        let worker = tx.clone();
        tokio::spawn(async move {
            worker.run().await;
        });
        tx
    }

    pub fn enqueue(&self, hint: OverlayHint) {
        *self.slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(hint);
        self.notify.notify_one();
    }

    pub fn take_latest(&self) -> Option<OverlayHint> {
        self.slot.lock().unwrap_or_else(|e| e.into_inner()).take()
    }

    async fn run(&self) {
        loop {
            self.notify.notified().await;
            while let Some(hint) = self.take_latest() {
                tokio::task::spawn_blocking(move || {
                    apply_overlay_hint(hint.locked, &hint.reason, hint.gen);
                })
                .await
                .ok();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Device, PathKind, Role, Schedule};
    use crate::store;
    use std::sync::Mutex;

    static PATH_LOCK: Mutex<()> = Mutex::new(());

    fn child() -> Device {
        Device {
            id: "child".into(),
            name: "child-a".into(),
            hostname: "child-a".into(),
            role: Role::Child,
            paired: true,
            online: true,
            place: "home".into(),
            app_class: Some("firefox".into()),
            app_title: Some("Firefox".into()),
            minutes_today: 10,
            limit_minutes: 120,
            extra_minutes: 0,
            bedtime: "20:30".into(),
            wake: "07:00".into(),
            update_available: false,
            locked: false,
            endpoint_id: "child".into(),
            path: PathKind::Lan,
            schedule: Schedule::from_v1(120, "20:30", "07:00"),
            schedule_revision: 0,
            parent_lock: false,
            r#override: None,
            override_until: None,
            date_key: String::new(),
            tz: String::new(),
            lock_reason: None,
            update_error: None,
            messages: Vec::new(),
        }
    }

    #[test]
    fn parent_lock_locks_without_schedule_reasons() {
        let state = LockState {
            parent_lock: true,
            reasons: Vec::new(),
            override_until: None,
        };
        assert!(is_locked(&state));
        assert_eq!(primary_reason(&state), Some(REASON_PARENT));
    }

    #[test]
    fn parent_lock_reason_wins_over_schedule() {
        let state = LockState {
            parent_lock: true,
            reasons: vec![LockReason::Bedtime, LockReason::Window],
            override_until: None,
        };
        assert!(is_locked(&state));
        assert_eq!(primary_reason(&state), Some(REASON_PARENT));
    }

    #[test]
    fn schedule_reason_locks_without_parent() {
        let state = LockState {
            parent_lock: false,
            reasons: vec![LockReason::Cap],
            override_until: None,
        };
        assert!(is_locked(&state));
        assert_eq!(primary_reason(&state), Some(REASON_CAP));
        assert_eq!(LockReason::Bedtime.label(), REASON_BEDTIME);
        assert_eq!(LockReason::Window.label(), REASON_WINDOW);
    }

    #[test]
    fn override_until_bypasses_parent_lock() {
        let state = LockState {
            parent_lock: true,
            reasons: vec![LockReason::Bedtime],
            override_until: Some(Local::now() + chrono::Duration::minutes(30)),
        };
        assert!(!is_locked(&state));
        assert!(primary_reason(&state).is_none());
    }

    #[test]
    fn expired_override_does_not_bypass() {
        let state = LockState {
            parent_lock: true,
            reasons: Vec::new(),
            override_until: Some(Local::now() - chrono::Duration::minutes(1)),
        };
        assert!(is_locked(&state));
        assert_eq!(primary_reason(&state), Some(REASON_PARENT));
    }

    #[test]
    fn apply_parent_lock_is_production_path() {
        let mut d = child();
        apply_parent_lock(&mut d, true);
        assert!(d.parent_lock);
        assert!(d.locked);
        assert_eq!(d.lock_reason.as_deref(), Some(REASON_PARENT));
        assert!(d.app_class.is_none());
        assert!(d.app_title.is_none());

        apply_parent_lock(&mut d, false);
        assert!(!d.parent_lock);
        assert!(!d.locked);
        assert!(d.lock_reason.is_none());
    }

    #[test]
    fn apply_parent_lock_does_not_clear_bit_on_override() {
        let mut d = child();
        d.override_until = Some((Local::now() + chrono::Duration::minutes(10)).to_rfc3339());
        apply_parent_lock(&mut d, true);
        assert!(d.parent_lock);
        assert!(!d.locked);
        assert!(d.lock_reason.is_none());
    }

    #[test]
    fn overlay_hint_argv_is_omarchy_shell_apply_lock() {
        let argv = overlay_hint_argv(true, REASON_PARENT, 7);
        assert_eq!(argv[0], "omarchy-shell");
        assert_eq!(&argv[1..4], ["-q", "wolfe.hearth", "applyLock"]);
        let v: serde_json::Value = serde_json::from_str(&argv[4]).unwrap();
        assert_eq!(v["locked"], true);
        assert_eq!(v["reason"], REASON_PARENT);
        assert_eq!(v["gen"], 7);
    }

    #[test]
    fn apply_overlay_hint_invokes_overlay_hint_argv() {
        let _g = PATH_LOCK.lock().unwrap();
        let dir = store::test_dir();
        let bin = dir.join("omarchy-shell");
        let out = dir.join("hint-args");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" > {}\n",
            sh_single(&out.to_string_lossy())
        );
        std::fs::write(&bin, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&bin).unwrap().permissions();
            perms.set_mode(0o755);
            std::fs::set_permissions(&bin, perms).unwrap();
        }
        let old = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", format!("{}:{old}", dir.display()));
        let ok = apply_overlay_hint(true, REASON_PARENT, 7);
        std::env::set_var("PATH", old);
        let recorded = std::fs::read_to_string(&out).unwrap_or_default();
        let _ = std::fs::remove_dir_all(dir);
        assert!(ok, "fake omarchy-shell should succeed");
        let lines: Vec<&str> = recorded.lines().collect();
        let expected = overlay_hint_argv(true, REASON_PARENT, 7);
        assert_eq!(lines, expected[1..]);
    }

    fn sh_single(s: &str) -> String {
        format!("'{}'", s.replace('\'', "'\\''"))
    }

    #[test]
    fn apply_overlay_hint_missing_shell_is_false() {
        let _g = PATH_LOCK.lock().unwrap();
        let dir = store::test_dir();
        let old = std::env::var("PATH").unwrap_or_default();
        std::env::set_var("PATH", dir.as_os_str());
        let ok = apply_overlay_hint(false, "", 1);
        std::env::set_var("PATH", old);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(!ok);
    }

    #[test]
    fn should_reassert_every_five_seconds_while_locked() {
        assert!(should_reassert_hint(OVERLAY_HINT_EVERY, true, false));
        assert!(!should_reassert_hint(Duration::from_secs(1), true, false));
        assert!(!should_reassert_hint(OVERLAY_HINT_EVERY, false, false));
        assert!(should_reassert_hint(Duration::from_secs(0), false, true));
    }

    #[test]
    fn hint_is_stale_ignores_older_or_equal_gen() {
        assert!(hint_is_stale(1, 1));
        assert!(hint_is_stale(1, 2));
        assert!(!hint_is_stale(2, 1));
        assert!(!hint_is_stale(1, 0));
    }

    #[test]
    fn overlay_hint_slot_latest_wins() {
        let tx = OverlayHintTx::new();
        tx.enqueue(OverlayHint {
            locked: true,
            reason: REASON_PARENT.into(),
            gen: 1,
        });
        tx.enqueue(OverlayHint {
            locked: false,
            reason: String::new(),
            gen: 2,
        });
        let h = tx.take_latest().unwrap();
        assert!(!h.locked);
        assert_eq!(h.gen, 2);
        assert!(tx.take_latest().is_none());
    }
}
