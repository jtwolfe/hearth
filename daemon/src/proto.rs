use serde::{Deserialize, Serialize};

pub const ALPN: &[u8] = b"hearth/0";
pub const SOCKET_NAME: &str = "hearthd.sock";
pub const SCHEMA_V2: u32 = 2;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    Parent,
    Child,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Lan,
    Direct,
    Relay,
    Offline,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TimeWindow {
    #[serde(default)]
    pub start: String,
    #[serde(default)]
    pub end: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct DayPlan {
    #[serde(default)]
    pub windows: Vec<TimeWindow>,
    #[serde(default)]
    pub bedtime: String,
    #[serde(default)]
    pub wake: String,
    #[serde(default)]
    pub cap_minutes: u32,
}

impl DayPlan {
    pub fn from_v1(limit_minutes: u32, bedtime: &str, wake: &str) -> Self {
        Self {
            windows: Vec::new(),
            bedtime: bedtime.to_string(),
            wake: wake.to_string(),
            cap_minutes: limit_minutes,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Weekdays {
    #[serde(default)]
    pub mon: DayPlan,
    #[serde(default)]
    pub tue: DayPlan,
    #[serde(default)]
    pub wed: DayPlan,
    #[serde(default)]
    pub thu: DayPlan,
    #[serde(default)]
    pub fri: DayPlan,
    #[serde(default)]
    pub sat: DayPlan,
    #[serde(default)]
    pub sun: DayPlan,
}

impl Weekdays {
    pub fn all(plan: DayPlan) -> Self {
        Self {
            mon: plan.clone(),
            tue: plan.clone(),
            wed: plan.clone(),
            thu: plan.clone(),
            fri: plan.clone(),
            sat: plan.clone(),
            sun: plan,
        }
    }

    pub fn days(&self) -> [&DayPlan; 7] {
        [
            &self.mon, &self.tue, &self.wed, &self.thu, &self.fri, &self.sat, &self.sun,
        ]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Schedule {
    #[serde(default)]
    pub timezone: String,
    #[serde(default)]
    pub weekdays: Weekdays,
}

impl Schedule {
    pub fn from_v1(limit_minutes: u32, bedtime: &str, wake: &str) -> Self {
        Self {
            timezone: "Local".into(),
            weekdays: Weekdays::all(DayPlan::from_v1(limit_minutes, bedtime, wake)),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct OverrideSpec {
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub nonce: String,
    #[serde(default)]
    pub expires_at: String,
    #[serde(default)]
    pub minutes: u32,
    #[serde(default)]
    pub used: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Outbox {}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: String,
    pub from: String,
    pub to: String,
    pub body: String,
    #[serde(default)]
    pub ts: String,
    #[serde(default)]
    pub read: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub hostname: String,
    pub role: Role,
    pub paired: bool,
    pub online: bool,
    pub place: String,
    pub app_class: Option<String>,
    pub app_title: Option<String>,
    pub minutes_today: u32,
    pub limit_minutes: u32,
    pub extra_minutes: u32,
    pub bedtime: String,
    pub wake: String,
    pub update_available: bool,
    pub locked: bool,
    pub endpoint_id: String,
    pub path: PathKind,
    #[serde(default)]
    pub schedule: Schedule,
    #[serde(default)]
    pub schedule_revision: u64,
    #[serde(default)]
    pub parent_lock: bool,
    #[serde(default)]
    pub r#override: Option<OverrideSpec>,
    #[serde(default)]
    pub override_until: Option<String>,
    #[serde(default)]
    pub date_key: String,
    #[serde(default)]
    pub tz: String,
    #[serde(default)]
    pub lock_reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeAsk {
    pub id: String,
    pub from: String,
    pub from_name: String,
    pub minutes: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Pairing {
    pub code: String,
    pub ticket: String,
    pub host_id: String,
    pub guest_id: Option<String>,
    pub guest_endpoint: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Status {
    pub ok: bool,
    pub role: Role,
    #[serde(rename = "self")]
    pub self_device: Device,
    pub devices: Vec<Device>,
    pub pairing: Option<Pairing>,
    pub asks: Vec<TimeAsk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Wire {
    Hello {
        device: Device,
    },
    Heartbeat {
        device: Device,
    },
    Policy {
        device_id: String,
        limit_minutes: u32,
        bedtime: String,
    },
    Grant {
        minutes: u32,
    },
    Lock {
        locked: bool,
    },
    Ask {
        minutes: u32,
        from_name: String,
    },
    UpdatePush,
    PairOffer {
        code: String,
        ticket: String,
    },
    PairAck {
        endpoint_id: String,
        name: String,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Rpc {
    Status,
    PairCreate,
    PairJoin {
        code: String,
    },
    PairConfirm,
    PairCancel,
    Grant {
        id: String,
        minutes: u32,
    },
    Lock {
        id: String,
    },
    Unlock {
        id: String,
    },
    UpdatePush {
        id: String,
    },
    Ask {
        minutes: u32,
    },
    PolicySet {
        id: String,
        limit: Option<u32>,
        bedtime: Option<String>,
    },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RpcReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<Status>,
}
