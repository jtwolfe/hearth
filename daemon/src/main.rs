use hearth::hypr;
use hearth::ipc;
use hearth::lan;
use hearth::lock;
use hearth::mesh::{self, MeshEvent, MeshHandle};
use hearth::migrate;
use hearth::notify;
use hearth::pairing;
use hearth::policy;
use hearth::proto::{
    apply_inbound_policy, Authority, PathKind, Role, Rpc, RpcReply, Status, Wire, SCHEMA_V2,
};
use hearth::store::{self, Household, UpdatePushPlan};
use hearth::updates;
use iroh::EndpointId;
use std::collections::BTreeSet;
use std::str::FromStr;
use std::sync::Arc;
use std::time::Instant;
use tokio::sync::Mutex;
use tracing::{info, warn};

struct App {
    household: Household,
    mesh: MeshHandle,
    mesh_ready: bool,
    last_overlay_hint: Instant,
    overlay_hint_gen: u64,
    overlay_hints: lock::OverlayHintTx,
    update_in_flight: bool,
    update_check_epoch: u64,
    used_secs: u32,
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
    if household.pairing.as_ref().is_some_and(pairing::is_expired) {
        household.pairing = None;
    }
    store::save(&path, &household)?;
    info!(id = %household.self_device.endpoint_id, "hearthd listening");

    let peers = allowlist(&household);
    let _ = mesh.set_peers(peers).await;
    if matches!(household.role, Role::Parent) {
        if let Some(p) = &household.pairing {
            let _ = mesh.set_pairing(true, Some(p.code.clone())).await;
        }
    }

    let app = Arc::new(Mutex::new(App {
        household,
        mesh: mesh.clone(),
        mesh_ready: false,
        last_overlay_hint: Instant::now()
            .checked_sub(lock::OVERLAY_HINT_EVERY)
            .unwrap_or_else(Instant::now),
        overlay_hint_gen: 0,
        overlay_hints: lock::OverlayHintTx::start(),
        update_in_flight: false,
        update_check_epoch: 0,
        used_secs: 0,
    }));

    let online_app = app.clone();
    let online_mesh = mesh.clone();
    tokio::spawn(async move {
        online_mesh.wait_online().await;
        online_app.lock().await.mesh_ready = true;
        info!("mesh_ready=true");
    });

    let beacon_app = app.clone();
    tokio::spawn(async move {
        pairing_maintenance_loop(beacon_app).await;
    });

    let listener = ipc::bind().await?;

