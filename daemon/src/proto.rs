use serde::{Deserialize, Serialize};

pub const ALPN: &[u8] = b"hearth/0";
pub const SOCKET_NAME: &str = "hearthd.sock";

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
    Hello { device: Device },
    Heartbeat { device: Device },
    Policy {
        device_id: String,
        limit_minutes: u32,
        bedtime: String,
    },
    Grant { minutes: u32 },
    Lock { locked: bool },
    Ask { minutes: u32, from_name: String },
    UpdatePush,
    PairOffer { code: String, ticket: String },
    PairAck { endpoint_id: String, name: String },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
pub enum Rpc {
    Status,
    PairCreate,
    PairJoin { code: String },
    PairConfirm,
    PairCancel,
    Grant { id: String, minutes: u32 },
    Lock { id: String },
    Unlock { id: String },
    UpdatePush { id: String },
    Ask { minutes: u32 },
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
