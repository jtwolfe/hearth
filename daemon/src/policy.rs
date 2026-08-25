//! Per-device daily schedule. Child-local evaluate; parent Role is a no-op.
//!
//! DateKey rolls at wake (else local midnight). Bedtime wrapping midnight
//! uses `now >= bedtime OR now < wake`. Empty windows = no window restriction.

use crate::lock::{self, LockReason};
use crate::proto::{DayPlan, Device, Role, Schedule, TimeWindow, Weekdays};
use crate::store::Household;
use chrono::{DateTime, Datelike, Days, Local, NaiveDate, NaiveTime};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DateKey {
    pub date: String,
    pub wake: String,
}

impl DateKey {
    pub fn encode(&self) -> String {
        format!("{}|{}", self.date, self.wake)
    }

    pub fn parse(raw: &str) -> Option<Self> {
        if raw.is_empty() {
            return None;
        }
        match raw.split_once('|') {
            Some((date, wake)) => Some(Self {
                date: date.to_string(),
                wake: wake.to_string(),
            }),
            None => Some(Self {
                date: raw.to_string(),
                wake: String::new(),
            }),
        }
    }

    pub fn date_part(raw: &str) -> &str {
        crate::proto::date_key_date_part(raw)
    }
}

pub fn parse_hhmm(raw: &str) -> Option<NaiveTime> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (h_str, m_str) = raw.split_once(':')?;
    if h_str.is_empty()
        || h_str.len() > 2
        || m_str.len() != 2
        || !h_str.chars().all(|c| c.is_ascii_digit())
        || !m_str.chars().all(|c| c.is_ascii_digit())
    {
        return None;
    }
    let h: u32 = h_str.parse().ok()?;
    let m: u32 = m_str.parse().ok()?;
    NaiveTime::from_hms_opt(h, m, 0)
}

pub fn format_hhmm(t: NaiveTime) -> String {
    t.format("%H:%M").to_string()
}

pub fn normalize_hhmm(raw: &str) -> Option<String> {
    parse_hhmm(raw).map(format_hhmm)
}

pub fn parse_window(raw: &str) -> anyhow::Result<TimeWindow> {
    let raw = raw.trim();
    let Some((start, end)) = raw.split_once('-') else {
        anyhow::bail!("window must be HH:MM-HH:MM");
    };
    let Some(start) = normalize_hhmm(start) else {
        anyhow::bail!("window must be HH:MM-HH:MM");
    };
    let Some(end) = normalize_hhmm(end) else {
        anyhow::bail!("window must be HH:MM-HH:MM");
    };
    Ok(TimeWindow { start, end })
}

fn require_hhmm(label: &str, raw: &str) -> anyhow::Result<()> {
    if raw.trim().is_empty() {
        return Ok(());
    }
    if parse_hhmm(raw).is_none() {
        anyhow::bail!("{label} must be HH:MM");
    }
    Ok(())
}

/// Calendar date plus the wake used to compute it.
/// Between 00:00 and wake it is still yesterday.
pub fn date_key(now: DateTime<Local>, wake: Option<&str>) -> DateKey {
    let wake = wake.unwrap_or("").trim();
    let mut date = now.date_naive();
    if let Some(w) = parse_hhmm(wake) {
        if now.time() < w {
            date = date.checked_sub_days(Days::new(1)).unwrap_or(date);
        }
    }
    DateKey {
        date: date.format("%Y-%m-%d").to_string(),
        wake: wake.to_string(),
    }
}

pub fn next_revision(local: u64, now_millis: u64) -> u64 {
    local.saturating_add(1).max(now_millis)
}

pub fn now_millis() -> u64 {
    chrono::Utc::now().timestamp_millis().max(0) as u64
}

pub fn weekday_plan(schedule: &Schedule, date: NaiveDate) -> &DayPlan {
    schedule.weekdays.for_weekday(date.weekday())
}

fn calendar_wake(schedule: &Schedule, now: DateTime<Local>) -> &str {
    weekday_plan(schedule, now.date_naive()).wake.as_str()
}

fn plan_date(now: DateTime<Local>, schedule: &Schedule) -> NaiveDate {
    let key = date_key(now, Some(calendar_wake(schedule, now)));
    NaiveDate::parse_from_str(&key.date, "%Y-%m-%d").unwrap_or_else(|_| now.date_naive())
}

pub fn plan_for(schedule: &Schedule, now: DateTime<Local>) -> &DayPlan {
    weekday_plan(schedule, plan_date(now, schedule))
}

