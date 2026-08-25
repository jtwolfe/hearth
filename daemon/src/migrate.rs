use crate::proto::{ChatMessage, Device, Schedule, SCHEMA_V2};
use crate::store::Household;
use std::collections::{BTreeMap, BTreeSet};
use tracing::info;

pub fn apply_v1_schedules_if_needed(household: &mut Household) {
    if household.schema >= SCHEMA_V2 {
        return;
    }
    apply_v1_schedule(&mut household.self_device);
    for device in household.peers.values_mut() {
        apply_v1_schedule(device);
    }
}

fn apply_v1_schedule(device: &mut Device) {
    device.schedule = Schedule::from_v1(device.limit_minutes, &device.bedtime, &device.wake);
    device.date_key.clear();
}

/// Apply the bound endpoint id. Reads the pre-bind `self.endpoint_id` (ephemeral on v1).
pub fn apply_bound_id(household: &mut Household, endpoint_id: &str) {
    rekey(household, endpoint_id);
}

/// Canonical device id is the bound endpoint id. Drop peers keyed by a previous ephemeral id.
pub fn rekey(household: &mut Household, endpoint_id: &str) {
    let old_self_id = household.self_device.id.clone();
    let old_self_eid = household.self_device.endpoint_id.clone();

    let mut rename: BTreeMap<String, String> = BTreeMap::new();
    rename.insert(old_self_id.clone(), endpoint_id.to_string());
    if !old_self_eid.is_empty() && old_self_eid != old_self_id {
        rename.insert(old_self_eid.clone(), endpoint_id.to_string());
    }

    household.self_device.id = endpoint_id.to_string();
    household.self_device.endpoint_id = endpoint_id.to_string();

    let old_peers = std::mem::take(&mut household.peers);
    let mut kept = BTreeMap::new();
    let mut dropped: BTreeSet<String> = BTreeSet::new();
    for (key, mut device) in old_peers {
        let stale = !old_self_eid.is_empty()
            && old_self_eid != endpoint_id
            && (key == old_self_eid
                || device.id == old_self_eid
                || device.endpoint_id == old_self_eid);
        if stale {
            info!(peer = %key, "rekey dropped stale peer");
            dropped.insert(key);
            dropped.insert(device.id);
            if !device.endpoint_id.is_empty() {
                dropped.insert(device.endpoint_id);
            }
            continue;
        }

        let new_key = if !device.endpoint_id.is_empty() {
            device.endpoint_id.clone()
        } else if key == old_self_id || device.id == old_self_id {
            endpoint_id.to_string()
        } else {
            key.clone()
        };

        rename.insert(key, new_key.clone());
        if device.id != new_key {
            rename.insert(device.id.clone(), new_key.clone());
        }
        device.id = new_key.clone();
        kept.insert(new_key, device);
    }
    household.peers = kept;

    household.asks.retain(|ask| !dropped.contains(&ask.from));
    for ask in &mut household.asks {
        if let Some(n) = rename.get(&ask.from) {
            ask.from = n.clone();
        }
    }

    let old_messages = std::mem::take(&mut household.messages);
    let mut messages: BTreeMap<String, Vec<ChatMessage>> = BTreeMap::new();
    for (key, mut thread) in old_messages {
        if dropped.contains(&key) {
            continue;
        }
        for msg in &mut thread {
            if let Some(n) = rename.get(&msg.from) {
                msg.from = n.clone();
            }
            if let Some(n) = rename.get(&msg.to) {
                msg.to = n.clone();
            }
        }
        let new_key = rename.get(&key).cloned().unwrap_or(key);
        messages.entry(new_key).or_default().extend(thread);
    }
    household.messages = messages;

    let old_seen = std::mem::take(&mut household.seen_message_ids);
    let mut seen: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (key, ids) in old_seen {
        if dropped.contains(&key) {
            continue;
        }
        let new_key = rename.get(&key).cloned().unwrap_or(key);
        let dest = seen.entry(new_key).or_default();
        for id in ids {
            crate::proto::remember_message_id(dest, &id);
        }
    }
    household.seen_message_ids = seen;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{ChatMessage, PathKind, Role, TimeAsk};
    use crate::store::{self, Household};

    fn device(id: &str, endpoint_id: &str, limit: u32, bedtime: &str, wake: &str) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            hostname: id.into(),
            role: Role::Child,
            paired: true,
            online: true,
            place: "home".into(),
            app_class: None,
            app_title: None,
            minutes_today: 0,
            limit_minutes: limit,
            extra_minutes: 0,
            bedtime: bedtime.into(),
            wake: wake.into(),
            update_available: false,
            locked: false,
            endpoint_id: endpoint_id.into(),
            path: PathKind::Lan,
            schedule: Schedule::default(),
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

    const V1_JSON: &str = r#"{
        "role": "child",
        "self_device": {
            "id": "child-a-omarchy",
            "name": "child-a",
            "hostname": "child-a-omarchy",
            "role": "child",
            "paired": false,
            "online": true,
            "place": "home",
            "app_class": null,
            "app_title": null,
            "minutes_today": 12,
            "limit_minutes": 90,
            "extra_minutes": 0,
            "bedtime": "21:00",
            "wake": "06:30",
            "update_available": false,
            "locked": false,
            "endpoint_id": "",
            "path": "lan"
        },
        "peers": {
            "kid-omarchy": {
                "id": "kid-omarchy",
                "name": "kid",
                "hostname": "kid-omarchy",
                "role": "child",
                "paired": true,
                "online": false,
                "place": "home",
                "app_class": null,
                "app_title": null,
                "minutes_today": 0,
                "limit_minutes": 60,
                "extra_minutes": 0,
                "bedtime": "20:00",
                "wake": "07:15",
                "update_available": false,
                "locked": false,
                "endpoint_id": "",
                "path": "offline"
            }
        },
        "asks": []
    }"#;

    #[test]
    fn v1_json_fills_seven_day_schedule() {
        let dir = store::test_dir();
        let path = dir.join("household.json");
        std::fs::write(&path, V1_JSON).unwrap();
        let mut h = store::load(&path).unwrap();
        assert!(h.schema < SCHEMA_V2);
        apply_v1_schedules_if_needed(&mut h);

        assert_eq!(h.self_device.schedule.timezone, "Local");
        assert!(h.self_device.date_key.is_empty());
        for day in h.self_device.schedule.weekdays.days() {
            assert_eq!(day.cap_minutes, 90);
            assert_eq!(day.bedtime, "21:00");
            assert_eq!(day.wake, "06:30");
            assert!(day.windows.is_empty());
        }

        let kid = h.peers.get("kid-omarchy").unwrap();
        assert_eq!(kid.schedule.timezone, "Local");
        for day in kid.schedule.weekdays.days() {
            assert_eq!(day.cap_minutes, 60);
            assert_eq!(day.bedtime, "20:00");
            assert_eq!(day.wake, "07:15");
        }

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rekey_hostname_to_endpoint_after_bind() {
        let dir = store::test_dir();
        let key_path = dir.join("endpoint.key");
        let secret = crate::mesh::load_or_create_key(&key_path).unwrap();
        // Same public id Mesh::bind would report after persisting the key.
        let endpoint_id = secret.public().to_string();

        let mut h = Household::new(Role::Parent, "parent".into());
        h.schema = 0;
        h.self_device.id = "parent-host".into();
        h.self_device.hostname = "parent-host".into();
        h.self_device.endpoint_id.clear();

        let kid_eid = "b".repeat(64);
        let mut kid = device("kid-host", &kid_eid, 120, "20:30", "07:00");
        kid.hostname = "kid-host".into();
        h.peers.insert("kid-host".into(), kid);

        h.asks.push(TimeAsk {
            id: "ask-1".into(),
            from: "kid-host".into(),
            from_name: "kid".into(),
            minutes: 30,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        h.asks.push(TimeAsk {
            id: "ask-2".into(),
            from: "parent-host".into(),
            from_name: "parent".into(),
            minutes: 15,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        h.messages.insert(
            "kid-host".into(),
            vec![ChatMessage {
                id: "m1".into(),
                from: "parent-host".into(),
                to: "kid-host".into(),
                body: "hi".into(),
                ts: String::new(),
                read: false,
            }],
        );
        h.seen_message_ids
            .insert("kid-host".into(), vec!["m1".into(), "m-dropped".into()]);

        apply_bound_id(&mut h, &endpoint_id);

        assert_eq!(h.self_device.id, endpoint_id);
        assert_eq!(h.self_device.endpoint_id, endpoint_id);
        assert!(h.peers.get("kid-host").is_none());
        let kid = h.peers.get(&kid_eid).expect("peer rekeyed by endpoint id");
        assert_eq!(kid.id, kid_eid);
        assert_eq!(h.asks[0].from, kid_eid);
        assert_eq!(h.asks[1].from, endpoint_id);
        let msgs = h.messages.get(&kid_eid).expect("messages rekeyed");
        assert_eq!(msgs[0].from, endpoint_id);
        assert_eq!(msgs[0].to, kid_eid);
        let seen = h
            .seen_message_ids
            .get(&kid_eid)
            .expect("seen message ids rekeyed");
        assert_eq!(seen, &["m1".to_string(), "m-dropped".to_string()]);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn rekey_drops_stale_ephemeral_peer() {
        let new_id = "c".repeat(64);
        let old_eid = "d".repeat(64);
        let mut h = Household::new(Role::Parent, "parent".into());
        h.self_device.id = "parent-host".into();
        h.self_device.endpoint_id = old_eid.clone();
        h.peers
            .insert(old_eid.clone(), device(&old_eid, &old_eid, 0, "", "07:00"));
        h.asks.push(TimeAsk {
            id: "ask-ghost".into(),
            from: old_eid.clone(),
            from_name: "ghost".into(),
            minutes: 30,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        h.asks.push(TimeAsk {
            id: "ask-self".into(),
            from: "parent-host".into(),
            from_name: "parent".into(),
            minutes: 15,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        h.messages.insert(
            old_eid.clone(),
            vec![ChatMessage {
                id: "m-ghost".into(),
                from: old_eid.clone(),
                to: "parent-host".into(),
                body: "stale".into(),
                ts: String::new(),
                read: false,
            }],
        );
        h.seen_message_ids
            .insert(old_eid.clone(), vec!["m-ghost".into()]);

        // Production order: apply_bound_id without clobbering self.endpoint_id first.
        apply_bound_id(&mut h, &new_id);

        assert_eq!(h.self_device.id, new_id);
        assert_eq!(h.self_device.endpoint_id, new_id);
        assert!(h.peers.is_empty(), "stale pre-PR1 peer must be dropped");
        assert_eq!(h.asks.len(), 1);
        assert_eq!(h.asks[0].id, "ask-self");
        assert_eq!(h.asks[0].from, new_id);
        assert!(
            h.messages.get(&old_eid).is_none(),
            "ghost message thread must be dropped"
        );
        assert!(
            h.seen_message_ids.get(&old_eid).is_none(),
            "ghost seen ids must be dropped"
        );
    }
}
