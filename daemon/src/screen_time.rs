use crate::hypr::Focus;
use crate::store::Household;
use chrono::{Datelike, Local, NaiveTime};

pub fn tick(household: &mut Household, idle: bool, focus: Option<Focus>) {
    if !matches!(household.role, crate::proto::Role::Child) {
        return;
    }
    if household.self_device.locked {
        household.self_device.app_class = None;
        household.self_device.app_title = None;
        return;
    }
    if past_bedtime(&household.self_device.bedtime) {
        household.self_device.locked = true;
        household.self_device.lock_reason = Some(crate::lock::REASON_BEDTIME.into());
        household.self_device.app_class = None;
        household.self_device.app_title = None;
        return;
    }
    if idle {
        return;
    }
    if let Some(focus) = focus {
        household.self_device.app_class = focus.class;
        household.self_device.app_title = focus.title;
    }
    let cap = household.self_device.limit_minutes + household.self_device.extra_minutes;
    household.self_device.minutes_today = household.self_device.minutes_today.saturating_add(1);
    if cap > 0 && household.self_device.minutes_today >= cap {
        household.self_device.locked = true;
        household.self_device.lock_reason = Some(crate::lock::REASON_CAP.into());
        household.self_device.app_class = None;
        household.self_device.app_title = None;
    }
}

pub fn rollover_if_needed(last_day: &mut u32, household: &mut Household) {
    let today = Local::now().ordinal();
    if *last_day != today {
        household.self_device.minutes_today = 0;
        household.self_device.extra_minutes = 0;
        // parent_lock is sticky across midnight; schedule re-eval is PR 5.
        if !household.self_device.parent_lock {
            household.self_device.locked = false;
            household.self_device.lock_reason = None;
        }
        *last_day = today;
    }
}

fn past_bedtime(bedtime: &str) -> bool {
    if bedtime.is_empty() {
        return false;
    }
    let Ok(t) = NaiveTime::parse_from_str(bedtime, "%H:%M") else {
        return false;
    };
    let now = Local::now().time();
    now >= t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Role;
    use crate::store::Household;

    #[test]
    fn rollover_keeps_parent_lock() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.parent_lock = true;
        h.self_device.locked = true;
        h.self_device.lock_reason = Some(crate::lock::REASON_PARENT.into());
        h.self_device.minutes_today = 40;
        let mut last = Local::now().ordinal().wrapping_sub(1);
        rollover_if_needed(&mut last, &mut h);
        assert_eq!(h.self_device.minutes_today, 0);
        assert!(h.self_device.parent_lock);
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(crate::lock::REASON_PARENT)
        );
    }
}