/// Bedtime 20:30 wake 07:00 → locked if now >= 20:30 OR now < 07:00.
/// No wake → locked if now >= bedtime (until midnight).
pub fn in_bedtime(now: NaiveTime, bedtime: &str, wake: &str) -> bool {
    let Some(bed) = parse_hhmm(bedtime) else {
        return false;
    };
    match parse_hhmm(wake) {
        Some(w) if w != bed => {
            if bed <= w {
                now >= bed && now < w
            } else {
                now >= bed || now < w
            }
        }
        _ => now >= bed,
    }
}

pub fn in_window(now: NaiveTime, start: &str, end: &str) -> bool {
    let (Some(s), Some(e)) = (parse_hhmm(start), parse_hhmm(end)) else {
        return false;
    };
    if s <= e {
        now >= s && now <= e
    } else {
        now >= s || now <= e
    }
}

pub fn in_any_window(now: NaiveTime, windows: &[TimeWindow]) -> bool {
    windows.iter().any(|w| in_window(now, &w.start, &w.end))
}

pub fn lock_reasons_at(d: &Device, now: DateTime<Local>) -> Vec<LockReason> {
    let today_wake = weekday_plan(&d.schedule, now.date_naive()).wake.as_str();
    // After midnight, the sleep ends at the upcoming calendar day's wake
    // (weekend 09:00), not yesterday's weekday 07:00.
    let before_today_wake = parse_hhmm(today_wake).is_some_and(|w| now.time() < w);
    let plan = plan_for(&d.schedule, now);
    let wake_for_bed = if before_today_wake {
        today_wake
    } else {
        plan.wake.as_str()
    };
    let mut reasons = Vec::new();
    if in_bedtime(now.time(), &plan.bedtime, wake_for_bed) {
        reasons.push(LockReason::Bedtime);
    }
    if !plan.windows.is_empty() && !in_any_window(now.time(), &plan.windows) {
        reasons.push(LockReason::Window);
    }
    let cap = plan.cap_minutes;
    if cap > 0 && d.minutes_today >= cap.saturating_add(d.extra_minutes) {
        reasons.push(LockReason::Cap);
    }
    reasons
}

pub fn denormalize_today(device: &mut Device) {
    denormalize_today_at(device, Local::now());
}

pub fn denormalize_today_at(device: &mut Device, now: DateTime<Local>) {
    let plan = if let Some(date) = DateKey::parse(&device.date_key)
        .and_then(|k| NaiveDate::parse_from_str(&k.date, "%Y-%m-%d").ok())
    {
        weekday_plan(&device.schedule, date).clone()
    } else {
        plan_for(&device.schedule, now).clone()
    };
    device.limit_minutes = plan.cap_minutes;
    device.bedtime = plan.bedtime;
    device.wake = plan.wake;
}

fn override_active(d: &Device, now: DateTime<Local>) -> bool {
    lock::parse_override_until(d.override_until.as_deref())
        .map(|t| now < t)
        .unwrap_or(false)
}

pub fn sync_device(d: &mut Device) {
    sync_device_at(d, Local::now());
}

pub fn sync_device_at(d: &mut Device, now: DateTime<Local>) {
    denormalize_today_at(d, now);
    let reasons = lock_reasons_at(d, now);
    let locked = if override_active(d, now) {
        false
    } else {
        d.parent_lock || !reasons.is_empty()
    };
    d.locked = locked;
    // Manual parent lock wins the reason and stays on until Unlock, even
    // inside an allowed window. Override codes still bypass (locked=false).
    d.lock_reason = if !locked {
        None
    } else if d.parent_lock {
        Some(lock::REASON_PARENT.to_string())
    } else if let Some(r) = reasons.first() {
        Some(r.label().to_string())
    } else {
        None
    };
    if d.locked {
        d.app_class = None;
        d.app_title = None;
    }
}

fn rollover_child(h: &mut Household) {
    let self_id = h.self_device.id.clone();
    h.self_device.minutes_today = 0;
    h.self_device.extra_minutes = 0;
    h.asks.retain(|a| a.from != self_id);
    for ob in h.outbox.values_mut() {
        ob.asks.clear();
    }
}

/// Child-local evaluate. Parent Role is a no-op.
/// Date part change zeros minutes/extra and expires local asks; parent_lock kept.
pub fn evaluate(h: &mut Household) -> bool {
    evaluate_at(h, Local::now())
}

