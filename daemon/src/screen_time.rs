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
        household.self_device.app_class = None;
        household.self_device.app_title = None;
    }
}

pub fn rollover_if_needed(last_day: &mut u32, household: &mut Household) {
    let today = Local::now().ordinal();
    if *last_day != today {
        household.self_device.minutes_today = 0;
        household.self_device.extra_minutes = 0;
        household.self_device.locked = false;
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
