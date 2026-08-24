use chrono::Datelike;
use hearth::hypr;
use hearth::ipc;
use hearth::mesh::{self, MeshEvent, MeshHandle};
use hearth::migrate;
use hearth::pairing;
use hearth::proto::{
    apply_authority, apply_extra_for_date, merge_child_telemetry, Authority, Grant, PathKind, Role,
    Rpc, RpcReply, Status, TimeAsk, Wire, SCHEMA_V2,
};
use hearth::screen_time;
use hearth::store::{self, Household};
use hearth::updates;
use iroh::EndpointId;
use std::collections::BTreeSet;
use std::str::FromStr;
use std::sync::Arc;
use tokio::sync::Mutex;
use tracing::{info, warn};

struct App {
    household: Household,
    pairing: Option<hearth::proto::Pairing>,
    mesh: MeshHandle,
    last_day: u32,
    mesh_ready: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::from_default_env().add_directive("hearth=info".parse()?),
        )
        .init();

    let path = store::household_path()?;
    let role = parse_role();
    let mut household = if path.exists() {
        store::load(&path).unwrap_or_else(|_| Household::new(role.clone(), whoami()))
    } else {
        Household::new(role, whoami())
    };
    let was_v1 = household.schema < SCHEMA_V2;
    migrate::apply_v1_schedules_if_needed(&mut household);

    let key_path = store::endpoint_key_path()?;
    let secret = mesh::load_or_create_key(&key_path)?;
    let (mesh, mut mesh_events) = mesh::bind(secret).await?;
    let endpoint_id = mesh.id_hex();
    migrate::apply_bound_id(&mut household, &endpoint_id);
    household.schema = SCHEMA_V2;
    if was_v1 && path.exists() {
        store::backup_v1_once(&path)?;
    }
    store::save(&path, &household)?;
    info!(id = %household.self_device.endpoint_id, "hearthd listening");

    let peers = peer_ids(&household);
    let _ = mesh.set_peers(peers).await;

    let app = Arc::new(Mutex::new(App {
        last_day: chrono::Local::now().ordinal(),
        household,
        pairing: None,
        mesh: mesh.clone(),
        mesh_ready: false,
    }));

    let online_app = app.clone();
    let online_mesh = mesh.clone();
    tokio::spawn(async move {
        online_mesh.wait_online().await;
        online_app.lock().await.mesh_ready = true;
        info!("mesh_ready=true");
    });

    let listener = ipc::bind().await?;
    let tick_app = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(60));
        loop {
            interval.tick().await;
            // Blocking subprocesses and Hyprland IPC must not hold the household
            // lock — a stuck `omarchy-update` used to freeze every `hearth status`.
            let update_available = tokio::time::timeout(
                std::time::Duration::from_secs(20),
                tokio::task::spawn_blocking(updates::update_available),
            )
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or(false);
            let focus = tokio::task::spawn_blocking(hypr::active_window)
                .await
                .ok()
                .and_then(Result::ok);

            let mut g = tick_app.lock().await;
            let app = &mut *g;
            screen_time::rollover_if_needed(&mut app.last_day, &mut app.household);
            screen_time::tick(&mut app.household);
            app.household.self_device.update_available = update_available;
            let should_lock = app.household.self_device.locked;
            if let Some(focus) = focus {
                if !app.household.self_device.locked {
                    app.household.self_device.app_class = focus.class;
                    app.household.self_device.app_title = focus.title;
                }
            }
            let snapshot = app.household.clone();
            drop(g);
            if let Ok(p) = store::household_path() {
                let _ = store::save(&p, &snapshot);
            }
            if should_lock {
                let _ = std::process::Command::new("loginctl")
                    .args(["lock-session"])
                    .status();
            }
        }
    });

    let hb_app = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(mesh::HEARTBEAT_EVERY);
        loop {
            interval.tick().await;
            let (mesh, peers, telem) = {
                let g = hb_app.lock().await;
                (
                    g.mesh.clone(),
                    peer_ids(&g.household),
                    g.household.self_device.telemetry(),
                )
            };
            let msg = Wire::Heartbeat { telem };
            for to in peers {
                let _ = mesh.send(to, msg.clone()).await;
            }
        }
    });

    loop {
        tokio::select! {
            acc = listener.accept() => {
                let (mut stream, _) = acc?;
                let app = app.clone();
                tokio::spawn(async move {
                    let rpc = match ipc::read_rpc(&mut stream).await {
                        Ok(r) => r,
                        Err(e) => {
                            warn!("rpc: {e}");
                            return;
                        }
                    };
                    let reply = handle(app, rpc).await;
                    let _ = ipc::serve_one(stream, reply).await;
                });
            }
            ev = mesh_events.recv() => {
                let Some(ev) = ev else { break; };
                handle_mesh_event(&app, ev).await;
            }
        }
    }
    Ok(())
}