    // 1s enforce: schedule evaluate, minute accumulator, overlay re-assert.
    let overlay_app = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            let (is_child, need_hypr) = {
                let g = overlay_app.lock().await;
                let child = matches!(g.household.role, Role::Child);
                (child, child)
            };
            let (focus, idle) = if need_hypr {
                let focus = tokio::task::spawn_blocking(hypr::active_window)
                    .await
                    .ok()
                    .and_then(Result::ok);
                let idle = tokio::task::spawn_blocking(hypr::is_idle)
                    .await
                    .ok()
                    .unwrap_or(false);
                (focus, idle)
            } else {
                (None, false)
            };
            let mut g = overlay_app.lock().await;
            if expire_asks(&mut g) {
                persist(&g.household);
            }
            if is_child {
                let was_locked = g.household.self_device.locked;
                let changed = policy::evaluate(&mut g.household);
                let mut used = g.used_secs;
                let counted = policy::account_second(&mut g.household, idle, &mut used);
                g.used_secs = used;
                apply_presence(&mut g.household, idle, focus);
                if changed || counted {
                    persist(&g.household);
                }
                let force = was_locked != g.household.self_device.locked;
                take_overlay_hint(&mut g, force);
            } else {
                take_overlay_hint(&mut g, false);
            }
        }
    });

    let update_app = app.clone();
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(updates::CHECK_EVERY);
        loop {
            interval.tick().await;
            // Not on the 1s/60s path — `omarchy-update-available` talks to the network.
            let started_epoch = update_app.lock().await.update_check_epoch;
            let Ok(Ok(available)) = tokio::time::timeout(
                updates::CHECK_TIMEOUT,
                tokio::task::spawn_blocking(updates::update_available),
            )
            .await
            else {
                // Timeout or join error: keep the previous flag.
                continue;
            };
            let mut g = update_app.lock().await;
            if !updates::commit_available_check(
                started_epoch,
                g.update_check_epoch,
                g.update_in_flight,
            ) {
                continue;
            }
            g.household.self_device.update_available = available;
            persist(&g.household);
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
                        Err(_) => {
                            // Do not log the payload: join words, tickets, and
                            // message bodies share this socket.
                            warn!("rpc parse failed");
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
    g.household.status(g.mesh_ready)
}

fn allowlist(h: &Household) -> BTreeSet<EndpointId> {
    let mut ids = peer_ids(h);
    if let Some(p) = &h.pairing {
        for cand in [p.guest_id.as_deref(), p.guest_endpoint.as_deref()]
            .into_iter()
            .flatten()
        {
            if let Some(id) = parse_eid(cand) {
                ids.insert(id);
            }
        }
    }
    ids
}

fn expire_pairing(g: &mut App) -> bool {
    if g.household.expire_pairing() {
        persist(&g.household);
        true
    } else {
        false
    }
}

fn expire_asks(g: &mut App) -> bool {
    g.household.expire_asks(chrono::Utc::now())
}

fn dispatch_notifies(notes: Vec<(String, String, notify::Urgency)>) {
    for (headline, body, urgency) in notes {
        notify::spawn(headline, body, urgency, Some(notify::PANEL_EXEC.into()));
    }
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

fn persist(household: &Household) {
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

fn join_raw(code: String, words: Option<String>) -> anyhow::Result<String> {
    if let Some(w) = words
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        pairing::ticket_from_words(w, &code)
    } else {
        Ok(code)
    }
}

async fn handle(app: Arc<Mutex<App>>, rpc: Rpc) -> RpcReply {
    match rpc {
        Rpc::PairCreate => handle_pair_create(app).await,
        Rpc::PairJoin { code, words } => match join_raw(code, words) {
            Ok(raw) => handle_pair_join(app, raw).await,
            Err(e) => {
                let g = app.lock().await;
                RpcReply {
                    ok: false,
                    error: Some(e.to_string()),
                    status: Some(snapshot(&g)),
                }
            }
        },
        Rpc::PairConfirm { name } => handle_pair_confirm(app, name).await,
        Rpc::PairCancel => handle_pair_cancel(app).await,
        Rpc::UpdatePush { id } => handle_update_push(app, id).await,
        Rpc::Forget { id } => handle_forget(app, id).await,
        rpc => handle_other(app, rpc).await,
    }
}

async fn handle_other(app: Arc<Mutex<App>>, rpc: Rpc) -> RpcReply {
    let mut outgoing: Option<(EndpointId, Wire)> = None;
    let mut acks: Vec<(EndpointId, Wire)> = Vec::new();
    let mut hint_overlay = false;
    let mut send_best_effort = false;

    let mut g = app.lock().await;
    let expired = expire_pairing(&mut g);
    let _ = expire_asks(&mut g);
    let mesh = g.mesh.clone();
    let result: anyhow::Result<()> = match rpc {
        Rpc::Status => Ok(()),
        Rpc::PairCreate
        | Rpc::PairJoin { .. }
        | Rpc::PairConfirm { .. }
        | Rpc::PairCancel
        | Rpc::UpdatePush { .. }
        | Rpc::Forget { .. } => {
            unreachable!("pairing, leave, forget, and update-push rpcs are handled separately")
        }
        Rpc::Grant {
            id,
            minutes,
            ask_id,
        } => {
            let is_self = id == g.household.self_device.id;
            match g.household.grant_to_peer(&id, minutes, ask_id) {
                Ok(msg) => {
                    if let Wire::Grant {
                        extra_minutes,
                        date_key,
                        ask_id,
                    } = &msg
                    {
                        info!(
                            extra_minutes,
                            date_key = %date_key,
                            ask = ask_id.as_deref().unwrap_or("-"),
                            "grant"
                        );
                    }
                    if let Some(to) = parse_eid(&id) {
                        if to != g.mesh.id() {
                            outgoing = Some((to, msg));
                        }
                    }
                    send_best_effort = true;
                    if is_self {
                        policy::evaluate(&mut g.household);
                        hint_overlay = true;
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Rpc::Deny { ask_id } => match g.household.deny_ask(&ask_id) {
            Ok((peer, msg)) => {
                if let Some(to) = parse_eid(&peer) {
                    if to != g.mesh.id() {
                        outgoing = Some((to, msg));
                    }
                }
                send_best_effort = true;
                Ok(())
            }
            Err(e) => Err(e),
        },
        Rpc::Lock { id } => {
            let is_self = id == g.household.self_device.id;
            if let Some(msg) = g.household.set_parent_lock(&id, true) {
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((to, msg));
                    }
                }
            }
            send_best_effort = true;
            if is_self {
                policy::evaluate(&mut g.household);
            }
            hint_overlay = is_self;
            Ok(())
        }
        Rpc::Unlock { id } => {
            let is_self = id == g.household.self_device.id;
            if let Some(msg) = g.household.set_parent_lock(&id, false) {
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((to, msg));
                    }
                }
            }
            send_best_effort = true;
            if is_self {
                policy::evaluate(&mut g.household);
            }
            hint_overlay = is_self;
            Ok(())
        }
        Rpc::Ask { minutes } => match g.household.queue_child_ask(minutes) {
            Ok((parent_id, ask)) => {
                if let Some(to) = parse_eid(&parent_id) {
                    if to != g.mesh.id() {
                        outgoing = Some((
                            to,
                            Wire::Ask {
                                id: ask.id,
                                minutes: ask.minutes,
                                from_name: ask.from_name,
                                leave: ask.leave,
                            },
                        ));
                    }
                }
                send_best_effort = true;
                Ok(())
            }
            Err(e) => Err(e),
        },
        Rpc::Leave => match g.household.queue_leave_ask() {
            Ok((parent_id, ask)) => {
                if let Some(to) = parse_eid(&parent_id) {
                    if to != g.mesh.id() {
                        outgoing = Some((
                            to,
                            Wire::Ask {
                                id: ask.id,
                                minutes: 0,
                                from_name: ask.from_name,
                                leave: true,
                            },
                        ));
                    }
                }
                send_best_effort = true;
                Ok(())
            }
            Err(e) => Err(e),
        },
        Rpc::PolicySet {
            id,
            limit,
            bedtime,
            wake,
            schedule,
            windows,
            day,
        } => {
            let is_self = id == g.household.self_device.id;
            let outcome = if let Some(d) = g.household.peer_mut(&id) {
                match policy::apply_policy_set(
                    d,
                    policy::PolicyPatch {
                        schedule,
                        limit,
                        bedtime,
                        wake,
                        windows,
                        day,
                    },
                    policy::now_millis(),
                ) {
                    Ok(revision) => {
                        info!(revision, "policy");
                        Ok(Authority::from_device(d))
                    }
                    Err(e) => Err(e),
                }
            } else {
                Err(anyhow::anyhow!("unknown device"))
            };
            match outcome {
                Ok(auth) => {
                    g.household
                        .outbox
                        .entry(id.clone())
                        .or_default()
                        .replace_authority(auth.clone());
                    if let Some(to) = parse_eid(&id) {
                        if to != g.mesh.id() {
                            outgoing = Some((to, auth.into()));
                        }
                    }
                    send_best_effort = true;
                    if is_self {
                        policy::evaluate(&mut g.household);
                        hint_overlay = true;
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Rpc::OverrideGenerate {
            id,
            minutes,
            ttl_secs,
        } => {
            let minutes = minutes.unwrap_or(hearth::overrides::DEFAULT_MINUTES);
            let ttl_secs = ttl_secs.unwrap_or(hearth::overrides::DEFAULT_TTL_SECS);
            match g.household.generate_override(&id, minutes, ttl_secs) {
                Ok(msg) => {
                    let prefix = match &msg {
                        Wire::Override { hash, .. } => hash.chars().take(8).collect::<String>(),
                        _ => String::new(),
                    };
                    info!(peer = %id, minutes, hash_prefix = %prefix, "override generate");
                    send_best_effort = true;
                    if let Some(to) = parse_eid(&id) {
                        if to != g.mesh.id() {
                            outgoing = Some((to, msg));
                        }
                    }
                    Ok(())
                }
                Err(e) => Err(e),
            }
        }
        Rpc::OverrideRedeem { code } => match g.household.redeem_override(&code) {
            Ok(msg) => {
                policy::evaluate(&mut g.household);
                hint_overlay = true;
                send_best_effort = true;
                info!(
                    minutes = g
                        .household
                        .self_device
                        .r#override
                        .as_ref()
                        .map(|o| o.minutes)
                        .unwrap_or(0),
                    "override redeem"
                );
                if let Some((id, msg)) = msg {
                    if let Some(to) = parse_eid(&id) {
                        if to != g.mesh.id() {
                            outgoing = Some((to, msg));
                        }
                    }
                }
                Ok(())
            }
            Err(e) => Err(e),
        },
        Rpc::MessageSend { id, body } => match g.household.send_message(&id, body) {
            Ok(msg) => {
                if let Some(to) = parse_eid(&id) {
                    if to != g.mesh.id() {
                        outgoing = Some((to, msg));
                    }
                }
                send_best_effort = true;
                Ok(())
            }
            Err(e) => Err(e),
        },
        Rpc::MessageRead { id } => {
            let ids = g.household.mark_thread_read(&id);
            if let Some(to) = parse_eid(&id) {
                if to != g.mesh.id() {
                    for mid in ids {
                        acks.push((to, Wire::MessageAck { id: mid }));
                    }
                }
            }
            Ok(())
        }
    };

    persist(&g.household);
    if hint_overlay {
        take_overlay_hint(&mut g, true);
    }
    drop(g);

    if expired {
        let _ = mesh.set_pairing(false, None).await;
    }

    // Best-effort (schedule, lock, grant, chat): queue on the mesh actor and
    // return. Waiting on send_sync blocked the bar RPC for up to 10s whenever
    // the child was on a relay. Outbox + the 2s heartbeat still retry.
    let send_err = match outgoing {
        None => None,
        Some((to, msg)) if send_best_effort => mesh.send(to, msg).await.err(),
        Some((to, msg)) => mesh.send_sync(to, msg).await.err(),
    };
    if send_best_effort {
        if let Some(e) = &send_err {
            warn!("override send: {e:#}");
        }
    }
    for (to, msg) in acks {
        let _ = mesh.send(to, msg).await;
    }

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
        (Ok(()), Some(_)) if send_best_effort => RpcReply {
            ok: true,
            error: None,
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
            {
                let mut g = app.lock().await;
                if let Some(d) = g.household.peer_mut(&id) {
                    d.set_path(path);
                    d.online = !matches!(path, PathKind::Offline);
                }
                persist(&g.household);
            }
            flush_outbox(app, &id).await;
        }
        MeshEvent::PeerDown { from } => {
            let id = from.to_string();
            let mut g = app.lock().await;
            if let Some(d) = g.household.peer_mut(&id) {
                d.online = false;
                d.set_path(PathKind::Offline);
            }
            persist(&g.household);
        }
        MeshEvent::PairingRateLimited => {
            let mesh = {
                let mut g = app.lock().await;
                g.household.pairing = None;
                persist(&g.household);
                g.mesh.clone()
            };
            let _ = mesh.set_pairing(false, None).await;
            let peers = allowlist(&app.lock().await.household);
            let _ = mesh.set_peers(peers).await;
        }
        MeshEvent::IncomingUnknown { from, msg } => {
            if let Wire::PairAck { code, device } = msg {
                let from_id = from.to_string();
                let mut refresh_peers = false;
                let mut expired = false;
                let mesh = {
                    let mut g = app.lock().await;
                    if expire_pairing(&mut g) {
                        expired = true;
                    } else {
                        let hostname = if !device.hostname.is_empty() {
                            Some(device.hostname.clone())
                        } else {
                            None
                        };
                        let name = if !device.name.is_empty() && device.name != device.id {
                            Some(device.name)
                        } else if hostname.is_some() {
                            hostname.clone()
                        } else if !device.name.is_empty() {
                            Some(device.name)
                        } else {
                            None
                        };
                        if let Some(p) = g.household.pairing.as_mut() {
                            if pairing::codes_match(&p.code, &code) {
                                let vacant = p.guest_id.is_none() && p.guest_endpoint.is_none();
                                if pairing::record_guest_if_vacant(p, &from_id, name, hostname)
                                    && vacant
                                {
                                    persist(&g.household);
                                    refresh_peers = true;
                                }
                            }
                        }
                    }
                    g.mesh.clone()
                };
                if expired {
                    let _ = mesh.set_pairing(false, None).await;
                    let peers = allowlist(&app.lock().await.household);
                    let _ = mesh.set_peers(peers).await;
                } else if refresh_peers {
                    let peers = allowlist(&app.lock().await.household);
                    let _ = mesh.set_peers(peers).await;
                }
            }
        }
        MeshEvent::Recv { from, msg, path } => {
            let id = from.to_string();
            let mut follow_up: Vec<(EndpointId, Wire)> = Vec::new();
            let mut refresh_peers = false;
            let mut hint_overlay = false;
            let mut apply_update_from: Option<EndpointId> = None;
            let mut notes: Vec<(String, String, notify::Urgency)> = Vec::new();
            let flush = {
                let mut g = app.lock().await;
                let _ = expire_asks(&mut g);
                let local_is_parent = matches!(g.household.role, Role::Parent);
                let flush = match msg {
                    Wire::Hello { telem } => {
                        apply_telem(&mut g, &id, &telem, path, local_is_parent);
                        maybe_fill_guest_identity(&mut g, &id, &telem.name, &telem.hostname);
                        let extra = try_auto_complete(&mut g, &id);
                        if !extra.is_empty() {
                            refresh_peers = true;
                            follow_up.extend(extra);
                        }
                        true
                    }
                    Wire::Heartbeat { telem } => {
                        apply_telem(&mut g, &id, &telem, path, local_is_parent);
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
                            let increased = g.household.apply_inbound_authority(
                                &id,
                                Authority {
                                    revision,
                                    schedule,
                                    parent_lock,
                                    extra_minutes,
                                    date_key,
                                    r#override,
                                },
                            );
                            policy::evaluate(&mut g.household);
                            hint_overlay = true;
                            if increased {
                                notes.push((
                                    "Hearth".into(),
                                    format!(
                                        "You have {} extra minutes today",
                                        g.household.self_device.extra_minutes
                                    ),
                                    notify::Urgency::Normal,
                                ));
                            }
                        }
                        false
                    }
                    Wire::Policy { revision, schedule } => {
                        if !local_is_parent {
                            apply_inbound_policy(&mut g.household.self_device, revision, schedule);
                            policy::evaluate(&mut g.household);
                            hint_overlay = true;
                        }
                        false
                    }
                    Wire::Grant {
                        ask_id,
                        extra_minutes,
                        date_key,
                    } => {
                        if !local_is_parent {
                            let before = g.household.self_device.extra_minutes;
                            let (ack, applied) = g.household.apply_inbound_grant(
                                &id,
                                ask_id,
                                extra_minutes,
                                &date_key,
                            );
                            if let Some(ask_id) = ack {
                                follow_up.push((from, Wire::GrantAck { ask_id }));
                            }
                            policy::evaluate(&mut g.household);
                            hint_overlay = true;
                            if applied && g.household.self_device.extra_minutes > before {
                                notes.push((
                                    "Hearth".into(),
                                    format!(
                                        "You have {} extra minutes today",
                                        g.household.self_device.extra_minutes
                                    ),
                                    notify::Urgency::Normal,
                                ));
                            }
                        }
                        false
                    }
                    Wire::GrantAck { ask_id } => {
                        g.household.apply_grant_ack(&id, &ask_id);
                        false
                    }
                    Wire::Deny { ask_id } => {
                        if g.household.apply_inbound_deny(&id, &ask_id) {
                            notes.push((
                                "Hearth".into(),
                                "not this time".into(),
                                notify::Urgency::Normal,
                            ));
                        }
                        false
                    }
                    Wire::Lock { locked, .. } => {
                        if !local_is_parent {
                            g.household.apply_inbound_lock(locked);
                            policy::evaluate(&mut g.household);
                            hint_overlay = true;
                        }
                        false
                    }
                    Wire::Ask {
                        id: ask_id,
                        minutes,
                        from_name,
                        leave,
                    } => {
                        if local_is_parent {
                            let name = if from_name.is_empty() {
                                id.clone()
                            } else {
                                from_name.clone()
                            };
                            if g.household.ingest_ask(&id, ask_id, minutes, from_name, leave) {
                                let body = if leave {
                                    format!("{name} asked to leave this household")
                                } else {
                                    format!("{name} asked for {minutes} more minutes")
                                };
                                notes.push(("Hearth".into(), body, notify::Urgency::Normal));
                            }
                        }
                        false
                    }
                    Wire::Message {
                        id: msg_id,
                        body,
                        ts,
                    } => {
                        match g.household.ingest_message(&id, msg_id.clone(), body, ts) {
                            store::IngestMessage::New { body } => {
                                follow_up.push((from, Wire::MessageAck { id: msg_id }));
                                notify::spawn_message(body);
                            }
                            store::IngestMessage::Duplicate => {
                                follow_up.push((from, Wire::MessageAck { id: msg_id }));
                            }
                            store::IngestMessage::Rejected => {}
                        }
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
                            g.household.apply_inbound_override(
                                &id,
                                hearth::proto::OverrideSpec {
                                    hash,
                                    nonce,
                                    expires_at,
                                    minutes,
                                    used: false,
                                    ..Default::default()
                                },
                            );
                        }
                        false
                    }
                    Wire::OverrideUsed { at, hash } => {
                        if g.household.apply_inbound_override_used(&id, &hash, at) {
                            info!(peer = %id, "override used");
                        }
                        false
                    }
                    Wire::UpdatePush => {
                        if local_is_parent {
                            follow_up.push((
                                from,
                                Wire::UpdateResult {
                                    ok: false,
                                    error: Some("parent does not apply updates".into()),
                                },
                            ));
                        } else if !g.update_in_flight {
                            g.update_in_flight = true;
                            apply_update_from = Some(from);
                        }
                        false
                    }
                    Wire::PairConfirm { device } => {
                        let name = if device.name.is_empty() {
                            None
                        } else {
                            Some(device.name)
                        };
                        maybe_fill_guest_identity(
                            &mut g,
                            &id,
                            name.as_deref().unwrap_or(""),
                            &device.hostname,
                        );
                        let extra = try_auto_complete(&mut g, &id);
                        if !extra.is_empty() {
                            refresh_peers = true;
                            follow_up.extend(extra);
                        }
                        false
                    }
                    Wire::UpdateResult { ok, error } => {
                        g.household.apply_update_result(&id, ok, error.as_deref());
                        match (ok, error.as_deref()) {
                            (true, _) => info!(peer = %id, "update push ok"),
                            (false, Some(e)) => warn!(peer = %id, error = %e, "update push err"),
                            (false, None) => warn!(peer = %id, "update push err"),
                        }
                        false
                    }
                    Wire::Forget => {
                        if local_is_parent {
                            if g.household.forget_peer(&id).is_ok() {
                                info!(peer = %id, "peer left");
                                refresh_peers = true;
                            }
                        } else if g.household.peers.contains_key(&id) {
                            g.household.leave_household();
                            policy::evaluate(&mut g.household);
                            hint_overlay = true;
                            refresh_peers = true;
                            info!("released from household");
                        }
                        false
                    }
                    Wire::PairOffer { .. } | Wire::PairAck { .. } => false,
                };
                persist(&g.household);
                if hint_overlay {
                    take_overlay_hint(&mut g, true);
                }
                flush
            };
            if flush {
                flush_outbox(app, &id).await;
            }
            if refresh_peers {
                let (mesh, peers) = {
                    let g = app.lock().await;
                    (g.mesh.clone(), allowlist(&g.household))
                };
                let _ = mesh.set_pairing(false, None).await;
                let _ = mesh.set_peers(peers).await;
            }
            let mesh = app.lock().await.mesh.clone();
            for (to, msg) in follow_up {
                let _ = mesh.send(to, msg).await;
            }
            if let Some(from) = apply_update_from {
                let app = app.clone();
                tokio::spawn(async move {
                    let (ok, error) = run_apply_update().await;
                    let mesh = {
                        let mut g = app.lock().await;
                        finish_local_apply(&mut g, ok, error.clone());
                        persist(&g.household);
                        g.mesh.clone()
                    };
                    if ok {
                        info!("update push ok");
                    } else {
                        warn!(error = error.as_deref().unwrap_or(""), "update push err");
                    }
                    let _ = mesh.send(from, Wire::UpdateResult { ok, error }).await;
                });
            }
            dispatch_notifies(notes);
        }
    }
}

fn apply_telem(
    g: &mut App,
    id: &str,
    telem: &hearth::proto::Telemetry,
    path: PathKind,
    local_is_parent: bool,
) {
    if local_is_parent {
        g.household.apply_child_telemetry(id, telem);
        if let Some(peer) = g.household.peers.get_mut(id) {
            peer.set_path(path);
        }
    } else if let Some(peer) = g.household.peers.get_mut(id) {
        peer.online = true;
        peer.set_path(path);
        if !telem.name.is_empty() {
            peer.name = telem.name.clone();
        }
        if !telem.hostname.is_empty() {
            peer.hostname = telem.hostname.clone();
        }
    }
}

fn maybe_fill_guest_identity(g: &mut App, from: &str, name: &str, hostname: &str) {
    if let Some(p) = g.household.pairing.as_mut() {
        let matches_guest =
            p.guest_id.as_deref() == Some(from) || p.guest_endpoint.as_deref() == Some(from);
        if !matches_guest {
            return;
        }
        if !name.is_empty() && p.guest_name.as_deref().unwrap_or("").is_empty() {
            p.guest_name = Some(name.to_string());
        }
        if !hostname.is_empty() && p.guest_hostname.as_deref().unwrap_or("").is_empty() {
            p.guest_hostname = Some(hostname.to_string());
        }
    }
}

fn guest_matches(p: &hearth::proto::Pairing, from: &str) -> bool {
    p.guest_id.as_deref() == Some(from) || p.guest_endpoint.as_deref() == Some(from)
}

fn try_auto_complete(g: &mut App, from: &str) -> Vec<(EndpointId, Wire)> {
    let Some(p) = g.household.pairing.as_ref() else {
        return Vec::new();
    };
    if pairing::is_expired(p) {
        g.household.pairing = None;
        return Vec::new();
    }
    if !guest_matches(p, from) {
        return Vec::new();
    }
    match g.household.trust_pairing(None) {
        Ok(_) => confirm_wires(g, from),
        Err(_) => Vec::new(),
    }
}

fn confirm_wires(g: &mut App, to: &str) -> Vec<(EndpointId, Wire)> {
    let Some(eid) = parse_eid(to) else {
        return Vec::new();
    };
    if eid == g.mesh.id() {
        return Vec::new();
    }
    let mut out = vec![
        (
            eid,
            Wire::PairConfirm {
                device: g.household.self_device.clone(),
            },
        ),
        (
            eid,
            Wire::Hello {
                telem: g.household.self_device.telemetry(),
            },
        ),
    ];
    if matches!(g.household.role, Role::Parent) {
        if let Some(peer) = g.household.peers.get(to) {
            let auth = Authority::from_device(peer);
            g.household
                .outbox
                .entry(to.to_string())
                .or_default()
                .replace_authority(auth.clone());
            out.push((eid, auth.into()));
        }
    }
    out
}

async fn run_apply_update() -> (bool, Option<String>) {
    match tokio::task::spawn_blocking(updates::apply_update).await {
        Ok(Ok(_)) => (true, None),
        Ok(Err(e)) => (false, Some(e.to_string())),
        Err(e) => (false, Some(e.to_string())),
    }
}

fn finish_local_apply(g: &mut App, ok: bool, error: Option<String>) {
    g.update_in_flight = false;
    g.update_check_epoch = g.update_check_epoch.wrapping_add(1);
    if ok {
        g.household.self_device.update_available = false;
        g.household.self_device.update_error = None;
    } else {
        let msg = error
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "update failed".into());
        g.household.self_device.update_error = Some(msg);
    }
}

async fn handle_update_push(app: Arc<Mutex<App>>, id: String) -> RpcReply {
    let mut g = app.lock().await;
    let expired = expire_pairing(&mut g);
    let mesh = g.mesh.clone();
    let plan = match g.household.push_update(&id) {
        Ok(p) => p,
        Err(e) => {
            return RpcReply {
                ok: false,
                error: Some(e.to_string()),
                status: Some(snapshot(&g)),
            };
        }
    };
    match plan {
        UpdatePushPlan::ApplyLocal => {
            if g.update_in_flight {
                return RpcReply {
                    ok: false,
                    error: Some("update already running".into()),
                    status: Some(snapshot(&g)),
                };
            }
            g.update_in_flight = true;
            drop(g);
            if expired {
                let _ = mesh.set_pairing(false, None).await;
            }
            let (ok, error) = run_apply_update().await;
            let mut g = app.lock().await;
            finish_local_apply(&mut g, ok, error.clone());
            persist(&g.household);
            if ok {
                info!("update push ok");
            } else {
                warn!(error = error.as_deref().unwrap_or(""), "update push err");
            }
            RpcReply {
                ok,
                error,
                status: Some(snapshot(&g)),
            }
        }
        UpdatePushPlan::Send(peer) => {
            persist(&g.household);
            let to = parse_eid(&peer).filter(|eid| *eid != g.mesh.id());
            drop(g);
            if expired {
                let _ = mesh.set_pairing(false, None).await;
            }
            let send_err = match to {
                Some(to) => mesh.send_sync(to, Wire::UpdatePush).await.err(),
                None => Some(anyhow::anyhow!("unknown system")),
            };
            let g = app.lock().await;
            let status = snapshot(&g);
            match send_err {
                None => RpcReply {
                    ok: true,
                    error: None,
                    status: Some(status),
                },
                Some(e) => RpcReply {
                    ok: false,
                    error: Some(e.to_string()),
                    status: Some(status),
                },
            }
        }
    }
}

async fn handle_pair_create(app: Arc<Mutex<App>>) -> RpcReply {
    let (mesh, code) = {
        let mut g = app.lock().await;
        if !matches!(g.household.role, Role::Parent) {
            return RpcReply {
                ok: false,
                error: Some("only the parent can start pairing".into()),
                status: Some(snapshot(&g)),
            };
        }
        let p = pairing::mint(&g.household.self_device.endpoint_id);
        let code = p.code.clone();
        tracing::debug!(last4 = %pairing::last4(&code), "pairing start");
        g.household.pairing = Some(p);
        persist(&g.household);
        (g.mesh.clone(), code)
    };
    let _ = mesh.set_pairing(true, Some(code)).await;
    let g = app.lock().await;
    RpcReply {
        ok: true,
        error: None,
        status: Some(snapshot(&g)),
    }
}

async fn handle_pair_join(app: Arc<Mutex<App>>, raw: String) -> RpcReply {
    let (mesh, self_device, blocked) = {
        let g = app.lock().await;
        (
            g.mesh.clone(),
            g.household.self_device.clone(),
            matches!(g.household.role, Role::Child) && g.household.self_device.paired,
        )
    };
    if blocked {
        let g = app.lock().await;
        return RpcReply {
            ok: false,
            error: Some("already paired".into()),
            status: Some(snapshot(&g)),
        };
    }
    match pairing::join_parent(&mesh, self_device, &raw).await {
        Ok(join) => {
            let mut g = app.lock().await;
            g.household.adopt_join(&join);
            persist(&g.household);
            let mesh = g.mesh.clone();
            let peers = allowlist(&g.household);
            let status = snapshot(&g);
            drop(g);
            let _ = mesh.set_peers(peers).await;
            RpcReply {
                ok: true,
                error: None,
                status: Some(status),
            }
        }
        Err(e) => {
            let g = app.lock().await;
            RpcReply {
                ok: false,
                error: Some(e.to_string()),
                status: Some(snapshot(&g)),
            }
        }
    }
}

async fn handle_pair_confirm(app: Arc<Mutex<App>>, name: Option<String>) -> RpcReply {
    let mut g = app.lock().await;
    match g.household.trust_pairing(name) {
        Ok(peer) => {
            persist(&g.household);
            let wires = confirm_wires(&mut g, &peer.id);
            let mesh = g.mesh.clone();
            let peers = allowlist(&g.household);
            drop(g);
            let _ = mesh.set_pairing(false, None).await;
            let _ = mesh.set_peers(peers).await;
            for (to, msg) in wires {
                if let Err(e) = mesh.send_sync(to, msg).await {
                    warn!("pair confirm send: {e:#}");
                }
            }
            let g = app.lock().await;
            RpcReply {
                ok: true,
                error: None,
                status: Some(snapshot(&g)),
            }
        }
        Err(e) => {
            let cleared = g.household.pairing.is_none();
            if cleared {
                persist(&g.household);
            }
            let mesh = g.mesh.clone();
            let peers = allowlist(&g.household);
            let status = snapshot(&g);
            drop(g);
            if cleared {
                let _ = mesh.set_pairing(false, None).await;
                let _ = mesh.set_peers(peers).await;
            }
            RpcReply {
                ok: false,
                error: Some(e.to_string()),
                status: Some(status),
            }
        }
    }
}

async fn handle_pair_cancel(app: Arc<Mutex<App>>) -> RpcReply {
    let mesh = {
        let mut g = app.lock().await;
        g.household.pairing = None;
        persist(&g.household);
        g.mesh.clone()
    };
    let _ = mesh.set_pairing(false, None).await;
    let peers = allowlist(&app.lock().await.household);
    let _ = mesh.set_peers(peers).await;
    let g = app.lock().await;
    RpcReply {
        ok: true,
        error: None,
        status: Some(snapshot(&g)),
    }
}

async fn handle_forget(app: Arc<Mutex<App>>, id: String) -> RpcReply {
    let (mesh, blocked) = {
        let g = app.lock().await;
        (g.mesh.clone(), !matches!(g.household.role, Role::Parent))
    };
    if blocked {
        let g = app.lock().await;
        return RpcReply {
            ok: false,
            error: Some("child must ask; a parent allows leave".into()),
            status: Some(snapshot(&g)),
        };
    }
    if let Some(to) = parse_eid(&id) {
        if to != mesh.id() {
            let _ = mesh.send_sync(to, Wire::Forget).await;
        }
    }
    let mut g = app.lock().await;
    match g.household.forget_peer(&id) {
        Ok(_) => {
            persist(&g.household);
            let peers = allowlist(&g.household);
            drop(g);
            let _ = mesh.set_peers(peers).await;
            info!(peer = %id, "removed system");
            let g = app.lock().await;
            RpcReply {
                ok: true,
                error: None,
                status: Some(snapshot(&g)),
            }
        }
        Err(e) => RpcReply {
            ok: false,
            error: Some(e.to_string()),
            status: Some(snapshot(&g)),
        },
    }
}

async fn pairing_maintenance_loop(app: Arc<Mutex<App>>) {
    let sock = if lan::enabled() {
        let port = lan::port();
        match lan::bind_sender(port) {
            Ok(s) => Some((s, port)),
            Err(e) => {
                tracing::debug!("lan beacon bind: {e:#}");
                None
            }
        }
    } else {
        None
    };
    let mut interval = tokio::time::interval(lan::BEACON_EVERY);
    loop {
        interval.tick().await;
        let (offer, expired) = {
            let mut g = app.lock().await;
            if expire_pairing(&mut g) {
                (None, true)
            } else if sock.is_none() || !matches!(g.household.role, Role::Parent) {
                (None, false)
            } else if let Some(p) = g.household.pairing.clone() {
                let name = if g.household.self_device.name.is_empty() {
                    g.household.self_device.hostname.clone()
                } else {
                    g.household.self_device.name.clone()
                };
                (
                    Some(Wire::PairOffer {
                        code: p.code,
                        ticket: p.ticket,
                        endpoint_id: g.household.self_device.endpoint_id.clone(),
                        name,
                    }),
                    false,
                )
            } else {
                (None, false)
            }
        };
        if expired {
            let mesh = app.lock().await.mesh.clone();
            let _ = mesh.set_pairing(false, None).await;
            let peers = allowlist(&app.lock().await.household);
            let _ = mesh.set_peers(peers).await;
        }
        if let (Some((sock, port)), Some(offer)) = (sock.as_ref(), offer) {
            let _ = lan::send_offer(sock, *port, &offer).await;
        }
    }
}

fn apply_presence(h: &mut Household, idle: bool, focus: Option<hypr::Focus>) {
    if !matches!(h.role, Role::Child) {
        return;
    }
    let d = &mut h.self_device;
    if d.locked {
        d.app_class = None;
        d.app_title = None;
        return;
    }
    if idle {
        return;
    }
    if let Some(focus) = focus {
        d.app_class = focus.class;
        d.app_title = focus.title;
    }
}

fn take_overlay_hint(g: &mut App, force: bool) {
    if !matches!(g.household.role, Role::Child) {
        return;
    }
    let locked = g.household.self_device.locked;
    if !lock::should_reassert_hint(g.last_overlay_hint.elapsed(), locked, force) {
        return;
    }
    g.last_overlay_hint = Instant::now();
    g.overlay_hint_gen = g.overlay_hint_gen.saturating_add(1);
    g.overlay_hints.enqueue(lock::OverlayHint {
        locked,
        reason: g
            .household
            .self_device
            .lock_reason
            .clone()
            .unwrap_or_default(),
        gen: g.overlay_hint_gen,
    });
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
