use crate::proto::{
    ChatMessage, Device, Outbox, Pairing, PathKind, Role, Schedule, Status, TimeAsk, SCHEMA_V2,
};
use anyhow::Context;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Household {
    #[serde(default)]
    pub schema: u32,
    pub role: Role,
    pub self_device: Device,
    pub peers: BTreeMap<String, Device>,
    pub asks: Vec<TimeAsk>,
    #[serde(default)]
    pub messages: BTreeMap<String, Vec<ChatMessage>>,
    #[serde(default)]
    pub outbox: BTreeMap<String, Outbox>,
    #[serde(default)]
    pub pairing: Option<Pairing>,
}

impl Household {
    pub fn new(role: Role, name: String) -> Self {
        let hostname = hostname();
        let is_child = matches!(role, Role::Child);
        let limit_minutes = if is_child { 120 } else { 0 };
        let bedtime = if is_child {
            "20:30".into()
        } else {
            String::new()
        };
        let wake = String::from("07:00");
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
            limit_minutes,
            extra_minutes: 0,
            bedtime: bedtime.clone(),
            wake: wake.clone(),
            update_available: false,
            locked: false,
            endpoint_id: String::new(),
            path: PathKind::Lan,
            schedule: Schedule::from_v1(limit_minutes, &bedtime, &wake),
            schedule_revision: 0,
            parent_lock: false,
            r#override: None,
            override_until: None,
            date_key: String::new(),
            tz: String::new(),
            lock_reason: None,
        };
        Self {
            schema: SCHEMA_V2,
            role,
            self_device,
            peers: BTreeMap::new(),
            asks: Vec::new(),
            messages: BTreeMap::new(),
            outbox: BTreeMap::new(),
            pairing: None,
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
            mesh_ready: false,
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
    let base =
        directories::ProjectDirs::from("org", "omarchy", "hearth").context("project dirs")?;
    let dir = base.data_dir();
    std::fs::create_dir_all(dir)?;
    Ok(dir.to_path_buf())
}

pub fn load(path: &Path) -> anyhow::Result<Household> {
    let raw = std::fs::read_to_string(path)?;
    Ok(serde_json::from_str(&raw)?)
}

pub fn save(path: &Path, household: &Household) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec_pretty(household)?;
    write_bytes_600(path, &bytes)
}

/// Copy `household.json` to `household.json.bak-v1` once, before the first schema-2 save.
pub fn backup_v1_once(path: &Path) -> anyhow::Result<()> {
    if !path.exists() {
        return Ok(());
    }
    let bak = path.with_file_name("household.json.bak-v1");
    if bak.exists() {
        return Ok(());
    }
    std::fs::copy(path, &bak).context("backup household.json.bak-v1")?;
    set_mode_600(&bak).context("chmod household.json.bak-v1")?;
    Ok(())
}

pub fn household_path() -> anyhow::Result<PathBuf> {
    Ok(data_dir()?.join("household.json"))
}

pub fn endpoint_key_path() -> anyhow::Result<PathBuf> {
    Ok(data_dir()?.join("endpoint.key"))
}

pub(crate) fn write_bytes_600(path: &Path, bytes: &[u8]) -> anyhow::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts
            .open(&tmp)
            .with_context(|| format!("open {}", tmp.display()))?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    set_mode_600(&tmp)?;
    std::fs::rename(&tmp, path).with_context(|| format!("rename {}", path.display()))?;
    set_mode_600(path)?;
    Ok(())
}

fn exclusive_tmp_path(path: &Path) -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "key".into());
    path.with_file_name(format!("{}.{}.{}.tmp", name, std::process::id(), seq))
}

/// Persist `bytes` only if `path` does not already exist.
///
/// Dest is never created empty: a unique tmp is filled, then hard-linked into
/// place. Crash before the link leaves dest missing so the next start may mint.
pub(crate) fn write_bytes_600_exclusive(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = exclusive_tmp_path(path);
    let written = (|| -> std::io::Result<()> {
        let mut opts = OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let mut f = opts.open(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        set_mode_600(&tmp)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }

    match std::fs::hard_link(&tmp, path) {
        Ok(()) => {
            let _ = std::fs::remove_file(&tmp);
            set_mode_600(path)?;
            Ok(())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&tmp);
            Err(e)
        }
    }
}

pub(crate) fn set_mode_600(path: &Path) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(path)?.permissions();
        perms.set_mode(0o600);
        std::fs::set_permissions(path, perms)?;
    }
    let _ = path;
    Ok(())
}

fn hostname() -> String {
    std::fs::read_to_string("/etc/hostname")
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "omarchy".into())
}

#[cfg(test)]
pub(crate) fn test_dir() -> PathBuf {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let p = std::env::temp_dir().join(format!(
        "hearth-test-{}-{}-{}",
        std::process::id(),
        SEQ.fetch_add(1, Ordering::Relaxed),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    std::fs::create_dir_all(&p).unwrap();
    p
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn household_json_created_0o600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir();
        let path = dir.join("household.json");
        let h = Household::new(Role::Parent, "child-a".into());
        save(&path, &h).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exclusive_dest_is_32_bytes_and_cleans_tmp() {
        let dir = test_dir();
        let path = dir.join("endpoint.key");
        write_bytes_600_exclusive(&path, &[7u8; 32]).unwrap();
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        assert_eq!(std::fs::read(&path).unwrap(), [7u8; 32]);
        let leftovers: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        assert_eq!(
            leftovers.len(),
            1,
            "unique tmp must not remain: {leftovers:?}"
        );
        assert_eq!(leftovers[0], "endpoint.key");
        let err = write_bytes_600_exclusive(&path, &[9u8; 32]).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), [7u8; 32]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn bak_v1_created_0o600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir();
        let path = dir.join("household.json");
        std::fs::write(&path, b"{\"role\":\"parent\"}").unwrap();
        backup_v1_once(&path).unwrap();
        let bak = dir.join("household.json.bak-v1");
        let mode = std::fs::metadata(&bak).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let again = backup_v1_once(&path);
        assert!(again.is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }
}
