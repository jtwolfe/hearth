use chrono::{DateTime, Datelike, NaiveDate, TimeZone, Utc, Weekday};
use serde::{Deserialize, Serialize};

/// Pending asks expire after 30 minutes (parent card and child outbox).
pub const ASK_TTL_MINUTES: i64 = 30;

pub const ALPN: &[u8] = b"hearth/1";
pub const SOCKET_NAME: &str = "hearthd.sock";
pub const SCHEMA_V2: u32 = 2;
pub const MAX_FRAME: usize = 64 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    #[default]
    Parent,
    Child,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PathKind {
    Lan,
    Direct,
    Relay,
    #[default]
    Offline,
}

impl PathKind {
    pub fn place(self) -> &'static str {
        match self {
            Self::Lan => "home",
            Self::Direct | Self::Relay => "school",
            Self::Offline => "offline",
        }
    }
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

    /// Child default: 07:00–20:30 window, bedtime 20:30, wake 07:00, cap 120.
    pub fn default_child() -> Self {
        Self {
            windows: vec![TimeWindow {
                start: "07:00".into(),
                end: "20:30".into(),
            }],
            bedtime: "20:30".into(),
            wake: "07:00".into(),
            cap_minutes: 120,
        }
    }

    /// Parent: no cap, no bedtime, no windows.
    pub fn default_parent() -> Self {
        Self::default()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Weekdays {
    #[serde(default = "DayPlan::default_child")]
    pub mon: DayPlan,
    #[serde(default = "DayPlan::default_child")]
    pub tue: DayPlan,
    #[serde(default = "DayPlan::default_child")]
    pub wed: DayPlan,
    #[serde(default = "DayPlan::default_child")]
    pub thu: DayPlan,
    #[serde(default = "DayPlan::default_child")]
    pub fri: DayPlan,
    #[serde(default = "DayPlan::default_child")]
    pub sat: DayPlan,
    #[serde(default = "DayPlan::default_child")]
    pub sun: DayPlan,
}

impl Weekdays {
    pub const KEYS: [&'static str; 7] = ["mon", "tue", "wed", "thu", "fri", "sat", "sun"];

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

    pub fn days_mut(&mut self) -> [&mut DayPlan; 7] {
        [
            &mut self.mon,
            &mut self.tue,
            &mut self.wed,
            &mut self.thu,
            &mut self.fri,
            &mut self.sat,
            &mut self.sun,
        ]
    }

    pub fn for_weekday(&self, wd: Weekday) -> &DayPlan {
        match wd {
            Weekday::Mon => &self.mon,
            Weekday::Tue => &self.tue,
            Weekday::Wed => &self.wed,
            Weekday::Thu => &self.thu,
            Weekday::Fri => &self.fri,
            Weekday::Sat => &self.sat,
            Weekday::Sun => &self.sun,
        }
    }

    pub fn get(&self, day: &str) -> Option<&DayPlan> {
        match day {
            "mon" => Some(&self.mon),
            "tue" => Some(&self.tue),
            "wed" => Some(&self.wed),
            "thu" => Some(&self.thu),
            "fri" => Some(&self.fri),
            "sat" => Some(&self.sat),
            "sun" => Some(&self.sun),
            _ => None,
        }
    }

    pub fn get_mut(&mut self, day: &str) -> Option<&mut DayPlan> {
        match day {
            "mon" => Some(&mut self.mon),
            "tue" => Some(&mut self.tue),
            "wed" => Some(&mut self.wed),
            "thu" => Some(&mut self.thu),
            "fri" => Some(&mut self.fri),
            "sat" => Some(&mut self.sat),
            "sun" => Some(&mut self.sun),
            _ => None,
        }
    }

    pub fn for_date_key(&self, date_key: &str) -> &DayPlan {
        let date = date_key.split('|').next().unwrap_or(date_key);
        if let Ok(d) = NaiveDate::parse_from_str(date, "%Y-%m-%d") {
            return self.for_weekday(d.weekday());
        }
        &self.mon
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

    pub fn default_child() -> Self {
        Self {
            timezone: "Local".into(),
            weekdays: Weekdays::all(DayPlan::default_child()),
        }
    }

    pub fn default_parent() -> Self {
        Self {
            timezone: "Local".into(),
            weekdays: Weekdays::all(DayPlan::default_parent()),
        }
    }

    pub fn for_role(role: &Role) -> Self {
        match role {
            Role::Child => Self::default_child(),
            Role::Parent => Self::default_parent(),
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
    /// Parent-only plaintext. Empty on the child and on the wire.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub code: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub used_at: Option<String>,
    /// Parent: child telemetry `override_hash_prefix` matches this hash.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub acked: bool,
}

impl OverrideSpec {
    /// Hash/nonce/expiry/minutes/used only — never plaintext.
    pub fn for_child(&self) -> Self {
        Self {
            hash: self.hash.clone(),
            nonce: self.nonce.clone(),
            expires_at: self.expires_at.clone(),
            minutes: self.minutes,
            used: self.used,
            ..Default::default()
        }
    }

    pub fn hash_prefix(&self) -> Option<String> {
        let prefix: String = self.hash.chars().take(8).collect();
        if prefix.is_empty() {
            None
        } else {
            Some(prefix)
        }
    }
}

/// Child → parent: this hash was redeemed at `at` (RFC3339 UTC).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct OverrideUsed {
    #[serde(default)]
    pub at: String,
    #[serde(default)]
    pub hash: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Grant {
    #[serde(default)]
    pub ask_id: Option<String>,
    #[serde(default)]
    pub extra_minutes: u32,
    #[serde(default)]
    pub date_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Authority {
    #[serde(default)]
    pub revision: u64,
    #[serde(default)]
    pub schedule: Schedule,
    #[serde(default)]
    pub parent_lock: bool,
    #[serde(default)]
    pub extra_minutes: u32,
    #[serde(default)]
    pub date_key: String,
    #[serde(default)]
    pub r#override: Option<OverrideSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Telemetry {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub hostname: String,
    #[serde(default)]
    pub role: Role,
    #[serde(default)]
    pub tz: Option<String>,
    #[serde(default)]
    pub minutes_today: u32,
    #[serde(default)]
    pub extra_minutes: u32,
    #[serde(default)]
    pub app_class: Option<String>,
    #[serde(default)]
    pub app_title: Option<String>,
    #[serde(default)]
    pub update_available: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub lock_reason: Option<String>,
    #[serde(default)]
    pub override_until: Option<String>,
    #[serde(default)]
    pub override_hash_prefix: Option<String>,
    #[serde(default)]
    pub date_key: String,
    #[serde(default)]
    pub path: PathKind,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Outbox {
    #[serde(default)]
    pub authority: Option<Authority>,
    #[serde(default)]
    pub grants: Vec<Grant>,
    #[serde(default)]
    pub messages: Vec<ChatMessage>,
    #[serde(default)]
    pub asks: Vec<TimeAsk>,
    #[serde(default)]
    pub override_used: Option<OverrideUsed>,
    #[serde(default)]
    pub update_push: bool,
    #[serde(default)]
    pub denied_ask_id: Option<String>,
    #[serde(default)]
    pub closed_asks: Vec<String>,
}

impl Outbox {
    pub fn frames(&self) -> Vec<Wire> {
        let mut out = Vec::new();
        if let Some(auth) = &self.authority {
            out.push(auth.clone().into());
        }
        for g in &self.grants {
            out.push(Wire::Grant {
                ask_id: g.ask_id.clone(),
                extra_minutes: g.extra_minutes,
                date_key: g.date_key.clone(),
            });
        }
        if let Some(ask_id) = &self.denied_ask_id {
            out.push(Wire::Deny {
                ask_id: ask_id.clone(),
            });
        }
        for m in &self.messages {
            out.push(Wire::Message {
                id: m.id.clone(),
                body: m.body.clone(),
                ts: m.ts.clone(),
            });
        }
        for a in &self.asks {
            out.push(Wire::Ask {
                id: a.id.clone(),
                minutes: a.minutes,
                from_name: a.from_name.clone(),
                leave: a.leave,
            });
        }
        if let Some(used) = &self.override_used {
            out.push(Wire::OverrideUsed {
                at: used.at.clone(),
                hash: used.hash.clone(),
            });
        }
        if self.update_push {
            out.push(Wire::UpdatePush);
        }
        out
    }

    pub fn replace_authority(&mut self, auth: Authority) {
        self.authority = Some(auth);
    }

    pub fn replace_ask(&mut self, ask: TimeAsk) {
        self.asks = vec![ask];
    }

    pub fn on_grant_ack(&mut self, ask_id: &str) {
        self.grants.retain(|g| g.ask_id.as_deref() != Some(ask_id));
        self.close_ask(ask_id);
    }

    pub fn close_ask(&mut self, ask_id: &str) {
        if !self.closed_asks.iter().any(|id| id == ask_id) {
            self.closed_asks.push(ask_id.to_string());
        }
    }

    pub fn ask_is_closed(&self, ask_id: &str) -> bool {
        self.denied_ask_id.as_deref() == Some(ask_id)
            || self.closed_asks.iter().any(|id| id == ask_id)
            || self
                .grants
                .iter()
                .any(|g| g.ask_id.as_deref() == Some(ask_id))
    }

    pub fn on_message_ack(&mut self, id: &str) {
        self.messages.retain(|m| m.id != id);
    }

    pub fn on_update_result(&mut self) {
        self.update_push = false;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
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

pub const MAX_MESSAGE_CHARS: usize = 280;
pub const MAX_THREAD: usize = 50;
/// Ingested ids kept after drop-oldest so outbox replay is Duplicate, not New.
pub const MAX_SEEN_MESSAGE_IDS: usize = 256;

/// `msg-{unix_ms}-{rand}`.
pub fn new_msg_id() -> String {
    format!(
        "msg-{}-{:04x}",
        Utc::now().timestamp_millis(),
        rand::random::<u16>()
    )
}

pub fn utc_rfc3339() -> String {
    Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}

/// Strip control chars except `\n`.
pub fn sanitize_message_body(body: &str) -> String {
    body.chars()
        .filter(|c| *c == '\n' || !c.is_control())
        .collect()
}

pub fn validate_send_body(body: &str) -> anyhow::Result<String> {
    let cleaned = sanitize_message_body(body);
    if cleaned.chars().count() > MAX_MESSAGE_CHARS {
        anyhow::bail!("message longer than {MAX_MESSAGE_CHARS} characters");
    }
    Ok(cleaned)
}

pub fn truncate_inbound_body(body: &str) -> String {
    let cleaned = sanitize_message_body(body);
    if cleaned.chars().count() <= MAX_MESSAGE_CHARS {
        cleaned
    } else {
        cleaned.chars().take(MAX_MESSAGE_CHARS).collect()
    }
}

/// 1:1 parent ↔ that child. No child-to-child.
pub fn message_allowed(self_role: &Role, peer_role: &Role) -> bool {
    matches!(
        (self_role, peer_role),
        (Role::Parent, Role::Child) | (Role::Child, Role::Parent)
    )
}

pub fn push_thread(thread: &mut Vec<ChatMessage>, msg: ChatMessage) {
    if thread.iter().any(|m| m.id == msg.id) {
        return;
    }
    thread.push(msg);
    if thread.len() > MAX_THREAD {
        let extra = thread.len() - MAX_THREAD;
        thread.drain(..extra);
    }
}

pub fn message_id_seen(seen: &[String], id: &str) -> bool {
    seen.iter().any(|x| x == id)
}

pub fn remember_message_id(seen: &mut Vec<String>, id: &str) {
    if message_id_seen(seen, id) {
        return;
    }
    seen.push(id.to_string());
    if seen.len() > MAX_SEEN_MESSAGE_IDS {
        let extra = seen.len() - MAX_SEEN_MESSAGE_IDS;
        seen.drain(..extra);
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub update_error: Option<String>,
    /// Derived in `status()` from `Household.messages`. Never persist on Device.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<ChatMessage>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct TimeAsk {
    pub id: String,
    pub from: String,
    pub from_name: String,
    pub minutes: u32,
    #[serde(default)]
    pub granted_extra: Option<u32>,
    #[serde(default)]
    pub date_key: Option<String>,
    /// Parent must Allow before the child is released. Not a time grant.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub leave: bool,
}

impl TimeAsk {
    pub fn new(id: String, from: String, from_name: String, minutes: u32) -> Self {
        Self {
            id,
            from,
            from_name,
            minutes,
            granted_extra: None,
            date_key: None,
            leave: false,
        }
    }

    pub fn leave(id: String, from: String, from_name: String) -> Self {
        Self {
            leave: true,
            ..Self::new(id, from, from_name, 0)
        }
    }
}

/// `ask-{unix_ms}-{rand}` (also accepts `ask-{unix_secs}`).
pub fn new_ask_id() -> String {
    format!(
        "ask-{}-{:04x}",
        Utc::now().timestamp_millis(),
        rand::random::<u16>()
    )
}

pub fn parse_ask_id_time(id: &str) -> Option<DateTime<Utc>> {
    let rest = id.strip_prefix("ask-")?;
    let num = rest.split('-').next()?;
    let n: i64 = num.parse().ok()?;
    // Millis (~1e12) or unix seconds (~1e9). Tiny suffixes like "ask-1" are not times.
    let secs = if n.abs() > 1_000_000_000_000 {
        n / 1000
    } else if n.abs() >= 1_000_000_000 {
        n
    } else {
        return None;
    };
    Utc.timestamp_opt(secs, 0).single()
}

pub fn parse_ask_time(ask: &TimeAsk) -> Option<DateTime<Utc>> {
    parse_ask_id_time(&ask.id)
}

pub fn ask_id_expired(id: &str, now: DateTime<Utc>) -> bool {
    let Some(at) = parse_ask_id_time(id) else {
        return false;
    };
    now.signed_duration_since(at) >= chrono::Duration::minutes(ASK_TTL_MINUTES)
}

pub fn ask_expired(ask: &TimeAsk, now: DateTime<Utc>) -> bool {
    ask_id_expired(&ask.id, now)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Pairing {
    #[serde(default)]
    pub code: String,
    #[serde(default)]
    pub ticket: String,
    #[serde(default)]
    pub host_id: String,
    pub guest_id: Option<String>,
    pub guest_endpoint: Option<String>,
    #[serde(default)]
    pub guest_name: Option<String>,
    #[serde(default)]
    pub guest_hostname: Option<String>,
    #[serde(default)]
    pub expires_at: String,
    /// Computed in `status()`, never persisted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub qr: Vec<String>,
    /// BIP39 English 24-word encoding of `host_id`. Computed in `status()`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub words: Vec<String>,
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
    #[serde(default)]
    pub pending_leave: bool,
    #[serde(default)]
    pub mesh_ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    #[serde(default)]
    pub unread: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Wire {
    Hello {
        telem: Telemetry,
    },
    Heartbeat {
        telem: Telemetry,
    },
    Authority {
        revision: u64,
        schedule: Schedule,
        parent_lock: bool,
        extra_minutes: u32,
        date_key: String,
        #[serde(default)]
        r#override: Option<OverrideSpec>,
    },
    Policy {
        revision: u64,
        schedule: Schedule,
    },
    Grant {
        ask_id: Option<String>,
        extra_minutes: u32,
        date_key: String,
    },
    GrantAck {
        ask_id: String,
    },
    Deny {
        ask_id: String,
    },
    Lock {
        locked: bool,
        reason: Option<String>,
    },
    Ask {
        id: String,
        minutes: u32,
        from_name: String,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        leave: bool,
    },
    UpdatePush,
    UpdateResult {
        ok: bool,
        error: Option<String>,
    },
    PairOffer {
        code: String,
        ticket: String,
        endpoint_id: String,
        name: String,
    },
    PairAck {
        code: String,
        device: Device,
    },
    PairConfirm {
        device: Device,
    },
    Message {
        id: String,
        body: String,
        ts: String,
    },
    MessageAck {
        id: String,
    },
    Override {
        hash: String,
        nonce: String,
        expires_at: String,
        minutes: u32,
    },
    OverrideUsed {
        at: String,
        #[serde(default)]
        hash: String,
    },
    /// Either side: drop the household link. Identity is the mesh sender.
    Forget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "method", rename_all = "snake_case")]
#[allow(clippy::large_enum_variant)]
pub enum Rpc {
    Status,
    PairCreate,
    PairJoin {
        code: String,
        /// Optional 24-word encoding; when set, `code` is the session code.
        /// Kept off argv by `hearth rpc` stdin. CLI `--words` is still expanded
        /// before the socket call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        words: Option<String>,
    },
    PairConfirm {
        #[serde(default)]
        name: Option<String>,
    },
    PairCancel,
    Grant {
        id: String,
        minutes: u32,
        #[serde(default)]
        ask_id: Option<String>,
    },
    Deny {
        ask_id: String,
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
        #[serde(default)]
        wake: Option<String>,
        #[serde(default)]
        schedule: Option<Schedule>,
        #[serde(default)]
        windows: Option<Vec<TimeWindow>>,
        #[serde(default)]
        day: Option<String>,
    },
    OverrideGenerate {
        id: String,
        #[serde(default)]
        minutes: Option<u32>,
        #[serde(default)]
        ttl_secs: Option<u64>,
    },
    OverrideRedeem {
        code: String,
    },
    MessageSend {
        id: String,
        body: String,
    },
    MessageRead {
        id: String,
    },
    Leave,
    Forget {
        id: String,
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

impl From<Authority> for Wire {
    fn from(a: Authority) -> Self {
        Wire::Authority {
            revision: a.revision,
            schedule: a.schedule,
            parent_lock: a.parent_lock,
            extra_minutes: a.extra_minutes,
            date_key: a.date_key,
            r#override: a.r#override.map(|o| o.for_child()),
        }
    }
}

impl Authority {
    pub fn from_device(device: &Device) -> Self {
        Self {
            revision: device.schedule_revision,
            schedule: device.schedule.clone(),
            parent_lock: device.parent_lock,
            extra_minutes: device.extra_minutes,
            date_key: device.date_key.clone(),
            r#override: device.r#override.as_ref().map(|o| o.for_child()),
        }
    }
}

impl Device {
    pub fn telemetry(&self) -> Telemetry {
        Telemetry {
            id: self.id.clone(),
            name: self.name.clone(),
            hostname: self.hostname.clone(),
            role: self.role.clone(),
            tz: if self.tz.is_empty() {
                None
            } else {
                Some(self.tz.clone())
            },
            minutes_today: self.minutes_today,
            extra_minutes: self.extra_minutes,
            app_class: self.app_class.clone(),
            app_title: self.app_title.clone(),
            update_available: self.update_available,
            locked: self.locked,
            lock_reason: self.lock_reason.clone(),
            override_until: self.override_until.clone(),
            override_hash_prefix: self.r#override.as_ref().and_then(|o| o.hash_prefix()),
            date_key: self.date_key.clone(),
            path: self.path,
        }
    }

    pub fn set_path(&mut self, path: PathKind) {
        self.path = path;
        self.place = path.place().into();
    }

    pub fn for_peer(id: String, name: String, hostname: String, role: Role) -> Self {
        let schedule = Schedule::for_role(&role);
        let plan = schedule.weekdays.mon.clone();
        Self {
            id: id.clone(),
            name,
            hostname,
            role,
            paired: true,
            online: true,
            place: "home".into(),
            app_class: None,
            app_title: None,
            minutes_today: 0,
            limit_minutes: plan.cap_minutes,
            extra_minutes: 0,
            bedtime: plan.bedtime.clone(),
            wake: plan.wake.clone(),
            update_available: false,
            locked: false,
            endpoint_id: id,
            path: PathKind::Lan,
            schedule,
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
}

/// Calendar date from `"YYYY-MM-DD|HH:MM"` (wake suffix ignored).
pub fn date_key_date_part(raw: &str) -> &str {
    raw.split('|').next().unwrap_or(raw)
}

/// Extra/asks/grants key on the calendar date, not the wake suffix.
pub fn same_schedule_date(a: &str, b: &str) -> bool {
    let a = date_key_date_part(a);
    let b = date_key_date_part(b);
    !a.is_empty() && !b.is_empty() && a == b
}

/// Set extra only when the frame's date matches the local DateKey date part.
/// Do not `max`/`+=` with local — yesterday's extra must not become today's.
pub fn apply_extra_for_date(device: &mut Device, date_key: &str, extra_minutes: u32) -> bool {
    if same_schedule_date(date_key, &device.date_key) {
        device.extra_minutes = extra_minutes;
        true
    } else {
        false
    }
}

/// Child applies a coalesced parent snapshot.
pub fn apply_authority(device: &mut Device, auth: &Authority) {
    if auth.revision > device.schedule_revision {
        device.schedule_revision = auth.revision;
        device.schedule = auth.schedule.clone();
        denormalize_plan(device);
    }
    device.parent_lock = auth.parent_lock;
    if let Some(incoming) = &auth.r#override {
        let _ = apply_override(device, incoming.clone());
    }
    let _ = apply_extra_for_date(device, &auth.date_key, auth.extra_minutes);
}

/// Apply a parent override snapshot. Same hash keeps local `used` so a
/// resync Authority cannot un-spend a redeemed code.
/// Returns true when the stored hash changed (caller should drop a stale
/// `outbox.override_used`).
pub fn apply_override(device: &mut Device, incoming: OverrideSpec) -> bool {
    let hash_changed = device
        .r#override
        .as_ref()
        .is_none_or(|o| o.hash != incoming.hash);
    let keep_used = device
        .r#override
        .as_ref()
        .is_some_and(|o| o.used && o.hash == incoming.hash);
    let mut spec = incoming.for_child();
    if keep_used {
        spec.used = true;
    }
    device.r#override = Some(spec);
    hash_changed
}

/// Mark the current spec used only when `hash` matches. Empty/mismatched
/// hashes are ignored so a replacement code is not spent by a stale
/// `OverrideUsed`.
pub fn mark_override_used(spec: &mut OverrideSpec, hash: &str, at: String) -> bool {
    if hash.is_empty() || spec.hash != hash {
        return false;
    }
    spec.used = true;
    spec.used_at = Some(at);
    true
}

pub fn apply_inbound_policy(device: &mut Device, revision: u64, schedule: Schedule) {
    if revision > device.schedule_revision {
        device.schedule_revision = revision;
        device.schedule = schedule;
        denormalize_plan(device);
    }
}

fn denormalize_plan(device: &mut Device) {
    let plan = device
        .schedule
        .weekdays
        .for_date_key(&device.date_key)
        .clone();
    device.limit_minutes = plan.cap_minutes;
    device.bedtime = plan.bedtime;
    device.wake = plan.wake;
}

/// Parent copies child-owned telemetry. Does not adopt schedule/lock/override/stored extra.
/// `outbox` is always required so date-part rollover can `close_ask` even when
/// the peer had no Grant/Deny/Ack entry yet.
pub fn merge_child_telemetry(
    peer: &mut Device,
    asks: &mut Vec<TimeAsk>,
    outbox: &mut Outbox,
    telem: &Telemetry,
) {
    if peer.date_key.is_empty() {
        // First key after migrate / empty: adopt, do not zero extra.
        peer.date_key = telem.date_key.clone();
        if let Some(auth) = &mut outbox.authority {
            auth.date_key = telem.date_key.clone();
        }
    } else if !same_schedule_date(&peer.date_key, &telem.date_key) {
        peer.date_key = telem.date_key.clone();
        peer.extra_minutes = 0;
        let from = peer.id.clone();
        let dropped: Vec<String> = asks
            .iter()
            .filter(|a| a.from == from)
            .map(|a| a.id.clone())
            .collect();
        asks.retain(|a| a.from != from);
        for id in &dropped {
            outbox.close_ask(id);
        }
        outbox.grants.clear();
        if let Some(auth) = &mut outbox.authority {
            auth.extra_minutes = 0;
            auth.date_key = telem.date_key.clone();
        }
    } else if peer.date_key != telem.date_key {
        // Same calendar date, wake suffix changed — keep extra.
        peer.date_key = telem.date_key.clone();
        if let Some(auth) = &mut outbox.authority {
            auth.date_key = telem.date_key.clone();
        }
    }

    peer.minutes_today = telem.minutes_today;
    peer.app_class = telem.app_class.clone();
    peer.app_title = telem.app_title.clone();
    peer.update_available = telem.update_available;
    if let Some(tz) = &telem.tz {
        peer.tz = tz.clone();
    }
    peer.online = true;
    if peer.parent_lock {
        peer.locked = true;
        if peer.lock_reason.as_deref() != Some("Locked by parent") {
            peer.lock_reason = Some("Locked by parent".into());
        }
    } else {
        peer.locked = telem.locked;
        peer.lock_reason = telem.lock_reason.clone();
    }
    peer.override_until = telem.override_until.clone();
    if let Some(spec) = peer.r#override.as_mut() {
        if let Some(prefix) = telem.override_hash_prefix.as_deref() {
            spec.acked = spec.hash_prefix().as_deref() == Some(prefix);
        }
    }
    if !telem.hostname.is_empty() {
        peer.hostname = telem.hostname.clone();
    }
    if (peer.name.is_empty() || peer.name == peer.id) && !telem.name.is_empty() {
        peer.name = telem.name.clone();
    }

    let mut dismissed: Vec<String> = Vec::new();
    asks.retain(|a| {
        if a.from != peer.id {
            return true;
        }
        let Some(granted) = a.granted_extra else {
            return true;
        };
        let same_day = a
            .date_key
            .as_deref()
            .is_some_and(|k| same_schedule_date(k, &telem.date_key));
        let drop = same_day && telem.extra_minutes >= granted;
        if drop {
            dismissed.push(a.id.clone());
        }
        !drop
    });
    for id in &dismissed {
        outbox.close_ask(id);
    }
    outbox.grants.retain(|g| {
        if let Some(id) = &g.ask_id {
            !dismissed.iter().any(|d| d == id)
        } else {
            !(same_schedule_date(&g.date_key, &telem.date_key)
                && telem.extra_minutes >= g.extra_minutes)
        }
    });
}

pub fn encode_frame(msg: &Wire) -> anyhow::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(msg)?;
    if bytes.len() > MAX_FRAME {
        anyhow::bail!("frame too large");
    }
    bytes.push(b'\n');
    Ok(bytes)
}

/// `Ok(None)` is an unknown serde tag — log and ignore.
pub fn decode_frame(line: &[u8]) -> anyhow::Result<Option<Wire>> {
    if line.len() > MAX_FRAME {
        anyhow::bail!("frame too large");
    }
    let value: serde_json::Value = serde_json::from_slice(line)?;
    let kind = value.get("kind").and_then(|k| k.as_str()).unwrap_or("");
    if !known_wire_kind(kind) {
        return Ok(None);
    }
    Ok(Some(serde_json::from_value(value)?))
}

fn known_wire_kind(kind: &str) -> bool {
    matches!(
        kind,
        "hello"
            | "heartbeat"
            | "authority"
            | "policy"
            | "grant"
            | "grant_ack"
            | "deny"
            | "lock"
            | "ask"
            | "update_push"
            | "update_result"
            | "pair_offer"
            | "pair_ack"
            | "pair_confirm"
            | "message"
            | "message_ack"
            | "override"
            | "override_used"
            | "forget"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn child_device() -> Device {
        Device {
            id: "child".into(),
            name: "child-a".into(),
            hostname: "child-a".into(),
            role: Role::Child,
            paired: true,
            online: true,
            place: "home".into(),
            app_class: None,
            app_title: None,
            minutes_today: 10,
            limit_minutes: 120,
            extra_minutes: 30,
            bedtime: "20:30".into(),
            wake: "07:00".into(),
            update_available: false,
            locked: false,
            endpoint_id: "child".into(),
            path: PathKind::Lan,
            schedule: Schedule::from_v1(120, "20:30", "07:00"),
            schedule_revision: 1,
            parent_lock: true,
            r#override: Some(OverrideSpec {
                hash: "abcd".into(),
                ..Default::default()
            }),
            override_until: None,
            date_key: "2026-08-24|07:00".into(),
            tz: "America/Chicago".into(),
            lock_reason: None,
            update_error: None,
            messages: Vec::new(),
        }
    }

    #[test]
    fn extra_sets_only_on_matching_date_key() {
        let mut d = child_device();
        assert!(!apply_extra_for_date(&mut d, "2026-08-23|07:00", 99));
        assert_eq!(d.extra_minutes, 30);
        assert!(apply_extra_for_date(&mut d, "2026-08-24|07:00", 45));
        assert_eq!(d.extra_minutes, 45);
    }

    #[test]
    fn extra_is_set_not_added() {
        let mut d = child_device();
        d.extra_minutes = 30;
        let key = d.date_key.clone();
        assert!(apply_extra_for_date(&mut d, &key, 30));
        assert_eq!(d.extra_minutes, 30);
    }

    #[test]
    fn extra_applies_when_wake_suffix_differs() {
        let mut d = child_device();
        d.date_key = "2026-08-24|08:00".into();
        d.extra_minutes = 15;
        assert!(apply_extra_for_date(&mut d, "2026-08-24|07:00", 45));
        assert_eq!(d.extra_minutes, 45);
    }

    #[test]
    fn parent_ignores_child_authority_fields_on_telemetry() {
        let mut peer = child_device();
        peer.schedule_revision = 5;
        peer.parent_lock = true;
        peer.extra_minutes = 15;
        peer.set_path(PathKind::Direct);
        let mut telem = peer.telemetry();
        telem.extra_minutes = 99;
        telem.minutes_today = 40;
        telem.app_title = Some("Firefox".into());
        telem.path = PathKind::Lan;
        let mut asks = Vec::new();
        let mut outbox = Outbox::default();
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert_eq!(peer.schedule_revision, 5);
        assert!(peer.parent_lock);
        assert_eq!(peer.extra_minutes, 15);
        assert_eq!(peer.minutes_today, 40);
        assert_eq!(peer.app_title.as_deref(), Some("Firefox"));
        assert_eq!(peer.r#override.as_ref().unwrap().hash, "abcd");
        assert_eq!(peer.path, PathKind::Direct);
        assert_eq!(peer.place, "school");
    }

    #[test]
    fn parent_date_key_change_zeros_extra_and_asks() {
        let mut peer = child_device();
        peer.extra_minutes = 30;
        let mut asks = vec![TimeAsk {
            id: "a1".into(),
            from: peer.id.clone(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: Some(30),
            date_key: Some(peer.date_key.clone()),
            leave: false,
        }];
        let mut outbox = Outbox {
            authority: Some(Authority {
                extra_minutes: 30,
                date_key: peer.date_key.clone(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut telem = peer.telemetry();
        telem.date_key = "2026-08-25|07:00".into();
        telem.extra_minutes = 0;
        outbox.grants.push(Grant {
            ask_id: Some("a1".into()),
            extra_minutes: 30,
            date_key: peer.date_key.clone(),
        });
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert_eq!(peer.date_key, "2026-08-25|07:00");
        assert_eq!(peer.extra_minutes, 0);
        assert!(asks.is_empty());
        assert_eq!(outbox.authority.as_ref().unwrap().extra_minutes, 0);
        assert!(outbox.grants.is_empty());
        assert!(outbox.ask_is_closed("a1"));
    }

    #[test]
    fn date_part_rollover_closes_ungranted_ask_without_prior_outbox() {
        let mut peer = child_device();
        let mut asks = vec![TimeAsk {
            id: "a1".into(),
            from: peer.id.clone(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: None,
            date_key: None,
            leave: false,
        }];
        let mut outbox = Outbox::default();
        let mut telem = peer.telemetry();
        telem.date_key = "2026-08-25|07:00".into();
        telem.extra_minutes = 0;
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert!(asks.is_empty());
        assert!(outbox.ask_is_closed("a1"));
        assert_eq!(peer.extra_minutes, 0);
    }

    #[test]
    fn parent_wake_suffix_change_keeps_extra() {
        let mut peer = child_device();
        peer.extra_minutes = 30;
        let mut asks = vec![TimeAsk {
            id: "a1".into(),
            from: peer.id.clone(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: Some(30),
            date_key: Some("2026-08-24|07:00".into()),
            leave: false,
        }];
        let mut outbox = Outbox {
            authority: Some(Authority {
                extra_minutes: 30,
                date_key: peer.date_key.clone(),
                ..Default::default()
            }),
            grants: vec![Grant {
                ask_id: Some("a1".into()),
                extra_minutes: 30,
                date_key: peer.date_key.clone(),
            }],
            ..Default::default()
        };
        let mut telem = peer.telemetry();
        telem.date_key = "2026-08-24|08:00".into();
        telem.extra_minutes = 0;
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert_eq!(peer.date_key, "2026-08-24|08:00");
        assert_eq!(peer.extra_minutes, 30);
        assert_eq!(asks.len(), 1);
        assert_eq!(outbox.authority.as_ref().unwrap().extra_minutes, 30);
        assert_eq!(outbox.authority.unwrap().date_key, "2026-08-24|08:00");
        assert_eq!(outbox.grants.len(), 1);
    }

    #[test]
    fn parent_empty_date_key_adopts_without_zeroing_extra() {
        let mut peer = child_device();
        peer.date_key.clear();
        peer.extra_minutes = 30;
        let mut asks = vec![TimeAsk {
            id: "a1".into(),
            from: peer.id.clone(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: Some(30),
            date_key: Some("2026-08-24|07:00".into()),
            leave: false,
        }];
        let mut outbox = Outbox {
            authority: Some(Authority {
                extra_minutes: 30,
                date_key: String::new(),
                ..Default::default()
            }),
            ..Default::default()
        };
        let mut telem = peer.telemetry();
        telem.date_key = "2026-08-24|07:00".into();
        telem.extra_minutes = 30;
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert_eq!(peer.date_key, "2026-08-24|07:00");
        assert_eq!(peer.extra_minutes, 30);
        assert!(asks.is_empty());
        assert_eq!(outbox.authority.as_ref().unwrap().extra_minutes, 30);
        assert_eq!(outbox.authority.unwrap().date_key, "2026-08-24|07:00");
    }

    #[test]
    fn ask_dismisses_on_extra_echo_without_grant_ack() {
        let mut peer = child_device();
        peer.extra_minutes = 30;
        let mut asks = vec![TimeAsk {
            id: "a1".into(),
            from: peer.id.clone(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: Some(30),
            date_key: Some(peer.date_key.clone()),
            leave: false,
        }];
        let mut telem = peer.telemetry();
        telem.extra_minutes = 30;
        let mut outbox = Outbox {
            grants: vec![
                Grant {
                    ask_id: Some("a1".into()),
                    extra_minutes: 30,
                    date_key: peer.date_key.clone(),
                },
                Grant {
                    ask_id: None,
                    extra_minutes: 30,
                    date_key: peer.date_key.clone(),
                },
            ],
            ..Default::default()
        };
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert!(asks.is_empty());
        assert_eq!(peer.extra_minutes, 30);
        assert!(outbox.grants.is_empty());
    }

    #[test]
    fn apply_authority_ignores_mismatched_extra() {
        let mut d = child_device();
        d.extra_minutes = 0;
        let auth = Authority {
            revision: 2,
            extra_minutes: 60,
            date_key: "yesterday".into(),
            parent_lock: false,
            ..Default::default()
        };
        apply_authority(&mut d, &auth);
        assert_eq!(d.extra_minutes, 0);
        assert!(!d.parent_lock);
        assert!(!d.locked);
        assert_eq!(d.schedule_revision, 2);
    }

    #[test]
    fn parent_lock_not_cleared_by_unlocked_telemetry() {
        let mut peer = child_device();
        peer.parent_lock = true;
        peer.locked = true;
        peer.lock_reason = Some("Locked by parent".into());
        let mut telem = peer.telemetry();
        telem.locked = false;
        telem.lock_reason = None;
        let mut asks = Vec::new();
        let mut outbox = Outbox::default();
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert!(peer.parent_lock);
        assert!(peer.locked);
        assert_eq!(peer.lock_reason.as_deref(), Some("Locked by parent"));
    }

    #[test]
    fn outbox_frames_include_update_push() {
        let mut ob = Outbox {
            update_push: true,
            ..Default::default()
        };
        assert!(ob.frames().iter().any(|w| matches!(w, Wire::UpdatePush)));
        ob.on_update_result();
        assert!(!ob.update_push);
        assert!(ob.frames().is_empty());
    }

    #[test]
    fn ask_expired_after_30_minutes() {
        let old = Utc::now() - chrono::Duration::minutes(31);
        let ask = TimeAsk::new(
            format!("ask-{}-abcd", old.timestamp_millis()),
            "child".into(),
            "child-a".into(),
            30,
        );
        assert!(ask_expired(&ask, Utc::now()));
        let fresh = TimeAsk::new(new_ask_id(), "child".into(), "child-a".into(), 30);
        assert!(!ask_expired(&fresh, Utc::now()));
        let unknown = TimeAsk::new("not-an-ask".into(), "child".into(), "child-a".into(), 30);
        assert!(!ask_expired(&unknown, Utc::now()));
    }

    #[test]
    fn forget_wire_roundtrip() {
        let frame = encode_frame(&Wire::Forget).unwrap();
        let line = &frame[..frame.len() - 1];
        match decode_frame(line).unwrap() {
            Some(Wire::Forget) => {}
            other => panic!("expected Forget, got {other:?}"),
        }
        let status: Rpc = serde_json::from_str(r#"{"method":"leave"}"#).unwrap();
        assert!(matches!(status, Rpc::Leave));
        let forget: Rpc = serde_json::from_str(r#"{"method":"forget","id":"child"}"#).unwrap();
        match forget {
            Rpc::Forget { id } => assert_eq!(id, "child"),
            other => panic!("expected Forget, got {other:?}"),
        }
    }

    #[test]
    fn decode_unknown_tag_is_not_error() {
        let frame = br#"{"kind":"future_thing","x":1}"#;
        assert!(decode_frame(frame).unwrap().is_none());
        let hello = encode_frame(&Wire::Heartbeat {
            telem: Telemetry::default(),
        })
        .unwrap();
        let line = &hello[..hello.len() - 1];
        assert!(matches!(
            decode_frame(line).unwrap(),
            Some(Wire::Heartbeat { .. })
        ));
    }

    #[test]
    fn from_device_strips_override_plaintext() {
        let mut d = child_device();
        d.r#override = Some(OverrideSpec {
            hash: "abcd1234ffff".into(),
            nonce: "00".into(),
            expires_at: "soon".into(),
            minutes: 30,
            used: false,
            code: "R4K2-9NMP".into(),
            used_at: None,
            acked: false,
        });
        let auth = Authority::from_device(&d);
        let spec = auth.r#override.unwrap();
        assert!(spec.code.is_empty());
        assert_eq!(spec.hash, "abcd1234ffff");
        let wire: Wire = Authority::from_device(&d).into();
        match wire {
            Wire::Authority {
                r#override: Some(o),
                ..
            } => assert!(o.code.is_empty()),
            other => panic!("expected Authority, got {other:?}"),
        }
    }

    #[test]
    fn apply_override_keeps_used_on_same_hash() {
        let mut d = child_device();
        d.r#override = Some(OverrideSpec {
            hash: "abcd1234".into(),
            used: true,
            code: "SECRET".into(),
            ..Default::default()
        });
        apply_override(
            &mut d,
            OverrideSpec {
                hash: "abcd1234".into(),
                used: false,
                code: "SECRET".into(),
                minutes: 30,
                ..Default::default()
            },
        );
        let spec = d.r#override.unwrap();
        assert!(spec.used);
        assert!(spec.code.is_empty());
        assert_eq!(spec.minutes, 30);
    }

    #[test]
    fn telemetry_prefix_acks_override() {
        let mut peer = child_device();
        peer.r#override = Some(OverrideSpec {
            hash: "abcd1234ffff".into(),
            acked: false,
            ..Default::default()
        });
        let mut telem = peer.telemetry();
        telem.override_hash_prefix = Some("abcd1234".into());
        let mut asks = Vec::new();
        let mut outbox = Outbox::default();
        merge_child_telemetry(&mut peer, &mut asks, &mut outbox, &telem);
        assert!(peer.r#override.unwrap().acked);
    }

    #[test]
    fn mark_override_used_requires_matching_hash() {
        let mut spec = OverrideSpec {
            hash: "aaaabbbb".into(),
            used: false,
            ..Default::default()
        };
        assert!(!mark_override_used(&mut spec, "", "t".into()));
        assert!(!spec.used);
        assert!(!mark_override_used(&mut spec, "ccccdddd", "t".into()));
        assert!(!spec.used);
        assert!(mark_override_used(&mut spec, "aaaabbbb", "t".into()));
        assert!(spec.used);
        assert_eq!(spec.used_at.as_deref(), Some("t"));
    }

    #[test]
    fn apply_override_reports_hash_change() {
        let mut d = child_device();
        d.r#override = Some(OverrideSpec {
            hash: "aaa".into(),
            ..Default::default()
        });
        assert!(!apply_override(
            &mut d,
            OverrideSpec {
                hash: "aaa".into(),
                minutes: 30,
                ..Default::default()
            },
        ));
        assert!(apply_override(
            &mut d,
            OverrideSpec {
                hash: "bbb".into(),
                minutes: 30,
                ..Default::default()
            },
        ));
        assert_eq!(d.r#override.unwrap().hash, "bbb");
    }

    #[test]
    fn sanitize_strips_control_keeps_newline() {
        assert_eq!(sanitize_message_body("hi\x00\nthere\t"), "hi\nthere");
        let s = "é".repeat(MAX_MESSAGE_CHARS);
        assert!(validate_send_body(&s).is_ok());
        assert!(validate_send_body(&(s.clone() + "x")).is_err());
        assert_eq!(
            truncate_inbound_body(&("a".repeat(MAX_MESSAGE_CHARS + 5))).len(),
            MAX_MESSAGE_CHARS
        );
    }

    #[test]
    fn message_allowed_is_parent_child_only() {
        assert!(message_allowed(&Role::Parent, &Role::Child));
        assert!(message_allowed(&Role::Child, &Role::Parent));
        assert!(!message_allowed(&Role::Child, &Role::Child));
        assert!(!message_allowed(&Role::Parent, &Role::Parent));
    }

    #[test]
    fn push_thread_drops_oldest_and_dedups() {
        let mut thread = Vec::new();
        for i in 0..MAX_THREAD {
            push_thread(
                &mut thread,
                ChatMessage {
                    id: format!("m{i}"),
                    body: format!("{i}"),
                    ..Default::default()
                },
            );
        }
        push_thread(
            &mut thread,
            ChatMessage {
                id: "m0".into(),
                body: "dup".into(),
                ..Default::default()
            },
        );
        assert_eq!(thread.len(), MAX_THREAD);
        assert_eq!(thread[0].id, "m0");
        push_thread(
            &mut thread,
            ChatMessage {
                id: "m-new".into(),
                body: "new".into(),
                ..Default::default()
            },
        );
        assert_eq!(thread.len(), MAX_THREAD);
        assert_eq!(thread[0].id, "m1");
        assert_eq!(thread.last().unwrap().id, "m-new");
    }

    #[test]
    fn remember_message_id_is_bounded_fifo() {
        let mut seen = Vec::new();
        remember_message_id(&mut seen, "m0");
        remember_message_id(&mut seen, "m0");
        assert_eq!(seen, vec!["m0".to_string()]);
        for i in 1..=MAX_SEEN_MESSAGE_IDS {
            remember_message_id(&mut seen, &format!("m{i}"));
        }
        assert_eq!(seen.len(), MAX_SEEN_MESSAGE_IDS);
        assert!(!message_id_seen(&seen, "m0"));
        assert!(message_id_seen(&seen, "m1"));
        assert!(message_id_seen(&seen, &format!("m{MAX_SEEN_MESSAGE_IDS}")));
    }

    #[test]
    fn wire_message_ts_is_rfc3339() {
        let ts = utc_rfc3339();
        assert!(chrono::DateTime::parse_from_rfc3339(&ts).is_ok());
        assert!(ts.ends_with('Z'));
        let frame = encode_frame(&Wire::Message {
            id: "msg-1".into(),
            body: "hi".into(),
            ts: ts.clone(),
        })
        .unwrap();
        let line = &frame[..frame.len() - 1];
        match decode_frame(line).unwrap() {
            Some(Wire::Message {
                id,
                body,
                ts: got_ts,
            }) => {
                assert_eq!(id, "msg-1");
                assert_eq!(body, "hi");
                assert_eq!(got_ts, ts);
            }
            other => panic!("expected Message, got {other:?}"),
        }
    }

    #[test]
    fn panel_rpc_json_matches_stdin_shapes() {
        let status: Rpc = serde_json::from_str(r#"{"method":"status"}"#).unwrap();
        assert!(matches!(status, Rpc::Status));

        let join: Rpc = serde_json::from_str(
            r#"{"method":"pair_join","code":"K7M-P2Q","words":"abandon ability able about above absent absorb abstract absurd abuse access accident"}"#,
        )
        .unwrap();
        match join {
            Rpc::PairJoin { code, words } => {
                assert_eq!(code, "K7M-P2Q");
                assert!(words.as_ref().is_some_and(|w| w.contains("abandon")));
            }
            other => panic!("expected PairJoin, got {other:?}"),
        }

        let ticket: Rpc = serde_json::from_str(
            r#"{"method":"pair_join","code":"hearth1:abcdeff012:k7mp2q"}"#,
        )
        .unwrap();
        match ticket {
            Rpc::PairJoin { code, words } => {
                assert!(code.starts_with("hearth1:"));
                assert!(words.is_none());
            }
            other => panic!("expected PairJoin, got {other:?}"),
        }

        let leave: Rpc = serde_json::from_str(r#"{"method":"leave"}"#).unwrap();
        assert!(matches!(leave, Rpc::Leave));

        let msg: Rpc = serde_json::from_str(
            r#"{"method":"message_send","id":"child","body":"dinner in 10"}"#,
        )
        .unwrap();
        match msg {
            Rpc::MessageSend { id, body } => {
                assert_eq!(id, "child");
                assert_eq!(body, "dinner in 10");
            }
            other => panic!("expected MessageSend, got {other:?}"),
        }

        let redeem: Rpc = serde_json::from_str(
            r#"{"method":"override_redeem","code":"SECRET"}"#,
        )
        .unwrap();
        match redeem {
            Rpc::OverrideRedeem { code } => assert_eq!(code, "SECRET"),
            other => panic!("expected OverrideRedeem, got {other:?}"),
        }

        let schedule: Result<Rpc, _> = serde_json::from_str(
            r#"{"method":"policy_set","id":"child","schedule":{"weekdays":{}}}"#,
        );
        assert!(schedule.is_ok(), "{schedule:?}");
    }
}
