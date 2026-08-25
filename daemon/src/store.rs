use crate::proto::{
    apply_authority, apply_extra_for_date, apply_override, ask_expired, ask_id_expired,
    mark_override_used, merge_child_telemetry, new_ask_id, Authority, ChatMessage, Device, Grant,
    Outbox, OverrideSpec, OverrideUsed, Pairing, PathKind, Role, Schedule, Status, TimeAsk, Wire,
    SCHEMA_V2,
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
    /// Per-peer ingested ids (incl. drop-oldest'd). Replay after the 50-window is Duplicate.
    #[serde(default)]
    pub seen_message_ids: BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub outbox: BTreeMap<String, Outbox>,
    #[serde(default)]
    pub pairing: Option<Pairing>,
}

impl Household {
    pub fn new(role: Role, name: String) -> Self {
        let hostname = hostname();
        let schedule = Schedule::for_role(&role);
        let plan = schedule.weekdays.mon.clone();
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
            limit_minutes: plan.cap_minutes,
            extra_minutes: 0,
            bedtime: plan.bedtime.clone(),
            wake: plan.wake.clone(),
            update_available: false,
            locked: false,
            endpoint_id: String::new(),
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
        };
        Self {
            schema: SCHEMA_V2,
            role,
            self_device,
            peers: BTreeMap::new(),
            asks: Vec::new(),
            messages: BTreeMap::new(),
            seen_message_ids: BTreeMap::new(),
            outbox: BTreeMap::new(),
            pairing: None,
        }
    }

    pub fn status(&self, mesh_ready: bool) -> Status {
        let mut self_device = self.self_device.clone();
        crate::policy::denormalize_today(&mut self_device);
        let mut devices: Vec<Device> = self.peers.values().cloned().collect();
        for d in &mut devices {
            crate::policy::denormalize_today(d);
            d.messages = self.messages.get(&d.id).cloned().unwrap_or_default();
        }
        devices.insert(0, self_device.clone());
        let pairing = self.pairing.clone().and_then(|p| {
            if crate::pairing::is_expired(&p) {
                None
            } else {
                Some(crate::pairing::with_qr(p))
            }
        });
        Status {
            ok: true,
            role: self.role.clone(),
            self_device,
            devices,
            pairing,
            asks: self.asks.clone(),
            pending_leave: self.pending_leave(),
            mesh_ready,
            error: self.last_update_error(),
            unread: self.unread_count(),
        }
    }

    fn last_update_error(&self) -> Option<String> {
        self.peers
            .values()
            .find_map(|d| d.update_error.clone())
            .or_else(|| self.self_device.update_error.clone())
    }

    pub fn expire_pairing(&mut self) -> bool {
        if self
            .pairing
            .as_ref()
            .is_some_and(crate::pairing::is_expired)
        {
            self.pairing = None;
            true
        } else {
            false
        }
    }

    pub fn adopt_join(&mut self, join: &crate::pairing::JoinResult) {
        self.pairing = Some(Pairing {
            code: crate::pairing::display_code(&join.code),
            ticket: join.ticket.clone(),
            host_id: join.parent_id.clone(),
            guest_id: Some(join.parent_id.clone()),
            guest_endpoint: Some(join.parent_id.clone()),
            guest_name: join.parent_name.clone(),
            guest_hostname: None,
            expires_at: crate::pairing::expires_at_rfc3339(),
            qr: Vec::new(),
            words: Vec::new(),
        });
    }

    pub fn trust_pairing(&mut self, name: Option<String>) -> anyhow::Result<Device> {
        let pending = self
            .pairing
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("nothing to confirm"))?;
        if crate::pairing::is_expired(pending) {
            self.pairing = None;
            anyhow::bail!("pairing expired");
        }
        if pending.guest_id.is_none() && pending.guest_endpoint.is_none() {
            anyhow::bail!("no system to trust yet");
        }
        let p = self.pairing.take().expect("pairing");
        let id = p
            .guest_id
            .clone()
            .or(p.guest_endpoint.clone())
            .expect("guest");
        let endpoint = p.guest_endpoint.clone().unwrap_or_else(|| id.clone());
        let hostname = p
            .guest_hostname
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("")
            .to_string();
        let label = name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .or_else(|| {
                p.guest_name
                    .clone()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            })
            .unwrap_or_else(|| crate::pairing::short_id(&id));
        let role = match self.role {
            Role::Parent => Role::Child,
            Role::Child => Role::Parent,
        };
        let mut device = Device::for_peer(id.clone(), label, hostname, role);
        device.endpoint_id = endpoint;
        device.paired = true;
        device.online = true;
        if matches!(self.role, Role::Child) {
            self.self_device.paired = true;
        }
        self.peers.insert(id, device.clone());
        Ok(device)
    }

    /// Drop a peer and every thread/outbox/ask tied to them.
    pub fn forget_peer(&mut self, id: &str) -> anyhow::Result<Device> {
        if id == self.self_device.id || id == self.self_device.endpoint_id {
            anyhow::bail!("cannot remove this system");
        }
        let peer = self
            .peers
            .remove(id)
            .ok_or_else(|| anyhow::anyhow!("unknown system"))?;
        self.messages.remove(id);
        self.seen_message_ids.remove(id);
        self.outbox.remove(id);
        self.asks.retain(|a| a.from != id);
        Ok(peer)
    }

    pub fn parent_peer_ids(&self) -> Vec<String> {
        self.peers
            .values()
            .filter(|d| matches!(d.role, Role::Parent))
            .map(|d| {
                if !d.endpoint_id.is_empty() {
                    d.endpoint_id.clone()
                } else {
                    d.id.clone()
                }
            })
            .filter(|s| !s.is_empty())
            .collect()
    }

    /// Child leaves the household: no peers, no parent lock, no leftover
    /// bedtime/cap. Parent identity (`endpoint.key`) is unchanged.
    pub fn leave_household(&mut self) {
        self.peers.clear();
        self.asks.clear();
        self.messages.clear();
        self.seen_message_ids.clear();
        self.outbox.clear();
        self.pairing = None;
        if matches!(self.role, Role::Child) {
            self.self_device.paired = false;
            self.self_device.schedule = Schedule::default_parent();
            self.self_device.schedule_revision = 0;
            self.self_device.r#override = None;
            self.self_device.override_until = None;
            self.self_device.extra_minutes = 0;
            crate::lock::apply_parent_lock(&mut self.self_device, false);
            crate::policy::denormalize_today(&mut self.self_device);
        }
    }

    pub fn peer_mut(&mut self, id: &str) -> Option<&mut Device> {
        if self.self_device.id == id {
            Some(&mut self.self_device)
        } else {
            self.peers.get_mut(id)
        }
    }

    /// Parent Grant: add extra on the peer's current telemetry date_key.
    /// Does not clear `parent_lock`. Ask stays until Ack / echo / Deny / 30m / day change.
    pub fn grant_to_peer(
        &mut self,
        id: &str,
        minutes: u32,
        ask_id: Option<String>,
    ) -> anyhow::Result<Wire> {
        let ask_id = ask_id.or_else(|| {
            self.asks
                .iter()
                .rev()
                .find(|a| a.from == id)
                .map(|a| a.id.clone())
        });
        let (date_key, extra, auth) = {
            let d = self
                .peer_mut(id)
                .ok_or_else(|| anyhow::anyhow!("unknown device"))?;
            if d.date_key.trim().is_empty() {
                anyhow::bail!("child has not reported a day");
            }
            d.extra_minutes = d.extra_minutes.saturating_add(minutes);
            (
                d.date_key.clone(),
                d.extra_minutes,
                Authority::from_device(d),
            )
        };
        if let Some(ref aid) = ask_id {
            if let Some(ask) = self.asks.iter_mut().find(|a| a.id == *aid) {
                ask.granted_extra = Some(extra);
                ask.date_key = Some(date_key.clone());
            }
        }
        let ob = self.outbox.entry(id.to_string()).or_default();
        ob.grants.push(Grant {
            ask_id: ask_id.clone(),
            extra_minutes: extra,
            date_key: date_key.clone(),
        });
        ob.replace_authority(auth);
        Ok(Wire::Grant {
            ask_id,
            extra_minutes: extra,
            date_key,
        })
    }

    fn pending_leave(&self) -> bool {
        matches!(self.role, Role::Child)
            && self
                .outbox
                .values()
                .any(|ob| ob.asks.iter().any(|a| a.leave))
    }

    fn parent_id(&self) -> anyhow::Result<String> {
        self.peers
            .values()
            .find(|d| matches!(d.role, Role::Parent))
            .map(|d| d.id.clone())
            .ok_or_else(|| anyhow::anyhow!("not paired with a parent"))
    }

    /// Child: one pending ask in outbox.asks (latest only). Second Ask replaces the first.
    pub fn queue_child_ask(&mut self, minutes: u32) -> anyhow::Result<(String, TimeAsk)> {
        if !matches!(self.role, Role::Child) {
            anyhow::bail!("only a child can ask for more time");
        }
        let parent_id = self.parent_id()?;
        let mut ask = TimeAsk::new(
            new_ask_id(),
            self.self_device.id.clone(),
            self.self_device.name.clone(),
            minutes,
        );
        if !self.self_device.date_key.is_empty() {
            ask.date_key = Some(self.self_device.date_key.clone());
        }
        self.outbox
            .entry(parent_id.clone())
            .or_default()
            .replace_ask(ask.clone());
        Ok((parent_id, ask))
    }

    /// Child: request to leave. Parent must Allow. Does not drop pairing.
    pub fn queue_leave_ask(&mut self) -> anyhow::Result<(String, TimeAsk)> {
        if !matches!(self.role, Role::Child) {
            anyhow::bail!("only a child can ask to leave");
        }
        if !self.self_device.paired {
            anyhow::bail!("not in a household");
        }
        let parent_id = self.parent_id()?;
        let ask = TimeAsk::leave(
            new_ask_id(),
            self.self_device.id.clone(),
            self.self_device.name.clone(),
        );
        self.outbox
            .entry(parent_id.clone())
            .or_default()
            .replace_ask(ask.clone());
        Ok((parent_id, ask))
    }

    /// Parent inbound Ask: one pending per child. Returns true when `ask_id` is new (notify).
    /// Same id already pending is a no-op (keeps `granted_extra`). Ack'd/Denied ids stay
    /// closed until the 30m TTL so a flushed Ask cannot resurrect the card.
    pub fn ingest_ask(
        &mut self,
        from: &str,
        ask_id: String,
        minutes: u32,
        from_name: String,
        leave: bool,
    ) -> bool {
        if ask_id_expired(&ask_id, chrono::Utc::now()) {
            return false;
        }
        if self
            .outbox
            .get(from)
            .is_some_and(|ob| ob.ask_is_closed(&ask_id))
        {
            return false;
        }
        if self.asks.iter().any(|a| a.id == ask_id) {
            return false;
        }
        self.asks.retain(|a| a.from != from);
        if let Some(ob) = self.outbox.get_mut(from) {
            ob.denied_ask_id = None;
        }
        let mut ask = if leave {
            TimeAsk::leave(ask_id, from.to_string(), from_name)
        } else {
            TimeAsk::new(ask_id, from.to_string(), from_name, minutes)
        };
        if let Some(peer) = self.peers.get(from) {
            if !peer.date_key.is_empty() {
                ask.date_key = Some(peer.date_key.clone());
            }
        }
        self.asks.push(ask);
        true
    }

    /// Parent inbound child telemetry. Always `or_default`s that peer's outbox so
    /// date-part rollover can close dropped ask ids with no Grant/Deny/Ack yet.
    pub fn apply_child_telemetry(&mut self, from: &str, telem: &crate::proto::Telemetry) {
        let Some(peer) = self.peers.get_mut(from) else {
            return;
        };
        let ob = self.outbox.entry(from.to_string()).or_default();
        merge_child_telemetry(peer, &mut self.asks, ob, telem);
    }

    pub fn apply_grant_ack(&mut self, from: &str, ask_id: &str) {
        self.asks.retain(|a| a.id != ask_id);
        let ob = self.outbox.entry(from.to_string()).or_default();
        ob.on_grant_ack(ask_id);
    }

    pub fn deny_ask(&mut self, ask_id: &str) -> anyhow::Result<(String, Wire)> {
        let from = self
            .asks
            .iter()
            .find(|a| a.id == ask_id)
            .map(|a| a.from.clone())
            .ok_or_else(|| anyhow::anyhow!("unknown ask"))?;
        self.asks.retain(|a| a.id != ask_id);
        let ob = self.outbox.entry(from.clone()).or_default();
        ob.grants.retain(|g| g.ask_id.as_deref() != Some(ask_id));
        ob.denied_ask_id = Some(ask_id.to_string());
        ob.close_ask(ask_id);
        Ok((
            from,
            Wire::Deny {
                ask_id: ask_id.to_string(),
            },
        ))
    }

    /// Child inbound Grant. SET extra iff frame date matches local DateKey.
    /// Always Ack when `ask_id` is present (including date mismatch).
    /// Does not clear `parent_lock`.
    pub fn apply_inbound_grant(
        &mut self,
        from: &str,
        ask_id: Option<String>,
        extra_minutes: u32,
        date_key: &str,
    ) -> (Option<String>, bool) {
        let applied = apply_extra_for_date(&mut self.self_device, date_key, extra_minutes);
        if let Some(ob) = self.outbox.get_mut(from) {
            if let Some(ref aid) = ask_id {
                ob.asks.retain(|a| a.id != *aid);
            } else if applied {
                ob.asks.clear();
            }
        }
        (ask_id, applied)
    }

    pub fn apply_inbound_deny(&mut self, from: &str, ask_id: &str) -> bool {
        let mut dropped = false;
        self.asks.retain(|a| {
            let keep = a.id != ask_id;
            if !keep {
                dropped = true;
            }
            keep
        });
        if let Some(ob) = self.outbox.get_mut(from) {
            let n = ob.asks.len();
            ob.asks.retain(|a| a.id != ask_id);
            dropped |= ob.asks.len() != n;
        }
        dropped
    }

    pub fn expire_asks(&mut self, now: chrono::DateTime<chrono::Utc>) -> bool {
        let before = self.asks.len();
        self.asks.retain(|a| !ask_expired(a, now));
        let mut changed = self.asks.len() != before;
        for ob in self.outbox.values_mut() {
            let n = ob.asks.len();
            ob.asks.retain(|a| !ask_expired(a, now));
            changed |= ob.asks.len() != n;
            let n = ob.closed_asks.len();
            ob.closed_asks.retain(|id| !ask_id_expired(id, now));
            changed |= ob.closed_asks.len() != n;
            if ob
                .denied_ask_id
                .as_ref()
                .is_some_and(|id| ask_id_expired(id, now))
            {
                ob.denied_ask_id = None;
                changed = true;
            }
        }
        changed
    }

    pub fn apply_inbound_lock(&mut self, locked: bool) {
        crate::lock::apply_parent_lock(&mut self.self_device, locked);
    }

    /// Parent lock/unlock of a peer (or child-local `hearth lock <self-id>`).
    /// Remote peers get `Wire::Lock` + coalesced `outbox.authority`. Self never
    /// enqueues Authority (parent → child only).
    pub fn set_parent_lock(&mut self, id: &str, locked: bool) -> Option<Wire> {
        let is_self = self.self_device.id == id;
        let d = self.peer_mut(id)?;
        if is_self {
            crate::lock::apply_parent_lock(d, locked);
            return None;
        }
        d.parent_lock = locked;
        d.locked = locked;
        d.lock_reason = if locked {
            Some(crate::lock::REASON_PARENT.to_string())
        } else {
            None
        };
        let auth = Authority::from_device(d);
        self.outbox
            .entry(id.to_string())
            .or_default()
            .replace_authority(auth);
        Some(Wire::Lock {
            locked,
            reason: if locked { Some("parent".into()) } else { None },
        })
    }

    /// Queue `Wire::UpdatePush` for a peer, or apply on this system when `id` is self.
    /// Targeting a child never implies local `omarchy-update -y`.
    pub fn push_update(&mut self, id: &str) -> anyhow::Result<UpdatePushPlan> {
        if self.self_device.id == id || self.self_device.endpoint_id == id {
            return Ok(UpdatePushPlan::ApplyLocal);
        }
        if let Some(d) = self.peers.get_mut(id) {
            d.update_error = None;
            self.outbox.entry(id.to_string()).or_default().update_push = true;
            return Ok(UpdatePushPlan::Send(id.to_string()));
        }
        anyhow::bail!("unknown system")
    }

    pub fn apply_update_result(&mut self, from: &str, ok: bool, error: Option<&str>) {
        if let Some(ob) = self.outbox.get_mut(from) {
            ob.on_update_result();
        }
        let Some(peer) = self.peers.get_mut(from) else {
            return;
        };
        if ok {
            peer.update_available = false;
            peer.update_error = None;
        } else {
            let msg = error
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or("update failed");
            peer.update_error = Some(msg.to_string());
        }
    }

    /// Parent: mint a one-time code for a child. Replaces the previous code.
    /// Persists hash on the child via `Wire::Override` + `outbox.authority`.
    pub fn generate_override(
        &mut self,
        id: &str,
        minutes: u32,
        ttl_secs: u64,
    ) -> anyhow::Result<Wire> {
        if !matches!(self.role, Role::Parent) {
            anyhow::bail!("only the parent can generate override codes");
        }
        let child_eid = {
            let d = self
                .peer_mut(id)
                .ok_or_else(|| anyhow::anyhow!("unknown device"))?;
            if !matches!(d.role, Role::Child) {
                anyhow::bail!("override codes are for a child system");
            }
            if d.endpoint_id.is_empty() {
                d.id.clone()
            } else {
                d.endpoint_id.clone()
            }
        };
        let minted = crate::overrides::generate(&child_eid, minutes, ttl_secs, chrono::Utc::now());
        let wire = Wire::Override {
            hash: minted.spec.hash.clone(),
            nonce: minted.spec.nonce.clone(),
            expires_at: minted.spec.expires_at.clone(),
            minutes: minted.spec.minutes,
        };
        let d = self
            .peer_mut(id)
            .ok_or_else(|| anyhow::anyhow!("unknown device"))?;
        d.r#override = Some(minted.spec);
        let auth = Authority::from_device(d);
        self.outbox
            .entry(id.to_string())
            .or_default()
            .replace_authority(auth);
        Ok(wire)
    }

    /// Child: redeem locally. Queues `OverrideUsed { hash }` for the parent. Offline-ok.
    pub fn redeem_override(&mut self, code: &str) -> anyhow::Result<Option<(String, Wire)>> {
        crate::overrides::redeem(&mut self.self_device, code, chrono::Utc::now())?;
        let at = chrono::Utc::now().to_rfc3339();
        let hash = self
            .self_device
            .r#override
            .as_ref()
            .map(|o| o.hash.clone())
            .unwrap_or_default();
        let parent_id = self
            .peers
            .values()
            .find(|d| matches!(d.role, Role::Parent))
            .map(|d| d.id.clone());
        let Some(parent_id) = parent_id else {
            return Ok(None);
        };
        self.outbox
            .entry(parent_id.clone())
            .or_default()
            .override_used = Some(OverrideUsed {
            at: at.clone(),
            hash: hash.clone(),
        });
        Ok(Some((parent_id, Wire::OverrideUsed { at, hash })))
    }

    /// Child inbound `Wire::Override` / Authority override. Drops a queued
    /// `OverrideUsed` when the hash is a replacement code.
    pub fn apply_inbound_override(&mut self, from: &str, spec: OverrideSpec) {
        if apply_override(&mut self.self_device, spec) {
            if let Some(ob) = self.outbox.get_mut(from) {
                ob.override_used = None;
            }
        }
    }

    /// Child inbound Authority. Drop pending asks when extra increased.
    /// Drop queued `OverrideUsed` on hash change or when the parent already
    /// reflects `used`.
    pub fn apply_inbound_authority(&mut self, from: &str, auth: Authority) -> bool {
        let used = auth.r#override.as_ref().is_some_and(|o| o.used);
        let prev = self.self_device.r#override.as_ref().map(|o| o.hash.clone());
        let before = self.self_device.extra_minutes;
        apply_authority(&mut self.self_device, &auth);
        let now = self.self_device.r#override.as_ref().map(|o| o.hash.clone());
        if prev != now || used {
            if let Some(ob) = self.outbox.get_mut(from) {
                ob.override_used = None;
            }
        }
        let increased = self.self_device.extra_minutes > before;
        if increased {
            for ob in self.outbox.values_mut() {
                ob.asks.clear();
            }
        }
        increased
    }

    /// Parent inbound `OverrideUsed`. Ignores empty or mismatched hashes.
    pub fn apply_inbound_override_used(&mut self, from: &str, hash: &str, at: String) -> bool {
        let Some(peer) = self.peers.get_mut(from) else {
            return false;
        };
        let Some(spec) = peer.r#override.as_mut() else {
            return false;
        };
        mark_override_used(spec, hash, at)
    }

    pub fn unread_count(&self) -> u32 {
        self.messages.values().flatten().filter(|m| !m.read).count() as u32
    }

    pub fn send_message(&mut self, to: &str, body: String) -> anyhow::Result<Wire> {
        let body = crate::proto::validate_send_body(&body)?;
        {
            let peer = self
                .peers
                .get(to)
                .ok_or_else(|| anyhow::anyhow!("unknown device"))?;
            if !crate::proto::message_allowed(&self.role, &peer.role) {
                anyhow::bail!("messages are parent and child only");
            }
        }
        let id = crate::proto::new_msg_id();
        let ts = crate::proto::utc_rfc3339();
        let msg = ChatMessage {
            id: id.clone(),
            from: self.self_device.id.clone(),
            to: to.to_string(),
            body: body.clone(),
            ts: ts.clone(),
            read: true,
        };
        let thread = self.messages.entry(to.to_string()).or_default();
        crate::proto::push_thread(thread, msg.clone());
        self.outbox
            .entry(to.to_string())
            .or_default()
            .messages
            .push(msg);
        Ok(Wire::Message { id, body, ts })
    }

    /// New unread body to notify; duplicate still acks; rejected is drop.
    pub fn ingest_message(
        &mut self,
        from: &str,
        id: String,
        body: String,
        ts: String,
    ) -> IngestMessage {
        let peer_role = match self.peers.get(from) {
            Some(p) => p.role.clone(),
            None => return IngestMessage::Rejected,
        };
        if !crate::proto::message_allowed(&self.role, &peer_role) {
            return IngestMessage::Rejected;
        }
        let already = self
            .seen_message_ids
            .get(from)
            .is_some_and(|s| crate::proto::message_id_seen(s, &id))
            || self
                .messages
                .get(from)
                .is_some_and(|t| t.iter().any(|m| m.id == id));
        if already {
            return IngestMessage::Duplicate;
        }
        crate::proto::remember_message_id(
            self.seen_message_ids.entry(from.to_string()).or_default(),
            &id,
        );
        let thread = self.messages.entry(from.to_string()).or_default();
        let body = crate::proto::truncate_inbound_body(&body);
        let ts = if ts.is_empty() {
            crate::proto::utc_rfc3339()
        } else {
            ts
        };
        let notify_body = body.clone();
        crate::proto::push_thread(
            thread,
            ChatMessage {
                id,
                from: from.to_string(),
                to: self.self_device.id.clone(),
                body,
                ts,
                read: false,
            },
        );
        IngestMessage::New { body: notify_body }
    }

    /// Mark the peer thread read. Returns inbound ids that were unread (for MessageAck).
    pub fn mark_thread_read(&mut self, peer: &str) -> Vec<String> {
        let self_id = self.self_device.id.clone();
        let Some(thread) = self.messages.get_mut(peer) else {
            return Vec::new();
        };
        let mut ids = Vec::new();
        for m in thread.iter_mut() {
            if !m.read {
                if m.from != self_id {
                    ids.push(m.id.clone());
                }
                m.read = true;
            }
        }
        ids
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdatePushPlan {
    ApplyLocal,
    Send(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngestMessage {
    New { body: String },
    Duplicate,
    Rejected,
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
    let bytes = if household
        .pairing
        .as_ref()
        .is_some_and(|p| !p.qr.is_empty() || !p.words.is_empty())
    {
        let mut household = household.clone();
        if let Some(p) = household.pairing.as_mut() {
            p.qr.clear();
            p.words.clear();
        }
        serde_json::to_vec_pretty(&household)?
    } else {
        serde_json::to_vec_pretty(household)?
    };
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

    #[test]
    fn grant_to_peer_puts_ask_id_on_wire_and_outbox() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        let mut kid = h.self_device.clone();
        kid.id = "child".into();
        kid.role = Role::Child;
        kid.date_key = "2026-08-24|07:00".into();
        kid.extra_minutes = 0;
        h.peers.insert("child".into(), kid);
        h.asks.push(TimeAsk {
            id: "ask-1".into(),
            from: "child".into(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        let wire = h.grant_to_peer("child", 30, None).unwrap();
        match wire {
            Wire::Grant {
                ask_id,
                extra_minutes,
                date_key,
            } => {
                assert_eq!(ask_id.as_deref(), Some("ask-1"));
                assert_eq!(extra_minutes, 30);
                assert_eq!(date_key, "2026-08-24|07:00");
            }
            other => panic!("expected Grant, got {other:?}"),
        }
        assert_eq!(h.asks[0].granted_extra, Some(30));
        let ob = h.outbox.get("child").unwrap();
        assert_eq!(ob.grants[0].ask_id.as_deref(), Some("ask-1"));
        assert_eq!(h.peers.get("child").unwrap().extra_minutes, 30);
    }

    #[test]
    fn inbound_grant_drops_outbox_asks_without_ask_id() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.date_key = "2026-08-24|07:00".into();
        h.outbox
            .entry("parent".into())
            .or_default()
            .asks
            .push(TimeAsk {
                id: "ask-1".into(),
                from: h.self_device.id.clone(),
                from_name: "c".into(),
                minutes: 30,
                granted_extra: None,
                date_key: None,
            leave: false,
        });
        let (ack, applied) = h.apply_inbound_grant("parent", None, 30, "2026-08-24|07:00");
        assert!(ack.is_none());
        assert!(applied);
        assert!(h.outbox.get("parent").unwrap().asks.is_empty());
        assert_eq!(h.self_device.extra_minutes, 30);
    }

    #[test]
    fn grant_matching_date_key_sets_extra() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.date_key = "2026-08-24|07:00".into();
        h.self_device.extra_minutes = 0;
        h.self_device.parent_lock = true;
        let (ack, applied) =
            h.apply_inbound_grant("parent", Some("ask-1".into()), 30, "2026-08-24|07:00");
        assert_eq!(ack.as_deref(), Some("ask-1"));
        assert!(applied);
        assert_eq!(h.self_device.extra_minutes, 30);
        assert!(h.self_device.parent_lock);
    }

    #[test]
    fn grant_yesterday_date_key_ignored() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.date_key = "2026-08-24|07:00".into();
        h.self_device.extra_minutes = 0;
        h.outbox
            .entry("parent".into())
            .or_default()
            .asks
            .push(TimeAsk {
                id: "ask-today".into(),
                from: h.self_device.id.clone(),
                from_name: "c".into(),
                minutes: 30,
                granted_extra: None,
                date_key: None,
            leave: false,
        });
        let (ack, applied) =
            h.apply_inbound_grant("parent", Some("ask-old".into()), 30, "2026-08-23|07:00");
        assert_eq!(ack.as_deref(), Some("ask-old"));
        assert!(!applied);
        assert_eq!(h.self_device.extra_minutes, 0);
        assert_eq!(h.outbox.get("parent").unwrap().asks.len(), 1);
        assert_eq!(h.outbox.get("parent").unwrap().asks[0].id, "ask-today");
    }

    #[test]
    fn grant_does_not_clear_parent_lock() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        let mut kid = h.self_device.clone();
        kid.id = "child".into();
        kid.role = Role::Child;
        kid.date_key = "2026-08-24|07:00".into();
        kid.parent_lock = true;
        kid.locked = true;
        h.peers.insert("child".into(), kid);
        h.grant_to_peer("child", 30, None).unwrap();
        let peer = h.peers.get("child").unwrap();
        assert_eq!(peer.extra_minutes, 30);
        assert!(peer.parent_lock);
        assert!(peer.locked);
    }

    #[test]
    fn grant_refuses_empty_date_key() {
        let mut h = Household::new(Role::Parent, "p".into());
        let mut kid = h.self_device.clone();
        kid.id = "child".into();
        kid.role = Role::Child;
        kid.date_key.clear();
        h.peers.insert("child".into(), kid);
        let err = h.grant_to_peer("child", 30, None).unwrap_err();
        assert!(err.to_string().contains("has not reported a day"));
    }

    #[test]
    fn second_ask_replaces_first() {
        let mut h = Household::new(Role::Child, "child-a".into());
        h.self_device.id = "child".into();
        h.self_device.date_key = "2026-08-24|07:00".into();
        let mut parent = h.self_device.clone();
        parent.id = "parent".into();
        parent.role = Role::Parent;
        h.peers.insert("parent".into(), parent);
        h.queue_child_ask(30).unwrap();
        h.queue_child_ask(15).unwrap();
        let asks = &h.outbox.get("parent").unwrap().asks;
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].minutes, 15);
        assert!(h.asks.is_empty());
    }

    #[test]
    fn expire_asks_after_30_minutes() {
        let mut h = Household::new(Role::Parent, "p".into());
        let old = chrono::Utc::now() - chrono::Duration::minutes(31);
        h.asks.push(TimeAsk {
            id: format!("ask-{}-0001", old.timestamp_millis()),
            from: "child".into(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        h.asks.push(TimeAsk {
            id: format!("ask-{}-0002", chrono::Utc::now().timestamp_millis()),
            from: "child".into(),
            from_name: "child-a".into(),
            minutes: 15,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        assert!(h.expire_asks(chrono::Utc::now()));
        assert_eq!(h.asks.len(), 1);
        assert!(h.asks[0].id.ends_with("0002"));
    }

    #[test]
    fn deny_ask_sends_wire_and_drops() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.asks.push(TimeAsk {
            id: "ask-1".into(),
            from: "child".into(),
            from_name: "child-a".into(),
            minutes: 30,
            granted_extra: None,
            date_key: None,
            leave: false,
        });
        let (peer, wire) = h.deny_ask("ask-1").unwrap();
        assert_eq!(peer, "child");
        assert!(matches!(wire, Wire::Deny { ask_id } if ask_id == "ask-1"));
        assert!(h.asks.is_empty());
        let ob = h.outbox.get("child").unwrap();
        assert_eq!(ob.denied_ask_id.as_deref(), Some("ask-1"));
        assert!(ob.ask_is_closed("ask-1"));
        assert!(ob
            .frames()
            .iter()
            .any(|w| matches!(w, Wire::Deny { ask_id } if ask_id == "ask-1")));
    }

    fn parent_with_child() -> Household {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        let mut kid = h.self_device.clone();
        kid.id = "child".into();
        kid.role = Role::Child;
        kid.name = "child-a".into();
        kid.date_key = "2026-08-24|07:00".into();
        kid.extra_minutes = 0;
        h.peers.insert("child".into(), kid);
        h
    }

    fn fresh_ask_id(tag: &str) -> String {
        format!("ask-{}-{tag}", chrono::Utc::now().timestamp_millis())
    }

    #[test]
    fn ingest_same_ask_id_keeps_granted_extra_and_echo_still_dismisses() {
        let mut h = parent_with_child();
        let id = fresh_ask_id("0001");
        assert!(h.ingest_ask("child", id.clone(), 30, "child-a".into(), false));
        h.grant_to_peer("child", 30, Some(id.clone())).unwrap();
        assert_eq!(h.asks[0].granted_extra, Some(30));
        assert!(!h.ingest_ask("child", id.clone(), 30, "child-a".into(), false));
        assert_eq!(h.asks.len(), 1);
        assert_eq!(h.asks[0].granted_extra, Some(30));
        assert_eq!(h.asks[0].date_key.as_deref(), Some("2026-08-24|07:00"));

        let mut telem = h.peers.get("child").unwrap().telemetry();
        telem.extra_minutes = 30;
        telem.date_key = "2026-08-24|07:00".into();
        let mut peer = h.peers.get("child").unwrap().clone();
        let mut asks = std::mem::take(&mut h.asks);
        let mut ob = h.outbox.remove("child").unwrap_or_default();
        crate::proto::merge_child_telemetry(&mut peer, &mut asks, &mut ob, &telem);
        h.peers.insert("child".into(), peer);
        h.asks = asks;
        h.outbox.insert("child".into(), ob);
        assert!(h.asks.is_empty(), "echo must still dismiss after replay");
        assert!(h.outbox.get("child").unwrap().ask_is_closed(&id));
        assert!(!h.ingest_ask("child", id, 30, "child-a".into(), false));
        assert!(h.asks.is_empty());
    }

    #[test]
    fn date_rollover_without_outbox_does_not_resurrect_ask() {
        let mut h = parent_with_child();
        let id = fresh_ask_id("0001");
        assert!(h.ingest_ask("child", id.clone(), 30, "child-a".into(), false));
        assert!(
            !h.outbox.contains_key("child"),
            "ingest_ask must not create an outbox"
        );
        let mut telem = h.peers.get("child").unwrap().telemetry();
        telem.date_key = "2026-08-25|07:00".into();
        telem.extra_minutes = 0;
        h.apply_child_telemetry("child", &telem);
        assert!(h.asks.is_empty());
        assert!(h.outbox.get("child").unwrap().ask_is_closed(&id));
        assert!(!h.ingest_ask("child", id, 30, "child-a".into(), false));
        assert!(h.asks.is_empty());
    }

    #[test]
    fn ingest_after_grant_ack_does_not_resurrect() {
        let mut h = parent_with_child();
        let id = fresh_ask_id("0001");
        assert!(h.ingest_ask("child", id.clone(), 30, "child-a".into(), false));
        h.grant_to_peer("child", 30, Some(id.clone())).unwrap();
        h.apply_grant_ack("child", &id);
        assert!(h.asks.is_empty());
        assert!(!h.ingest_ask("child", id, 30, "child-a".into(), false));
        assert!(h.asks.is_empty());
    }

    #[test]
    fn ingest_after_deny_does_not_resurrect() {
        let mut h = parent_with_child();
        let id = fresh_ask_id("0001");
        let id2 = fresh_ask_id("0002");
        assert!(h.ingest_ask("child", id.clone(), 30, "child-a".into(), false));
        h.deny_ask(&id).unwrap();
        assert!(h.asks.is_empty());
        assert!(!h.ingest_ask("child", id.clone(), 30, "child-a".into(), false));
        assert!(h.asks.is_empty());
        assert_eq!(
            h.outbox.get("child").unwrap().denied_ask_id.as_deref(),
            Some(id.as_str())
        );
        assert!(h.ingest_ask("child", id2.clone(), 15, "child-a".into(), false));
        assert_eq!(h.asks[0].id, id2);
        assert!(h.outbox.get("child").unwrap().denied_ask_id.is_none());
    }

    #[test]
    fn deny_outbox_survives_reconnect_and_child_still_applies() {
        let mut parent = parent_with_child();
        let id = fresh_ask_id("0001");
        parent.ingest_ask("child", id.clone(), 30, "child-a".into(), false);
        parent.deny_ask(&id).unwrap();
        let frames = parent.outbox.get("child").unwrap().frames();
        assert!(frames
            .iter()
            .any(|w| matches!(w, Wire::Deny { ask_id } if *ask_id == id)));
        assert!(
            !parent.ingest_ask("child", id.clone(), 30, "child-a".into(), false),
            "flushed Ask after Deny must not recreate the card"
        );
        assert!(parent.asks.is_empty());

        let mut child = Household::new(Role::Child, "c".into());
        child
            .outbox
            .entry("parent".into())
            .or_default()
            .asks
            .push(TimeAsk {
                id: id.clone(),
                from: child.self_device.id.clone(),
                from_name: "c".into(),
                minutes: 30,
                granted_extra: None,
                date_key: None,
            leave: false,
        });
        assert!(child.apply_inbound_deny("parent", &id));
        assert!(child.outbox.get("parent").unwrap().asks.is_empty());
    }

    #[test]
    fn inbound_deny_drops_outbox_asks() {
        let mut h = Household::new(Role::Child, "c".into());
        h.outbox
            .entry("parent".into())
            .or_default()
            .asks
            .push(TimeAsk {
                id: "ask-1".into(),
                from: h.self_device.id.clone(),
                from_name: "c".into(),
                minutes: 30,
                granted_extra: None,
                date_key: None,
            leave: false,
        });
        assert!(h.apply_inbound_deny("parent", "ask-1"));
        assert!(h.outbox.get("parent").unwrap().asks.is_empty());
        assert!(!h.apply_inbound_deny("parent", "ask-1"));
    }

    #[test]
    fn inbound_unlock_clears_locked() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.parent_lock = true;
        h.self_device.locked = true;
        h.apply_inbound_lock(false);
        assert!(!h.self_device.parent_lock);
        assert!(!h.self_device.locked);
        assert!(h.self_device.lock_reason.is_none());
        assert!(h.outbox.is_empty());
    }

    #[test]
    fn lock_self_sets_parent_lock_without_outbox() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.id = "selfid".into();
        h.self_device.endpoint_id = "selfid".into();
        let wire = h.set_parent_lock("selfid", true);
        assert!(wire.is_none());
        assert!(h.self_device.parent_lock);
        assert!(h.self_device.locked);
        assert_eq!(
            h.self_device.lock_reason.as_deref(),
            Some(crate::lock::REASON_PARENT)
        );
        assert!(h.outbox.is_empty());
        assert!(h.set_parent_lock("selfid", false).is_none());
        assert!(!h.self_device.parent_lock);
        assert!(!h.self_device.locked);
        assert!(h.outbox.is_empty());
    }

    #[test]
    fn lock_peer_writes_authority_and_wire() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        let mut kid = h.self_device.clone();
        kid.id = "child".into();
        kid.role = Role::Child;
        h.peers.insert("child".into(), kid);
        let wire = h.set_parent_lock("child", true).unwrap();
        match wire {
            Wire::Lock { locked, reason } => {
                assert!(locked);
                assert_eq!(reason.as_deref(), Some("parent"));
            }
            other => panic!("expected Lock, got {other:?}"),
        }
        let peer = h.peers.get("child").unwrap();
        assert!(peer.parent_lock);
        assert!(peer.locked);
        let auth = h.outbox.get("child").unwrap().authority.as_ref().unwrap();
        assert!(auth.parent_lock);
        let unlock = h.set_parent_lock("child", false).unwrap();
        assert!(matches!(unlock, Wire::Lock { locked: false, .. }));
        assert!(!h.peers.get("child").unwrap().parent_lock);
        assert!(
            !h.outbox
                .get("child")
                .unwrap()
                .authority
                .as_ref()
                .unwrap()
                .parent_lock
        );
    }

    #[test]
    fn push_update_to_child_queues_outbox_not_local_apply() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        h.self_device.endpoint_id = "parent".into();
        let mut kid = h.self_device.clone();
        kid.id = "child".into();
        kid.endpoint_id = "child".into();
        kid.role = Role::Child;
        kid.update_available = true;
        h.peers.insert("child".into(), kid);
        match h.push_update("child").unwrap() {
            UpdatePushPlan::Send(id) => assert_eq!(id, "child"),
            other => panic!("expected Send, got {other:?}"),
        }
        let ob = h.outbox.get("child").unwrap();
        assert!(ob.update_push);
        assert!(ob.frames().iter().any(|w| matches!(w, Wire::UpdatePush)));
        assert!(matches!(
            h.push_update("parent").unwrap(),
            UpdatePushPlan::ApplyLocal
        ));
        assert!(h.push_update("nobody").is_err());
        h.apply_update_result("child", false, Some("polkit"));
        assert!(!h.outbox.get("child").unwrap().update_push);
        assert!(h.peers.get("child").unwrap().update_available);
        assert_eq!(
            h.peers.get("child").unwrap().update_error.as_deref(),
            Some("polkit")
        );
        assert_eq!(h.status(true).error.as_deref(), Some("polkit"));
        h.apply_update_result("child", true, None);
        assert!(!h.peers.get("child").unwrap().update_available);
        assert!(h.peers.get("child").unwrap().update_error.is_none());
        assert!(h.status(true).error.is_none());
    }

    #[test]
    fn trust_without_guest_leaves_pairing() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.pairing = Some(crate::pairing::mint("parentid"));
        let err = h.trust_pairing(None).unwrap_err();
        assert!(err.to_string().contains("no system to trust yet"));
        assert!(
            h.pairing.is_some(),
            "confirm before PairAck must not clear pairing"
        );
    }

    #[test]
    fn expire_pairing_clears_only_when_due() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.pairing = Some(crate::pairing::mint("parentid"));
        assert!(!h.expire_pairing());
        assert!(h.pairing.is_some());
        if let Some(p) = h.pairing.as_mut() {
            p.expires_at = (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339();
        }
        assert!(h.expire_pairing());
        assert!(h.pairing.is_none());
    }

    #[test]
    fn generate_override_writes_authority_without_plaintext() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        h.self_device.role = Role::Parent;
        let mut kid = h.self_device.clone();
        kid.id = "aabbccddeeff0011".into();
        kid.endpoint_id = "aabbccddeeff0011".into();
        kid.role = Role::Child;
        kid.r#override = None;
        h.peers.insert(kid.id.clone(), kid);
        let wire = h.generate_override("aabbccddeeff0011", 30, 86400).unwrap();
        match wire {
            Wire::Override {
                hash,
                nonce,
                minutes,
                ..
            } => {
                assert_eq!(hash.len(), 64);
                assert_eq!(nonce.len(), 32);
                assert_eq!(minutes, 30);
            }
            other => panic!("expected Override, got {other:?}"),
        }
        let peer = h.peers.get("aabbccddeeff0011").unwrap();
        let spec = peer.r#override.as_ref().unwrap();
        assert!(!spec.code.is_empty());
        assert!(!spec.acked);
        let auth = h
            .outbox
            .get("aabbccddeeff0011")
            .unwrap()
            .authority
            .as_ref()
            .unwrap();
        let wire_spec = auth.r#override.as_ref().unwrap();
        assert!(wire_spec.code.is_empty(), "plaintext must not leave parent");
        assert_eq!(wire_spec.hash, spec.hash);
    }

    #[test]
    fn redeem_override_does_not_clear_parent_lock() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.id = "aabbccddeeff0011".into();
        h.self_device.endpoint_id = "aabbccddeeff0011".into();
        h.self_device.role = Role::Child;
        h.self_device.parent_lock = true;
        h.self_device.locked = true;
        let minted =
            crate::overrides::generate(&h.self_device.endpoint_id, 30, 86400, chrono::Utc::now());
        h.self_device.r#override = Some(minted.spec.for_child());
        let mut parent = h.self_device.clone();
        parent.id = "parent".into();
        parent.role = Role::Parent;
        h.peers.insert("parent".into(), parent);
        let wire = h.redeem_override(&minted.code).unwrap();
        assert!(h.self_device.parent_lock);
        assert!(h.self_device.r#override.as_ref().unwrap().used);
        assert!(h.self_device.override_until.is_some());
        match wire {
            Some((id, Wire::OverrideUsed { hash, .. })) => {
                assert_eq!(id, "parent");
                assert_eq!(hash, minted.spec.hash);
            }
            other => panic!("expected OverrideUsed, got {other:?}"),
        }
        let queued = h
            .outbox
            .get("parent")
            .unwrap()
            .override_used
            .as_ref()
            .unwrap();
        assert_eq!(queued.hash, minted.spec.hash);
    }

    #[test]
    fn override_used_wrong_hash_does_not_spend_new_code() {
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.id = "parent".into();
        h.self_device.role = Role::Parent;
        let mut kid = h.self_device.clone();
        kid.id = "aabbccddeeff0011".into();
        kid.endpoint_id = kid.id.clone();
        kid.role = Role::Child;
        h.peers.insert(kid.id.clone(), kid);
        h.generate_override("aabbccddeeff0011", 30, 86400).unwrap();
        let hash_a = h
            .peers
            .get("aabbccddeeff0011")
            .unwrap()
            .r#override
            .as_ref()
            .unwrap()
            .hash
            .clone();
        h.generate_override("aabbccddeeff0011", 30, 86400).unwrap();
        let hash_b = h
            .peers
            .get("aabbccddeeff0011")
            .unwrap()
            .r#override
            .as_ref()
            .unwrap()
            .hash
            .clone();
        assert_ne!(hash_a, hash_b);
        assert!(!h.apply_inbound_override_used("aabbccddeeff0011", &hash_a, "t".into()));
        let spec = h
            .peers
            .get("aabbccddeeff0011")
            .unwrap()
            .r#override
            .as_ref()
            .unwrap();
        assert!(!spec.used, "stale OverrideUsed must not spend the new code");
        assert!(h.apply_inbound_override_used("aabbccddeeff0011", &hash_b, "t".into()));
        assert!(
            h.peers
                .get("aabbccddeeff0011")
                .unwrap()
                .r#override
                .as_ref()
                .unwrap()
                .used
        );
    }

    #[test]
    fn inbound_override_new_hash_clears_stale_override_used() {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.id = "aabbccddeeff0011".into();
        h.self_device.endpoint_id = h.self_device.id.clone();
        h.self_device.r#override = Some(crate::proto::OverrideSpec {
            hash: "aaa".into(),
            used: true,
            ..Default::default()
        });
        h.outbox.entry("parent".into()).or_default().override_used =
            Some(crate::proto::OverrideUsed {
                at: "t".into(),
                hash: "aaa".into(),
            });
        h.apply_inbound_override(
            "parent",
            crate::proto::OverrideSpec {
                hash: "bbb".into(),
                minutes: 30,
                ..Default::default()
            },
        );
        assert_eq!(h.self_device.r#override.as_ref().unwrap().hash, "bbb");
        assert!(h.outbox.get("parent").unwrap().override_used.is_none());
    }

    fn child_with_parent() -> Household {
        let mut h = Household::new(Role::Child, "c".into());
        h.self_device.id = "child".into();
        h.self_device.role = Role::Child;
        let mut parent = h.self_device.clone();
        parent.id = "parent".into();
        parent.role = Role::Parent;
        parent.name = "parent-a".into();
        h.peers.insert("parent".into(), parent);
        h
    }

    #[test]
    fn send_rejects_over_280() {
        let mut h = parent_with_child();
        let err = h.send_message("child", "a".repeat(281)).unwrap_err();
        assert!(err.to_string().contains("280"));
        assert!(h.messages.get("child").is_none());
    }

    #[test]
    fn send_rejects_child_to_child() {
        let mut h = Household::new(Role::Child, "a".into());
        h.self_device.id = "a".into();
        h.self_device.role = Role::Child;
        let mut sib = h.self_device.clone();
        sib.id = "b".into();
        sib.role = Role::Child;
        h.peers.insert("b".into(), sib);
        let err = h.send_message("b", "nope".into()).unwrap_err();
        assert!(err.to_string().contains("parent and child"));
        assert_eq!(
            h.ingest_message("b", "m1".into(), "x".into(), String::new()),
            IngestMessage::Rejected
        );
        assert!(h.messages.is_empty());
    }

    #[test]
    fn send_writes_local_read_and_outbox() {
        let mut h = parent_with_child();
        let wire = h.send_message("child", "dinner in 10".into()).unwrap();
        let id = match wire {
            Wire::Message { id, body, ts } => {
                assert_eq!(body, "dinner in 10");
                assert!(chrono::DateTime::parse_from_rfc3339(&ts).is_ok());
                id
            }
            other => panic!("expected Message, got {other:?}"),
        };
        let thread = h.messages.get("child").unwrap();
        assert_eq!(thread.len(), 1);
        assert!(thread[0].read);
        assert_eq!(thread[0].from, "parent");
        assert_eq!(thread[0].to, "child");
        let ob = h.outbox.get("child").unwrap();
        assert_eq!(ob.messages.len(), 1);
        assert!(ob.frames().iter().any(|w| matches!(
            w,
            Wire::Message { id: mid, .. } if *mid == id
        )));
        h.outbox.get_mut("child").unwrap().on_message_ack(&id);
        assert!(h.outbox.get("child").unwrap().messages.is_empty());
        assert_eq!(h.unread_count(), 0);
    }

    #[test]
    fn ingest_marks_unread_dedups_and_read_acks() {
        let mut h = child_with_parent();
        let ts = "2026-08-24T12:00:00.000Z".to_string();
        assert_eq!(
            h.ingest_message("parent", "msg-1".into(), "hi".into(), ts.clone()),
            IngestMessage::New { body: "hi".into() }
        );
        assert_eq!(h.unread_count(), 1);
        assert!(!h.messages.get("parent").unwrap()[0].read);
        assert_eq!(
            h.ingest_message("parent", "msg-1".into(), "hi".into(), ts),
            IngestMessage::Duplicate
        );
        assert_eq!(h.unread_count(), 1);
        let acked = h.mark_thread_read("parent");
        assert_eq!(acked, vec!["msg-1".to_string()]);
        assert_eq!(h.unread_count(), 0);
        assert!(h.messages.get("parent").unwrap()[0].read);
        assert!(h.mark_thread_read("parent").is_empty());
    }

    #[test]
    fn thread_drops_oldest_after_50() {
        let mut h = parent_with_child();
        for i in 0..51 {
            h.send_message("child", format!("m{i}")).unwrap();
        }
        let thread = h.messages.get("child").unwrap();
        assert_eq!(thread.len(), 50);
        assert_eq!(thread[0].body, "m1");
        assert_eq!(thread[49].body, "m50");
    }

    #[test]
    fn ingest_replay_after_thread_slide_is_duplicate() {
        let mut h = child_with_parent();
        assert_eq!(
            h.ingest_message("parent", "m0".into(), "zero".into(), String::new()),
            IngestMessage::New {
                body: "zero".into()
            }
        );
        for i in 1..=50 {
            assert!(matches!(
                h.ingest_message("parent", format!("m{i}"), format!("b{i}"), String::new()),
                IngestMessage::New { .. }
            ));
        }
        let ids: Vec<String> = h
            .messages
            .get("parent")
            .unwrap()
            .iter()
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(ids.first().map(String::as_str), Some("m1"));
        assert_eq!(ids.last().map(String::as_str), Some("m50"));
        assert_eq!(ids.len(), 50);
        let unread_before = h.unread_count();
        assert_eq!(
            h.ingest_message("parent", "m0".into(), "zero".into(), String::new()),
            IngestMessage::Duplicate
        );
        assert_eq!(h.unread_count(), unread_before);
        let ids: Vec<String> = h
            .messages
            .get("parent")
            .unwrap()
            .iter()
            .map(|m| m.id.clone())
            .collect();
        assert_eq!(ids, (1..=50).map(|i| format!("m{i}")).collect::<Vec<_>>());
        assert!(h
            .seen_message_ids
            .get("parent")
            .unwrap()
            .iter()
            .any(|id| id == "m0"));
        let dir = test_dir();
        let path = dir.join("household.json");
        save(&path, &h).unwrap();
        let mut loaded = load(&path).unwrap();
        assert_eq!(
            loaded.ingest_message("parent", "m0".into(), "zero".into(), String::new()),
            IngestMessage::Duplicate
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn messages_persist_on_household_not_device() {
        let mut h = parent_with_child();
        h.send_message("child", "dinner in 10".into()).unwrap();
        let dir = test_dir();
        let path = dir.join("household.json");
        save(&path, &h).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert!(v["self_device"].get("messages").is_none());
        assert!(v["peers"]["child"].get("messages").is_none());
        assert_eq!(v["messages"]["child"][0]["body"], "dinner in 10");
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.messages.get("child").unwrap().len(), 1);
        assert!(loaded.peers.get("child").unwrap().messages.is_empty());
        let st = loaded.status(false);
        assert_eq!(st.unread, 0);
        let kid = st
            .devices
            .iter()
            .find(|d| d.id == "child")
            .expect("child in status");
        assert_eq!(kid.messages[0].body, "dinner in 10");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn ingest_status_unread_and_derived_slice() {
        let mut h = child_with_parent();
        h.ingest_message(
            "parent",
            "msg-9".into(),
            "please unlock".into(),
            String::new(),
        );
        let st = h.status(true);
        assert_eq!(st.unread, 1);
        let parent = st
            .devices
            .iter()
            .find(|d| d.id == "parent")
            .expect("parent in status");
        assert_eq!(parent.messages[0].body, "please unlock");
        assert!(!parent.messages[0].read);
        assert!(st.self_device.messages.is_empty());
    }

    #[test]
    fn inbound_strips_controls_and_caps_280() {
        let mut h = child_with_parent();
        let body = format!("hi\x01\n{}", "x".repeat(300));
        match h.ingest_message("parent", "msg-long".into(), body, String::new()) {
            IngestMessage::New { body } => {
                assert!(!body.contains('\u{1}'));
                assert!(body.starts_with("hi\n"));
                assert_eq!(body.chars().count(), 280);
            }
            other => panic!("expected New, got {other:?}"),
        }
    }

    #[test]
    fn forget_peer_drops_threads_and_asks() {
        let mut h = parent_with_child();
        h.send_message("child", "later".into()).unwrap();
        h.asks.push(TimeAsk::new(
            fresh_ask_id("rm"),
            "child".into(),
            "child-a".into(),
            30,
        ));
        let peer = h.forget_peer("child").unwrap();
        assert_eq!(peer.id, "child");
        assert!(h.peers.is_empty());
        assert!(h.messages.is_empty());
        assert!(h.outbox.is_empty());
        assert!(h.asks.iter().all(|a| a.from != "child"));
        assert!(h.forget_peer("parent").is_err());
        assert!(h.forget_peer("missing").is_err());
    }

    #[test]
    fn leave_household_unlocks_child() {
        let mut h = child_with_parent();
        h.self_device.paired = true;
        crate::lock::apply_parent_lock(&mut h.self_device, true);
        h.send_message("parent", "hi".into()).unwrap();
        assert!(h.self_device.parent_lock);
        h.leave_household();
        crate::policy::evaluate(&mut h);
        assert!(h.peers.is_empty());
        assert!(h.messages.is_empty());
        assert!(!h.self_device.paired);
        assert!(!h.self_device.parent_lock);
        assert!(!h.self_device.locked);
        assert!(h.self_device.lock_reason.is_none());
    }

    #[test]
    fn child_leave_asks_parent_and_stays_paired() {
        let mut h = child_with_parent();
        h.self_device.paired = true;
        let (parent_id, ask) = h.queue_leave_ask().unwrap();
        assert_eq!(parent_id, "parent");
        assert!(ask.leave);
        assert!(h.self_device.paired);
        assert!(h.pending_leave());
        assert_eq!(h.peers.len(), 1);
        let st = h.status(true);
        assert!(st.pending_leave);
        assert!(st.self_device.paired);

        let mut p = parent_with_child();
        assert!(p.ingest_ask("child", ask.id.clone(), 0, "c".into(), true));
        assert!(p.asks[0].leave);
        p.forget_peer("child").unwrap();
        assert!(p.asks.is_empty());
    }
}