pub fn evaluate_at(h: &mut Household, now: DateTime<Local>) -> bool {
    if !matches!(h.role, Role::Child) {
        return false;
    }
    let before = (
        h.self_device.locked,
        h.self_device.lock_reason.clone(),
        h.self_device.minutes_today,
        h.self_device.extra_minutes,
        h.self_device.date_key.clone(),
        h.self_device.limit_minutes,
        h.self_device.bedtime.clone(),
        h.self_device.wake.clone(),
    );
    let new_key = date_key(now, Some(calendar_wake(&h.self_device.schedule, now)));
    if let Some(old) = DateKey::parse(&h.self_device.date_key) {
        if old.date != new_key.date {
            rollover_child(h);
        }
    }
    h.self_device.date_key = new_key.encode();
    sync_device_at(&mut h.self_device, now);
    let after = (
        h.self_device.locked,
        h.self_device.lock_reason.clone(),
        h.self_device.minutes_today,
        h.self_device.extra_minutes,
        h.self_device.date_key.clone(),
        h.self_device.limit_minutes,
        h.self_device.bedtime.clone(),
        h.self_device.wake.clone(),
    );
    before != after
}

pub struct PolicyPatch {
    pub schedule: Option<Schedule>,
    pub limit: Option<u32>,
    pub bedtime: Option<String>,
    pub wake: Option<String>,
    pub windows: Option<Vec<TimeWindow>>,
    pub day: Option<String>,
}

fn require_hhmm_required(label: &str, raw: &str) -> anyhow::Result<()> {
    if parse_hhmm(raw).is_none() {
        anyhow::bail!("{label} must be HH:MM");
    }
    Ok(())
}

fn validate_plan(day: &str, plan: &DayPlan) -> anyhow::Result<()> {
    require_hhmm(&format!("{day} bedtime"), &plan.bedtime)?;
    require_hhmm(&format!("{day} wake"), &plan.wake)?;
    for w in &plan.windows {
        require_hhmm_required(&format!("{day} window start"), &w.start)?;
        require_hhmm_required(&format!("{day} window end"), &w.end)?;
    }
    Ok(())
}

fn validate_schedule(schedule: &Schedule) -> anyhow::Result<()> {
    for (key, plan) in Weekdays::KEYS.iter().zip(schedule.weekdays.days()) {
        validate_plan(key, plan)?;
    }
    Ok(())
}

fn normalize_plan(plan: &mut DayPlan) {
    if let Some(t) = normalize_hhmm(&plan.bedtime) {
        plan.bedtime = t;
    }
    if let Some(t) = normalize_hhmm(&plan.wake) {
        plan.wake = t;
    }
    for w in &mut plan.windows {
        if let Some(t) = normalize_hhmm(&w.start) {
            w.start = t;
        }
        if let Some(t) = normalize_hhmm(&w.end) {
            w.end = t;
        }
    }
}

fn normalize_schedule(schedule: &mut Schedule) {
    for plan in schedule.weekdays.days_mut() {
        normalize_plan(plan);
    }
}

fn validate_patch(patch: &PolicyPatch) -> anyhow::Result<()> {
    if let Some(b) = &patch.bedtime {
        require_hhmm("bedtime", b)?;
    }
    if let Some(w) = &patch.wake {
        require_hhmm("wake", w)?;
    }
    if let Some(windows) = &patch.windows {
        for w in windows {
            require_hhmm_required("window start", &w.start)?;
            require_hhmm_required("window end", &w.end)?;
        }
    }
    Ok(())
}

fn apply_shortcuts(plan: &mut DayPlan, patch: &PolicyPatch) {
    if let Some(n) = patch.limit {
        plan.cap_minutes = n;
    }
    if let Some(b) = &patch.bedtime {
        plan.bedtime = normalize_hhmm(b).unwrap_or_else(|| b.trim().to_string());
    }
    if let Some(w) = &patch.wake {
        plan.wake = normalize_hhmm(w).unwrap_or_else(|| w.trim().to_string());
    }
    if let Some(windows) = &patch.windows {
        plan.windows = windows
            .iter()
            .map(|w| TimeWindow {
                start: normalize_hhmm(&w.start).unwrap_or_else(|| w.start.clone()),
                end: normalize_hhmm(&w.end).unwrap_or_else(|| w.end.clone()),
            })
            .collect();
    }
}

fn day_targets(day: Option<&str>) -> anyhow::Result<Vec<&'static str>> {
    match day.map(str::trim).map(str::to_ascii_lowercase) {
        None => Ok(Weekdays::KEYS.to_vec()),
        Some(s) if s.is_empty() || s == "all" => Ok(Weekdays::KEYS.to_vec()),
        Some(s) => {
            if let Some(key) = Weekdays::KEYS.iter().copied().find(|k| *k == s) {
                Ok(vec![key])
            } else {
                anyhow::bail!("day must be mon..sun or all");
            }
        }
    }
}