fn snapshot(g: &App) -> Status {
    let mut s = g.household.status(g.pairing.clone());
    s.mesh_ready = g.mesh_ready;
    s
}

fn peer_ids(h: &Household) -> BTreeSet<EndpointId> {
    h.peers
        .keys()
        .filter_map(|s| EndpointId::from_str(s).ok())
        .collect()
}

fn parse_eid(s: &str) -> Option<EndpointId> {
    EndpointId::from_str(s).ok()
}

async fn persist(household: &Household) {
    if let Ok(p) = store::household_path() {
        let _ = store::save(&p, household);
    }
}

async fn flush_outbox(app: &Arc<Mutex<App>>, peer: &str) {
    let (mesh, frames, to) = {
        let g = app.lock().await;
        let Some(to) = parse_eid(peer) else {
            return;
        };
        if to == g.mesh.id() {
            return;
        }
        let frames = g
            .household
            .outbox
            .get(peer)
            .map(|o| o.frames())
            .unwrap_or_default();
        (g.mesh.clone(), frames, to)
    };
    for msg in frames {
        let _ = mesh.send(to, msg).await;
    }
}

async fn handle(app: Arc<Mutex<App>>, rpc: Rpc) -> RpcReply {
    if matches!(rpc, Rpc::UpdatePush { .. }) {
        let g = app.lock().await;
        return RpcReply {
            ok: false,
            error: Some("not implemented".into()),
            status: Some(snapshot(&g)),
        };
    }

    let mut outgoing: Option<(EndpointId, Wire)> = None;
    let mut pairing_gate: Option<(bool, Option<String>)> = None;
    let mut refresh_peers = false;

    let mut g = app.lock().await;
    let result: anyhow::Result<()> = match rpc {
        Rpc::Status => Ok(()),
        Rpc::PairCreate => {
            let code = pairing::short_code();
            let ticket = pairing::ticket(&g.household.self_device.endpoint_id, &code);
            g.pairing = Some(hearth::proto::Pairing {
                code: code.clone(),
                ticket: ticket.clone(),
                host_id: g.household.self_device.id.clone(),
                guest_id: None,
                guest_endpoint: None,
            });
            info!("pairing {code}");
            eprintln!("{}", pairing::qr_string(&ticket));
            pairing_gate = Some((true, Some(code)));
            Ok(())
        }
        Rpc::PairJoin { code } => {
            if let Some(p) = g.pairing.clone() {
                if pairing::codes_match(&p.code, &code) {
                    g.pairing = Some(hearth::proto::Pairing {
                        guest_id: Some(g.household.self_device.id.clone()),
                        guest_endpoint: Some(g.household.self_device.endpoint_id.clone()),
                        ..p
                    });
                    Ok(())
                } else {
                    Err(anyhow::anyhow!("code does not match"))
                }
            } else {
                Err(anyhow::anyhow!(
                    "no household is pairing — start from the parent system"
                ))
            }
        }
        Rpc::PairConfirm => {
            if let Some(p) = g.pairing.take() {
                pairing_gate = Some((false, None));
                if let Some(guest_id) = p.guest_id.clone() {
                    if g.household.self_device.id != guest_id {
                        let mut device = g.household.self_device.clone();
                        device.id = guest_id.clone();
                        device.name = guest_id.clone();
                        device.role = Role::Child;
                        device.paired = true;
                        device.online = true;
                        device.path = PathKind::Lan;
                        device.endpoint_id = p.guest_endpoint.clone().unwrap_or_default();
                        g.household.peers.insert(guest_id, device);
                        refresh_peers = true;
                    } else {
                        g.household.self_device.paired = true;
                    }
                }
                Ok(())
            } else {
                Err(anyhow::anyhow!("nothing to confirm"))
            }
        }
        Rpc::PairCancel => {
            g.pairing = None;
            pairing_gate = Some((false, None));
            Ok(())
        }
        Rpc::Grant { id, minutes } => {
            if let Some(d) = g.household.peer_mut(&id) {
                d.extra_minutes = d.extra_minutes.saturating_add(minutes);
                if !d.parent_lock {
                    d.locked = false;
                }
                let date_key = d.date_key.clone();
                let extra = d.extra_minutes;
                let auth = Authority::from_device(d);
                let grant = Grant {
                    ask_id: None,
                    extra_minutes: extra,
                    date_key: date_key.clone(),
                };
                for ask in &mut g.household.asks {
                    if ask.from == id {
                        ask.granted_extra = Some(extra);
                        ask.date_key = Some(date_key.clone());
                    }
                }
                let ob = g.household.outbox.entry(id.clone()).or_default();
                ob.grants.push(grant);
                ob.replace_authority(auth);
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((
                            to,
                            Wire::Grant {
                                ask_id: None,
                                extra_minutes: extra,
                                date_key,
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        Rpc::Lock { id } => {
            if let Some(d) = g.household.peer_mut(&id) {
                d.parent_lock = true;
                d.locked = true;
                let auth = Authority::from_device(d);
                g.household
                    .outbox
                    .entry(id.clone())
                    .or_default()
                    .replace_authority(auth);
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((
                            to,
                            Wire::Lock {
                                locked: true,
                                reason: Some("parent".into()),
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        Rpc::Unlock { id } => {
            if let Some(d) = g.household.peer_mut(&id) {
                d.parent_lock = false;
                d.locked = false;
                let auth = Authority::from_device(d);
                g.household
                    .outbox
                    .entry(id.clone())
                    .or_default()
                    .replace_authority(auth);
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((
                            to,
                            Wire::Lock {
                                locked: false,
                                reason: None,
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        Rpc::UpdatePush { .. } => Ok(()),
        Rpc::Ask { minutes } => {
            let from = g.household.self_device.id.clone();
            let from_name = g.household.self_device.name.clone();
            let ask = TimeAsk {
                id: format!("ask-{}", chrono::Utc::now().timestamp()),
                from,
                from_name: from_name.clone(),
                minutes,
                granted_extra: None,
                date_key: None,
            };
            g.household.asks.push(ask.clone());
            if matches!(g.household.role, Role::Child) {
                if let Some(parent) = g
                    .household
                    .peers
                    .values()
                    .find(|d| matches!(d.role, Role::Parent))
                    .cloned()
                {
                    g.household
                        .outbox
                        .entry(parent.id.clone())
                        .or_default()
                        .replace_ask(ask.clone());
                    if let Some(to) = parse_eid(&parent.id) {
                        outgoing = Some((
                            to,
                            Wire::Ask {
                                id: ask.id,
                                minutes: ask.minutes,
                                from_name,
                            },
                        ));
                    }
                }
            }
            Ok(())
        }
        Rpc::PolicySet { id, limit, bedtime } => {
            if let Some(d) = g.household.peer_mut(&id) {
                if let Some(n) = limit {
                    d.limit_minutes = n;
                    for day in [
                        &mut d.schedule.weekdays.mon,
                        &mut d.schedule.weekdays.tue,
                        &mut d.schedule.weekdays.wed,
                        &mut d.schedule.weekdays.thu,
                        &mut d.schedule.weekdays.fri,
                        &mut d.schedule.weekdays.sat,
                        &mut d.schedule.weekdays.sun,
                    ] {
                        day.cap_minutes = n;
                    }
                }
                if let Some(b) = bedtime {
                    d.bedtime = b.clone();
                    for day in [
                        &mut d.schedule.weekdays.mon,
                        &mut d.schedule.weekdays.tue,
                        &mut d.schedule.weekdays.wed,
                        &mut d.schedule.weekdays.thu,
                        &mut d.schedule.weekdays.fri,
                        &mut d.schedule.weekdays.sat,
                        &mut d.schedule.weekdays.sun,
                    ] {
                        day.bedtime = b.clone();
                    }
                }
                d.schedule_revision = d
                    .schedule_revision
                    .saturating_add(1)
                    .max(chrono::Utc::now().timestamp_millis() as u64);
                let auth = Authority::from_device(d);
                let revision = d.schedule_revision;
                let schedule = d.schedule.clone();
                g.household
                    .outbox
                    .entry(id.clone())
                    .or_default()
                    .replace_authority(auth);
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((to, Wire::Policy { revision, schedule }));
                    }
                }
            }
            Ok(())
        }
    };

    let household = g.household.clone();
    let mesh = g.mesh.clone();
    let peers = if refresh_peers {
        Some(peer_ids(&g.household))
    } else {
        None
    };
    drop(g);
    persist(&household).await;

    if let Some((live, code)) = pairing_gate {
        let _ = mesh.set_pairing(live, code).await;
    }
    if let Some(peers) = peers {
        let _ = mesh.set_peers(peers).await;
    }

    let send_err = match outgoing {
        None => None,
        Some((to, msg)) => mesh.send_sync(to, msg).await.err(),
    };

    let g = app.lock().await;
    let status = snapshot(&g);
    match (result, send_err) {
        (Ok(()), None) => RpcReply {
            ok: true,
            error: None,
            status: Some(status),
        },
        (Err(e), _) => RpcReply {
            ok: false,
            error: Some(e.to_string()),
            status: Some(status),
        },
        (Ok(()), Some(e)) => RpcReply {
            ok: false,
            error: Some(e.to_string()),
            status: Some(status),
        },
    }
}

async fn handle_mesh_event(app: &Arc<Mutex<App>>, ev: MeshEvent) {
    match ev {
        MeshEvent::PathChanged { from, path } => {
            let id = from.to_string();
            let household = {
                let mut g = app.lock().await;
                if let Some(d) = g.household.peer_mut(&id) {
                    d.set_path(path);
                    d.online = !matches!(path, PathKind::Offline);
                }
                g.household.clone()
            };
            persist(&household).await;
            flush_outbox(app, &id).await;
        }
        MeshEvent::PeerDown { from } => {
            let id = from.to_string();
            let household = {
                let mut g = app.lock().await;
                if let Some(d) = g.household.peer_mut(&id) {
                    d.online = false;
                    d.set_path(PathKind::Offline);
                }
                g.household.clone()
            };
            persist(&household).await;
        }
        MeshEvent::IncomingUnknown { from, msg } => {
            if let Wire::PairAck { code, device } = msg {
                let mut g = app.lock().await;
                if let Some(p) = g.pairing.as_mut() {
                    if pairing::codes_match(&p.code, &code) {
                        p.guest_id = Some(device.id);
                        p.guest_endpoint = Some(from.to_string());
                    }
                }
            }
        }
        MeshEvent::Recv { from, msg, path } => {
            let id = from.to_string();
            let mut follow_up: Vec<(EndpointId, Wire)> = Vec::new();
            let flush = {
                let mut g = app.lock().await;
                let local_is_parent = matches!(g.household.role, Role::Parent);
                match msg {
                    Wire::Hello { telem } | Wire::Heartbeat { telem } => {
                        if local_is_parent {
                            let household = &mut g.household;
                            if let Some(peer) = household.peers.get_mut(&id) {
                                let outbox = household.outbox.get_mut(&id);
                                merge_child_telemetry(peer, &mut household.asks, outbox, &telem);
                            }
                        } else if let Some(peer) = g.household.peers.get_mut(&id) {
                            peer.online = true;
                            peer.set_path(path);
                            if !telem.name.is_empty() {
                                peer.name = telem.name;
                            }
                            if !telem.hostname.is_empty() {
                                peer.hostname = telem.hostname;
                            }
                        }
                        true
                    }
                    Wire::Authority {
                        revision,
                        schedule,
                        parent_lock,
                        extra_minutes,
                        date_key,
                        r#override,
                    } => {
                        if !local_is_parent {
                            apply_authority(
                                &mut g.household.self_device,
                                &Authority {
                                    revision,
                                    schedule,
                                    parent_lock,
                                    extra_minutes,
                                    date_key,
                                    r#override,
                                },
                            );
                            if g.household.self_device.parent_lock {
                                g.household.self_device.locked = true;
                            }
                        }
                        false
                    }
                    Wire::Policy { revision, schedule } => {
                        if !local_is_parent && revision > g.household.self_device.schedule_revision
                        {
                            g.household.self_device.schedule_revision = revision;
                            g.household.self_device.schedule = schedule;
                        }
                        false
                    }
                    Wire::Grant {
                        ask_id,
                        extra_minutes,
                        date_key,
                    } => {
                        if !local_is_parent {
                            let applied = apply_extra_for_date(
                                &mut g.household.self_device,
                                &date_key,
                                extra_minutes,
                            );
                            if applied && !g.household.self_device.parent_lock {
                                g.household.self_device.locked = false;
                            }
                            if let Some(ask_id) = ask_id.clone() {
                                if let Some(ob) = g.household.outbox.get_mut(&id) {
                                    ob.asks.retain(|a| a.id != ask_id);
                                }
                                follow_up.push((from, Wire::GrantAck { ask_id }));
                            }
                        }
                        false
                    }
                    Wire::GrantAck { ask_id } => {
                        g.household.asks.retain(|a| a.id != ask_id);
                        if let Some(ob) = g.household.outbox.get_mut(&id) {
                            ob.on_grant_ack(&ask_id);
                        }
                        false
                    }
                    Wire::Deny { ask_id } => {
                        g.household.asks.retain(|a| a.id != ask_id);
                        if let Some(ob) = g.household.outbox.get_mut(&id) {
                            ob.asks.retain(|a| a.id != ask_id);
                        }
                        false
                    }
                    Wire::Lock { locked, .. } => {
                        if !local_is_parent {
                            g.household.self_device.parent_lock = locked;
                            if locked {
                                g.household.self_device.locked = true;
                            }
                        }
                        false
                    }
                    Wire::Ask {
                        id: ask_id,
                        minutes,
                        from_name,
                    } => {
                        if local_is_parent {
                            g.household.asks.retain(|a| a.from != id);
                            g.household.asks.push(TimeAsk {
                                id: ask_id,
                                from: id.clone(),
                                from_name,
                                minutes,
                                granted_extra: None,
                                date_key: None,
                            });
                        }
                        false
                    }
                    Wire::Message {
                        id: msg_id,
                        body,
                        ts,
                    } => {
                        let self_id = g.household.self_device.id.clone();
                        let thread = g.household.messages.entry(id.clone()).or_default();
                        thread.push(hearth::proto::ChatMessage {
                            id: msg_id.clone(),
                            from: id.clone(),
                            to: self_id,
                            body,
                            ts,
                            read: false,
                        });
                        if thread.len() > 50 {
                            let extra = thread.len() - 50;
                            thread.drain(..extra);
                        }
                        follow_up.push((from, Wire::MessageAck { id: msg_id }));
                        false
                    }
                    Wire::MessageAck { id: msg_id } => {
                        if let Some(ob) = g.household.outbox.get_mut(&id) {
                            ob.on_message_ack(&msg_id);
                        }
                        false
                    }
                    Wire::Override {
                        hash,
                        nonce,
                        expires_at,
                        minutes,
                    } => {
                        if !local_is_parent {
                            g.household.self_device.r#override =
                                Some(hearth::proto::OverrideSpec {
                                    hash,
                                    nonce,
                                    expires_at,
                                    minutes,
                                    used: false,
                                });
                        }
                        false
                    }
                    Wire::OverrideUsed { at } => {
                        if let Some(peer) = g.household.peers.get_mut(&id) {
                            if let Some(spec) = peer.r#override.as_mut() {
                                spec.used = true;
                            }
                            let _ = at;
                        }
                        if let Some(ob) = g.household.outbox.get_mut(&id) {
                            ob.override_used = None;
                        }
                        false
                    }
                    Wire::UpdatePush => {
                        follow_up.push((
                            from,
                            Wire::UpdateResult {
                                ok: false,
                                error: Some("not implemented".into()),
                            },
                        ));
                        false
                    }
                    Wire::UpdateResult { .. }
                    | Wire::PairOffer { .. }
                    | Wire::PairAck { .. }
                    | Wire::PairConfirm { .. } => false,
                }
            };
            let household = app.lock().await.household.clone();
            persist(&household).await;
            if flush {
                flush_outbox(app, &id).await;
            }
            let mesh = app.lock().await.mesh.clone();
            for (to, msg) in follow_up {
                let _ = mesh.send(to, msg).await;
            }
        }
    }
}

fn parse_role() -> Role {
    match std::env::var("HEARTH_ROLE").ok().as_deref() {
        Some("child") => Role::Child,
        _ => Role::Parent,
    }
}

fn whoami() -> String {
    std::env::var("USER").unwrap_or_else(|_| "omarchy".into())
}
