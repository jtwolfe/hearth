use crate::proto::{Device, PathKind, Role, Status, TimeAsk};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Household {
    pub role: Role,
    pub self_device: Device,
    pub peers: BTreeMap<String, Device>,
    pub asks: Vec<TimeAsk>,
}

impl Household {
    pub fn new(role: Role, name: String) -> Self {
        let hostname = hostname();
        let self_device = Device {
            id: hostname.clone(),
            name,
            hostname: hostname.clone(),
            role: role.clone(),
            paired: matches!(role, Role::Parent),
            online: true,
            place: "home".into(),
            app_class: None,
            app_title: None,
            minutes_today: 0,
            limit_minutes: if matches!(role, Role::Child) { 120 } else { 0 },
            extra_minutes: 0,
            bedtime: if matches!(role, Role::Child) {
                "20:30".into()
            } else {
                String::new()
            },
            wake: "07:00".into(),
            update_available: false,
            locked: false,
            endpoint_id: String::new(),
            path: PathKind::Lan,
        };
        Self {
            role,
            self_device,
            peers: BTreeMap::new(),
            asks: Vec::new(),
        }
    }

    pub fn status(&self, pairing: Option<crate::proto::Pairing>) -> Status {
        let mut devices: Vec<Device> = self.peers.values().cloned().collect();
        devices.insert(0, self.self_device.clone());
        Status {
            ok: true,
            role: self.role.clone(),
            self_device: self.self_device.clone(),
            devices,
            pairing,
            asks: self.asks.clone(),
        }
    }

    pub fn peer_mut(&mut self, id: &str) -> Option<&mut Device> {
        if self.self_device.id == id {
            Some(&mut self.self_device)
        } else {
            self.peers.get_mut(id)
        }
    }
}

pub fn data_dir() -> anyhow::Result<PathBuf> {
    let base = directories::ProjectDirs::from("org", "omarchy", "hearth")
        .context("project dirs")?;
    let dir = base.data_dir();
    std::fs::create_dir_all(dir)?;
    Ok(dir.to_path_buf())
}

pub fn load(path: &Path) -> anyhow::Result<Household> {
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn save(path: &Path, household: &Household) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(household)?)?;
    std::fs::rename(tmp, path)?;
    Ok(())
}

pub fn household_path() -> anyhow::Result<PathBuf> {
    Ok(data_dir()?.join("household.json"))
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "omarchy".into())
}