/// If `schedule` is Some, shortcuts are ignored. Else apply to `--day` or all seven.
pub fn apply_policy_set(
    device: &mut Device,
    patch: PolicyPatch,
    now_millis: u64,
) -> anyhow::Result<u64> {
    if let Some(mut schedule) = patch.schedule {
        validate_schedule(&schedule)?;
        normalize_schedule(&mut schedule);
        device.schedule = schedule;
    } else {
        if patch.limit.is_none()
            && patch.bedtime.is_none()
            && patch.wake.is_none()
            && patch.windows.is_none()
        {
            anyhow::bail!("nothing to set");
        }
        validate_patch(&patch)?;
        let keys = day_targets(patch.day.as_deref())?;
        for key in keys {
            let plan = device.schedule.weekdays.get_mut(key).expect("weekday key");
            apply_shortcuts(plan, &patch);
        }
    }
    let revision = next_revision(device.schedule_revision, now_millis);
    device.schedule_revision = revision;
    denormalize_today(device);
    Ok(revision)
}

/// Minute accounting: 60s of non-idle, unlocked time.
pub fn account_second(h: &mut Household, idle: bool, used_secs: &mut u32) -> bool {
    account_second_at(h, idle, used_secs, Local::now())
}

pub fn account_second_at(
    h: &mut Household,
    idle: bool,
    used_secs: &mut u32,
    now: DateTime<Local>,
) -> bool {
    if !matches!(h.role, Role::Child) {
        return false;
    }
    if h.self_device.locked || idle {
        if h.self_device.locked {
            *used_secs = 0;
        }
        return false;
    }
    *used_secs = used_secs.saturating_add(1);
    if *used_secs >= 60 {
        *used_secs = 0;
        h.self_device.minutes_today = h.self_device.minutes_today.saturating_add(1);
        evaluate_at(h, now);
        return true;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::PathKind;
    use crate::store::Household;
    use chrono::TimeZone;

    fn t(h: u32, m: u32) -> NaiveTime {
        NaiveTime::from_hms_opt(h, m, 0).unwrap()
    }

    fn local(y: i32, mo: u32, d: u32, h: u32, mi: u32) -> DateTime<Local> {
        Local
            .with_ymd_and_hms(y, mo, d, h, mi, 0)
            .single()
            .expect("local dt")
    }

    fn child_at(now: DateTime<Local>) -> Household {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.id = "child".into();
        h.self_device.endpoint_id = "child".into();
        h.self_device.path = PathKind::Lan;
        evaluate_at(&mut h, now);
        h
    }

    #[test]
    fn in_bedtime_wraps_midnight() {
        assert!(in_bedtime(t(20, 30), "20:30", "07:00"));
        assert!(in_bedtime(t(23, 0), "20:30", "07:00"));
        assert!(in_bedtime(t(0, 0), "20:30", "07:00"));
        assert!(in_bedtime(t(6, 59), "20:30", "07:00"));
        assert!(!in_bedtime(t(7, 0), "20:30", "07:00"));
        assert!(!in_bedtime(t(12, 0), "20:30", "07:00"));
        assert!(!in_bedtime(t(20, 29), "20:30", "07:00"));
    }

    #[test]
    fn in_bedtime_no_wake_unlocks_at_midnight() {
        assert!(in_bedtime(t(20, 30), "20:30", ""));
        assert!(in_bedtime(t(23, 59), "20:30", ""));
        assert!(!in_bedtime(t(0, 0), "20:30", ""));
        assert!(!in_bedtime(t(7, 0), "20:30", ""));
    }

    #[test]
    fn in_bedtime_empty_is_false() {
        assert!(!in_bedtime(t(23, 0), "", "07:00"));
    }

    #[test]
    fn date_key_before_wake_is_yesterday() {
        let now = local(2026, 8, 24, 6, 30);
        let k = date_key(now, Some("07:00"));
        assert_eq!(k.date, "2026-08-23");
        assert_eq!(k.wake, "07:00");
        assert_eq!(k.encode(), "2026-08-23|07:00");
    }

    #[test]
    fn date_key_at_wake_is_today() {
        let now = local(2026, 8, 24, 7, 0);
        let k = date_key(now, Some("07:00"));
        assert_eq!(k.date, "2026-08-24");
        assert_eq!(k.wake, "07:00");
    }

    #[test]
    fn date_key_without_wake_is_calendar() {
        let now = local(2026, 8, 24, 0, 30);
        let k = date_key(now, None);
        assert_eq!(k.date, "2026-08-24");
        assert_eq!(k.wake, "");
        assert_eq!(k.encode(), "2026-08-24|");
    }

    #[test]
    fn next_revision_is_max_local_plus_one_and_now_millis() {
        assert_eq!(next_revision(5, 3), 6);
        assert_eq!(next_revision(5, 100), 100);
        assert_eq!(next_revision(100, 100), 101);
        assert_eq!(next_revision(0, 0), 1);
    }

    #[test]
    fn date_key_change_zeros_extra() {
        let mut h = child_at(local(2026, 8, 24, 10, 0));
        h.self_device.minutes_today = 40;
        h.self_device.extra_minutes = 30;
        h.self_device.parent_lock = true;
        h.self_device.override_until =
            Some((Local::now() + chrono::Duration::minutes(10)).to_rfc3339());
        h.asks.push(crate::proto::TimeAsk {
            id: "a1".into(),
            from: h.self_device.id.clone(),
            from_name: "c".into(),
            minutes: 30,
            granted_extra: None,
            date_key: Some(h.self_device.date_key.clone()),
            leave: false,
        });
        h.outbox
            .entry("parent".into())
            .or_default()
            .asks
            .push(crate::proto::TimeAsk {
                id: "a1".into(),
                from: h.self_device.id.clone(),
                from_name: "c".into(),
                minutes: 30,
                granted_extra: None,
                date_key: None,
            leave: false,
        });
        evaluate_at(&mut h, local(2026, 8, 25, 10, 0));
        assert_eq!(h.self_device.minutes_today, 0);
        assert_eq!(h.self_device.extra_minutes, 0);
        assert!(h.self_device.parent_lock);
        assert!(h.self_device.override_until.is_some());
        assert!(h.asks.is_empty());
        assert!(h.outbox.get("parent").unwrap().asks.is_empty());
        assert!(DateKey::date_part(&h.self_device.date_key) == "2026-08-25");
    }

    #[test]
    fn wake_edit_same_date_keeps_minutes() {
        let mut h = child_at(local(2026, 8, 24, 10, 0));
        h.self_device.minutes_today = 40;
        h.self_device.extra_minutes = 15;
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.wake = "08:00".into();
        }
        evaluate_at(&mut h, local(2026, 8, 24, 10, 0));
        assert_eq!(h.self_device.minutes_today, 40);
        assert_eq!(h.self_device.extra_minutes, 15);
        assert_eq!(
            DateKey::parse(&h.self_device.date_key).unwrap().wake,
            "08:00"
        );
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-24");
    }

    #[test]
    fn rollover_keeps_parent_lock() {
        let mut h = child_at(local(2026, 8, 24, 10, 0));
        h.self_device.parent_lock = true;
        h.self_device.locked = true;
        h.self_device.lock_reason = Some(lock::REASON_PARENT.into());
        h.self_device.minutes_today = 40;
        evaluate_at(&mut h, local(2026, 8, 25, 10, 0));
        assert_eq!(h.self_device.minutes_today, 0);
        assert!(h.self_device.parent_lock);
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_PARENT)
        );
    }

    #[test]
    fn parent_evaluate_is_noop() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.minutes_today = 9;
        h.self_device.locked = false;
        assert!(!evaluate_at(&mut h, local(2026, 8, 24, 23, 0)));
        assert_eq!(h.self_device.minutes_today, 9);
        assert!(!h.self_device.locked);
        assert!(h.self_device.date_key.is_empty());
    }

    #[test]
    fn windows_wrapping_midnight() {
        let w = [TimeWindow {
            start: "21:00".into(),
            end: "06:00".into(),
        }];
        assert!(in_any_window(t(21, 0), &w));
        assert!(in_any_window(t(23, 0), &w));
        assert!(in_any_window(t(0, 30), &w));
        assert!(in_any_window(t(6, 0), &w));
        assert!(!in_any_window(t(6, 1), &w));
        assert!(!in_any_window(t(12, 0), &w));
        assert!(!in_any_window(t(20, 59), &w));
    }

    #[test]
    fn empty_windows_are_not_a_restriction() {
        let now = local(2026, 8, 24, 12, 0);
        let mut h = child_at(now);
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.windows.clear();
            day.bedtime.clear();
            day.cap_minutes = 0;
        }
        evaluate_at(&mut h, now);
        assert!(!h.self_device.locked);
        assert!(h.self_device.lock_reason.is_none());
    }

    #[test]
    fn parent_lock_stays_on_inside_allowed_window() {
        let now = local(2026, 8, 24, 12, 0);
        let mut h = child_at(now);
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.windows = vec![TimeWindow {
                start: "07:00".into(),
                end: "20:30".into(),
            }];
            day.bedtime.clear();
            day.cap_minutes = 0;
        }
        evaluate_at(&mut h, now);
        assert!(!h.self_device.locked);
        h.self_device.parent_lock = true;
        evaluate_at(&mut h, now);
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_PARENT)
        );
        h.self_device.parent_lock = false;
        evaluate_at(&mut h, now);
        assert!(!h.self_device.locked);
    }

    #[test]
    fn parent_lock_reason_overrides_bedtime_label() {
        let now = local(2026, 8, 24, 21, 0);
        let mut h = child_at(now);
        evaluate_at(&mut h, now);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_BEDTIME)
        );
        h.self_device.parent_lock = true;
        evaluate_at(&mut h, now);
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_PARENT)
        );
    }

    #[test]
    fn cap_locks_when_minutes_meet_limit_plus_extra() {
        let now = local(2026, 8, 24, 12, 0);
        let mut h = child_at(now);
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.bedtime.clear();
            day.windows.clear();
            day.cap_minutes = 30;
        }
        h.self_device.minutes_today = 30;
        h.self_device.extra_minutes = 0;
        evaluate_at(&mut h, now);
        assert!(h.self_device.locked);
        assert_eq!(h.self_device.lock_reason.as_deref(), Some(lock::REASON_CAP));
        h.self_device.extra_minutes = 10;
        evaluate_at(&mut h, now);
        assert!(!h.self_device.locked);
    }

    #[test]
    fn bedtime_after_midnight_uses_yesterdays_plan() {
        let now = local(2026, 8, 24, 1, 0);
        let mut h = child_at(now);
        evaluate_at(&mut h, now);
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-23");
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_BEDTIME)
        );
    }

    #[test]
    fn policy_set_schedule_ignores_shortcuts() {
        let mut d = Household::new(Role::Child, "c".into()).self_device;
        d.schedule_revision = 5;
        let full = Schedule::default_parent();
        let rev = apply_policy_set(
            &mut d,
            PolicyPatch {
                schedule: Some(full.clone()),
                limit: Some(999),
                bedtime: Some("23:00".into()),
                wake: Some("09:00".into()),
                windows: Some(vec![TimeWindow {
                    start: "08:00".into(),
                    end: "18:00".into(),
                }]),
                day: Some("mon".into()),
            },
            3,
        )
        .unwrap();
        assert_eq!(rev, 6);
        assert_eq!(d.schedule, full);
        assert_eq!(d.schedule_revision, 6);
        assert_eq!(d.limit_minutes, 0);
        assert!(d.bedtime.is_empty());
    }

    #[test]
    fn policy_set_day_shortcut_writes_one_day() {
        let mut d = Household::new(Role::Child, "c".into()).self_device;
        apply_policy_set(
            &mut d,
            PolicyPatch {
                schedule: None,
                limit: Some(45),
                bedtime: Some("21:00".into()),
                wake: None,
                windows: None,
                day: Some("wed".into()),
            },
            50,
        )
        .unwrap();
        assert_eq!(d.schedule.weekdays.wed.cap_minutes, 45);
        assert_eq!(d.schedule.weekdays.wed.bedtime, "21:00");
        assert_eq!(d.schedule.weekdays.mon.cap_minutes, 120);
        assert_eq!(d.schedule.weekdays.mon.bedtime, "20:30");
        assert!(d.schedule_revision >= 50);
    }

    #[test]
    fn policy_set_omitted_day_writes_all_seven() {
        let mut d = Household::new(Role::Child, "c".into()).self_device;
        apply_policy_set(
            &mut d,
            PolicyPatch {
                schedule: None,
                limit: Some(10),
                bedtime: None,
                wake: Some("06:15".into()),
                windows: Some(vec![TimeWindow {
                    start: "06:15".into(),
                    end: "20:00".into(),
                }]),
                day: None,
            },
            1,
        )
        .unwrap();
        for day in d.schedule.weekdays.days() {
            assert_eq!(day.cap_minutes, 10);
            assert_eq!(day.wake, "06:15");
            assert_eq!(day.windows.len(), 1);
        }
    }

    #[test]
    fn child_default_has_window_bedtime_cap() {
        let h = Household::new(Role::Child, "c".into());
        let p = &h.self_device.schedule.weekdays.mon;
        assert_eq!(p.cap_minutes, 120);
        assert_eq!(p.bedtime, "20:30");
        assert_eq!(p.wake, "07:00");
        assert_eq!(p.windows.len(), 1);
        assert_eq!(p.windows[0].start, "07:00");
        assert_eq!(p.windows[0].end, "20:30");
        let parent = Household::new(Role::Parent, "p".into());
        let pp = &parent.self_device.schedule.weekdays.mon;
        assert_eq!(pp.cap_minutes, 0);
        assert!(pp.bedtime.is_empty());
        assert!(pp.wake.is_empty());
        assert!(pp.windows.is_empty());
    }

    #[test]
    fn inbound_revision_strictly_greater() {
        let mut d = Household::new(Role::Child, "c".into()).self_device;
        d.schedule_revision = 10;
        crate::proto::apply_inbound_policy(&mut d, 10, Schedule::default_parent());
        assert_eq!(d.schedule_revision, 10);
        assert_eq!(d.schedule.weekdays.mon.cap_minutes, 120);
        crate::proto::apply_inbound_policy(&mut d, 11, Schedule::default_parent());
        assert_eq!(d.schedule_revision, 11);
        assert_eq!(d.schedule.weekdays.mon.cap_minutes, 0);
    }

    #[test]
    fn parse_hhmm_accepts_unpadded_hour() {
        assert_eq!(parse_hhmm("7:00"), parse_hhmm("07:00"));
        assert_eq!(parse_hhmm("9:00"), NaiveTime::from_hms_opt(9, 0, 0));
        assert!(parse_hhmm("25:00").is_none());
        assert!(parse_hhmm("7:0").is_none());
        assert!(parse_hhmm("7:00am").is_none());
    }

    #[test]
    fn policy_set_schedule_rejects_invalid_bedtime() {
        let mut d = Household::new(Role::Child, "c".into()).self_device;
        let mut s = Schedule::default_child();
        s.weekdays.mon.bedtime = "9:99".into();
        let err = apply_policy_set(
            &mut d,
            PolicyPatch {
                schedule: Some(s),
                limit: None,
                bedtime: None,
                wake: None,
                windows: None,
                day: None,
            },
            1,
        )
        .unwrap_err();
        assert!(err.to_string().contains("HH:MM"));
        assert_eq!(d.schedule.weekdays.mon.bedtime, "20:30");
    }

    #[test]
    fn policy_set_schedule_normalizes_unpadded() {
        let mut d = Household::new(Role::Child, "c".into()).self_device;
        let mut s = Schedule::default_child();
        s.weekdays.mon.bedtime = "9:00".into();
        s.weekdays.mon.wake = "7:00".into();
        apply_policy_set(
            &mut d,
            PolicyPatch {
                schedule: Some(s),
                limit: None,
                bedtime: None,
                wake: None,
                windows: None,
                day: None,
            },
            1,
        )
        .unwrap();
        assert_eq!(d.schedule.weekdays.mon.bedtime, "09:00");
        assert_eq!(d.schedule.weekdays.mon.wake, "07:00");
    }

    fn weekend_sleep_in(h: &mut Household) {
        for day in [
            &mut h.self_device.schedule.weekdays.sat,
            &mut h.self_device.schedule.weekdays.sun,
        ] {
            day.wake = "09:00".into();
            day.windows = vec![TimeWindow {
                start: "09:00".into(),
                end: "20:30".into(),
            }];
        }
    }

    #[test]
    fn weekend_wake_holds_sunday_morning() {
        // Saturday 2026-08-22, Sunday 23. Weekdays wake 07:00; weekend 09:00.
        let sat_pm = local(2026, 8, 22, 22, 0);
        let mut h = child_at(sat_pm);
        weekend_sleep_in(&mut h);
        h.self_device.minutes_today = 40;
        h.self_device.extra_minutes = 10;
        evaluate_at(&mut h, sat_pm);
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-22");
        assert!(h.self_device.locked);

        evaluate_at(&mut h, local(2026, 8, 23, 8, 0));
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-22");
        assert_eq!(h.self_device.minutes_today, 40);
        assert_eq!(h.self_device.extra_minutes, 10);
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_BEDTIME)
        );

        evaluate_at(&mut h, local(2026, 8, 23, 9, 0));
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-23");
        assert_eq!(h.self_device.minutes_today, 0);
        assert_eq!(h.self_device.extra_minutes, 0);
        assert!(!h.self_device.locked);
    }

    #[test]
    fn midnight_with_wake_keeps_counters() {
        let sat_pm = local(2026, 8, 22, 22, 0);
        let mut h = child_at(sat_pm);
        h.self_device.minutes_today = 40;
        h.self_device.extra_minutes = 10;
        evaluate_at(&mut h, sat_pm);
        evaluate_at(&mut h, local(2026, 8, 23, 0, 30));
        assert_eq!(h.self_device.minutes_today, 40);
        assert_eq!(h.self_device.extra_minutes, 10);
        assert!(h.self_device.locked);
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-22");
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(lock::REASON_BEDTIME)
        );
    }

    #[test]
    fn midnight_without_wake_zeros_counters() {
        let sat_pm = local(2026, 8, 22, 22, 0);
        let mut h = child_at(sat_pm);
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.wake.clear();
            day.windows.clear();
        }
        h.self_device.minutes_today = 40;
        h.self_device.extra_minutes = 10;
        evaluate_at(&mut h, sat_pm);
        evaluate_at(&mut h, local(2026, 8, 23, 0, 30));
        assert_eq!(h.self_device.minutes_today, 0);
        assert_eq!(h.self_device.extra_minutes, 0);
        assert!(!h.self_device.locked);
        assert_eq!(DateKey::date_part(&h.self_device.date_key), "2026-08-23");
    }

    #[test]
    fn account_second_counts_unlocked_non_idle_and_idle_does_not() {
        let now = local(2026, 8, 24, 12, 0);
        let mut h = child_at(now);
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.bedtime.clear();
            day.windows.clear();
            day.cap_minutes = 1;
        }
        evaluate_at(&mut h, now);
        assert!(!h.self_device.locked);
        let mut used = 0;
        for _ in 0..59 {
            assert!(!account_second_at(&mut h, false, &mut used, now));
        }
        assert_eq!(h.self_device.minutes_today, 0);
        assert!(account_second_at(&mut h, false, &mut used, now));
        assert_eq!(h.self_device.minutes_today, 1);
        assert_eq!(used, 0);
        assert!(h.self_device.locked);
        assert_eq!(h.self_device.lock_reason.as_deref(), Some(lock::REASON_CAP));

        let mut idle_h = child_at(now);
        for day in idle_h.self_device.schedule.weekdays.days_mut() {
            day.bedtime.clear();
            day.windows.clear();
            day.cap_minutes = 1;
        }
        evaluate_at(&mut idle_h, now);
        let mut idle_used = 0;
        for _ in 0..60 {
            assert!(!account_second_at(&mut idle_h, true, &mut idle_used, now));
        }
        assert_eq!(idle_h.self_device.minutes_today, 0);
        assert_eq!(idle_used, 0);
        assert!(!idle_h.self_device.locked);
    }

    #[test]
    fn grant_while_cap_locked_unlocks_iff_extra_applied() {
        let now = local(2026, 8, 24, 12, 0);
        let mut h = child_at(now);
        for day in h.self_device.schedule.weekdays.days_mut() {
            day.bedtime.clear();
            day.windows.clear();
            day.cap_minutes = 120;
        }
        h.self_device.minutes_today = 120;
        h.self_device.extra_minutes = 0;
        evaluate_at(&mut h, now);
        assert!(h.self_device.locked);
        assert_eq!(h.self_device.lock_reason.as_deref(), Some(lock::REASON_CAP));

        let key = h.self_device.date_key.clone();
        assert!(crate::proto::apply_extra_for_date(
            &mut h.self_device,
            &key,
            30
        ));
        evaluate_at(&mut h, now);
        assert!(!h.self_device.locked);
        assert!(!h.self_device.parent_lock);

        h.self_device.extra_minutes = 0;
        h.self_device.parent_lock = true;
        evaluate_at(&mut h, now);
        assert!(crate::proto::apply_extra_for_date(
            &mut h.self_device,
            &key,
            30
        ));
        evaluate_at(&mut h, now);
        assert!(h.self_device.parent_lock);
        assert!(h.self_device.locked);

        h.self_device.parent_lock = false;
        h.self_device.extra_minutes = 0;
        evaluate_at(&mut h, now);
        assert!(h.self_device.locked);
        assert!(!crate::proto::apply_extra_for_date(
            &mut h.self_device,
            "2026-08-23|07:00",
            30
        ));
        evaluate_at(&mut h, now);
        assert_eq!(h.self_device.extra_minutes, 0);
        assert!(h.self_device.locked);
        assert_eq!(h.self_device.lock_reason.as_deref(), Some(lock::REASON_CAP));
    }
}
