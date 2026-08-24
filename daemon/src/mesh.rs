//! Iroh mesh actor. Persistent bidi, newline JSON, outbox flush on reconnect.

use crate::proto::{decode_frame, encode_frame, PathKind, Wire, ALPN, MAX_FRAME};
use crate::store;
use anyhow::Context;
use iroh::endpoint::{presets, Connection, RecvStream, SendStream, TransportAddrUsage};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr};
use std::collections::{BTreeSet, HashMap, VecDeque};
use std::net::IpAddr;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::{mpsc, oneshot};
use tracing::{debug, info, warn};

pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const SEND_SYNC_TIMEOUT: Duration = Duration::from_secs(10);
pub const HEARTBEAT_EVERY: Duration = Duration::from_secs(10);
pub const PEER_DOWN_AFTER: Duration = Duration::from_secs(45);

/// Load `endpoint.key` or mint one and persist it (0o600) before the first bind.
pub fn load_or_create_key(path: &Path) -> anyhow::Result<SecretKey> {
    match read_key(path) {
        Ok(secret) => {
            store::set_mode_600(path).context("chmod endpoint.key")?;
            Ok(secret)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let secret = SecretKey::generate();
            match store::write_bytes_600_exclusive(path, &secret.to_bytes()) {
                Ok(()) => Ok(secret),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    read_key(path).context("read endpoint.key")
                }
                Err(e) => Err(e).context("persist endpoint.key"),
            }
        }
        Err(e) => Err(e).context("read endpoint.key"),
    }
}

fn read_key(path: &Path) -> std::io::Result<SecretKey> {
    let bytes = std::fs::read(path)?;
    let arr: [u8; 32] = bytes.as_slice().try_into().map_err(|_| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "endpoint.key must be 32 bytes",
        )
    })?;
    Ok(SecretKey::from_bytes(&arr))
}

#[derive(Clone)]
pub struct MeshHandle {
    tx: mpsc::Sender<MeshCmd>,
    id: EndpointId,
    endpoint: Endpoint,
}

pub enum MeshCmd {
    Send {
        to: EndpointId,
        msg: Wire,
    },
    SendSync {
        to: EndpointId,
        msg: Wire,
        ack: oneshot::Sender<anyhow::Result<()>>,
    },
    Broadcast {
        msg: Wire,
    },
    SetPeers {
        peers: BTreeSet<EndpointId>,
    },
    SetPairing {
        live: bool,
        code: Option<String>,
    },
    SendBytes {
        to: EndpointId,
        bytes: Vec<u8>,
        ack: Option<oneshot::Sender<anyhow::Result<()>>>,
    },
    DropPeer {
        to: EndpointId,
    },
    Shutdown,
}

#[derive(Debug, Clone)]
pub enum MeshEvent {
    Recv {
        from: EndpointId,
        msg: Wire,
        path: PathKind,
    },
    PathChanged {
        from: EndpointId,
        path: PathKind,
    },
    PeerDown {
        from: EndpointId,
    },
    IncomingUnknown {
        from: EndpointId,
        msg: Wire,
    },
    PairingRateLimited,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AcceptAction {
    AllowKnown,
    AllowUnknownPairAck,
    IgnoreTag,
    Close,
}

enum PeerCmd {
    Out {
        bytes: Vec<u8>,
        ack: Option<oneshot::Sender<anyhow::Result<()>>>,
    },
    Incoming(Connection),
    Drop,
    Shutdown,
}

struct Out {
    bytes: Vec<u8>,
    ack: Option<oneshot::Sender<anyhow::Result<()>>>,
}

enum SessionEnd {
    Shutdown,
    Drop,
    Error,
    Replaced(Connection),
}

struct FrameReader {
    recv: RecvStream,
    buf: Vec<u8>,
}

#[derive(Default)]
struct PairingGate {
    code: Option<String>,
    fails: u32,
}

impl MeshHandle {
    pub fn id(&self) -> EndpointId {
        self.id
    }

    pub fn id_hex(&self) -> String {
        self.id.to_string()
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.endpoint
    }

    pub async fn wait_online(&self) {
        self.endpoint.online().await;
    }

    pub async fn send(&self, to: EndpointId, msg: Wire) -> anyhow::Result<()> {
        self.tx
            .send(MeshCmd::Send { to, msg })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))
    }

    pub async fn send_sync(&self, to: EndpointId, msg: Wire) -> anyhow::Result<()> {
        let (ack, rx) = oneshot::channel();
        self.tx
            .send(MeshCmd::SendSync { to, msg, ack })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))?;
        match tokio::time::timeout(SEND_SYNC_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(anyhow::anyhow!("mesh actor dropped ack")),
            Err(_) => Err(anyhow::anyhow!("send timeout")),
        }
    }

    /// One-shot PairAck: succeeds only if the parent writes an accept frame.
    /// Deny/close without a reply is `pairing rejected` — not a successful join.
    pub async fn send_pair_ack(&self, to: EndpointId, msg: Wire) -> anyhow::Result<()> {
        let bytes = encode_frame(&msg)?;
        let ep = self.endpoint.clone();
        let work = async move {
            let conn = connect_peer(&ep, to).await?;
            let (mut send, recv) = conn
                .open_bi()
                .await
                .map_err(|e| anyhow::anyhow!("open_bi: {e}"))?;
            send.write_all(&bytes)
                .await
                .map_err(|e| anyhow::anyhow!("write: {e}"))?;
            let _ = send.finish();
            let mut reader = FrameReader::new(recv);
            let line = match reader.next().await {
                Ok(line) => line,
                Err(e) => {
                    conn.close(0u32.into(), b"pair");
                    anyhow::bail!("pairing rejected: {e:#}");
                }
            };
            conn.close(0u32.into(), b"pair");
            match line {
                Some(line) if decode_frame(&line).ok().flatten().is_some() => Ok(()),
                _ => anyhow::bail!("pairing rejected"),
            }
        };
        match tokio::time::timeout(SEND_SYNC_TIMEOUT, work).await {
            Ok(r) => r,
            Err(_) => Err(anyhow::anyhow!("send timeout")),
        }
    }

    pub async fn broadcast(&self, msg: Wire) -> anyhow::Result<()> {
        self.tx
            .send(MeshCmd::Broadcast { msg })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))
    }

    pub async fn set_peers(&self, peers: BTreeSet<EndpointId>) -> anyhow::Result<()> {
        self.tx
            .send(MeshCmd::SetPeers { peers })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))
    }

    pub async fn set_pairing(&self, live: bool, code: Option<String>) -> anyhow::Result<()> {
        self.tx
            .send(MeshCmd::SetPairing { live, code })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))
    }

    pub async fn shutdown(&self) {
        let _ = self.tx.send(MeshCmd::Shutdown).await;
        self.endpoint.close().await;
    }

    pub async fn send_bytes(&self, to: EndpointId, bytes: Vec<u8>) -> anyhow::Result<()> {
        let (ack, rx) = oneshot::channel();
        self.tx
            .send(MeshCmd::SendBytes {
                to,
                bytes,
                ack: Some(ack),
            })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))?;
        match tokio::time::timeout(SEND_SYNC_TIMEOUT, rx).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(anyhow::anyhow!("mesh actor dropped ack")),
            Err(_) => Err(anyhow::anyhow!("send timeout")),
        }
    }

    pub async fn drop_peer(&self, to: EndpointId) -> anyhow::Result<()> {
        self.tx
            .send(MeshCmd::DropPeer { to })
            .await
            .map_err(|_| anyhow::anyhow!("mesh actor gone"))
    }
}

pub async fn bind(secret: SecretKey) -> anyhow::Result<(MeshHandle, mpsc::Receiver<MeshEvent>)> {
    let endpoint = Endpoint::builder(presets::N0)
        .secret_key(secret)
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .map_err(|e| anyhow::anyhow!("bind iroh endpoint: {e}"))?;
    Ok(spawn_mesh(endpoint))
}

pub(crate) fn spawn_mesh(endpoint: Endpoint) -> (MeshHandle, mpsc::Receiver<MeshEvent>) {
    let id = endpoint.id();
    let (cmd_tx, cmd_rx) = mpsc::channel(128);
    let (ev_tx, ev_rx) = mpsc::channel(128);
    let (inc_tx, inc_rx) = mpsc::channel(32);
    let ep = endpoint.clone();
    tokio::spawn(async move {
        loop {
            match ep.accept().await {
                None => break,
                Some(incoming) => match incoming.await {
                    Ok(conn) => {
                        if inc_tx.send(conn).await.is_err() {
                            break;
                        }
                    }
                    Err(e) => debug!("accept handshake: {e}"),
                },
            }
        }
    });
    tokio::spawn(actor_loop(endpoint.clone(), cmd_rx, ev_tx, inc_rx));
    (
        MeshHandle {
            tx: cmd_tx,
            id,
            endpoint,
        },
        ev_rx,
    )
}

pub fn next_backoff(prev: Duration) -> Duration {
    if prev.is_zero() {
        Duration::from_secs(1)
    } else {
        prev.saturating_mul(2).min(Duration::from_secs(30))
    }
}

pub fn is_lan_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => v.is_private() || v.is_link_local(),
        IpAddr::V6(v) => v.is_unique_local() || v.is_unicast_link_local(),
    }
}

pub async fn path_kind(ep: &Endpoint, id: EndpointId) -> PathKind {
    let Some(info) = ep.remote_info(id).await else {
        return PathKind::Offline;
    };
    let mut saw_direct = false;
    let mut saw_relay = false;
    for addr in info.addrs() {
        if !matches!(addr.usage(), TransportAddrUsage::Active) {
            continue;
        }
        match addr.addr() {
            TransportAddr::Ip(sa) if is_lan_ip(sa.ip()) => return PathKind::Lan,
            TransportAddr::Ip(_) => saw_direct = true,
            TransportAddr::Relay(_) => saw_relay = true,
            _ => {}
        }
    }
    if saw_direct {
        PathKind::Direct
    } else if saw_relay {
        PathKind::Relay
    } else {
        PathKind::Offline
    }
}

pub fn accept_action(
    known: bool,
    pairing_code: Option<&str>,
    decoded: Option<&Wire>,
    pair_ack_fails: u32,
) -> AcceptAction {
    if known {
        return match decoded {
            None => AcceptAction::IgnoreTag,
            Some(_) => AcceptAction::AllowKnown,
        };
    }
    match decoded {
        Some(Wire::PairAck { code, .. }) => {
            if pair_ack_fails >= 5 {
                return AcceptAction::Close;
            }
            if pairing_code
                .map(|exp| crate::pairing::codes_match(exp, code))
                .unwrap_or(false)
            {
                AcceptAction::AllowUnknownPairAck
            } else {
                AcceptAction::Close
            }
        }
        _ => AcceptAction::Close,
    }
}

async fn actor_loop(
    endpoint: Endpoint,
    mut cmds: mpsc::Receiver<MeshCmd>,
    events: mpsc::Sender<MeshEvent>,
    mut incoming: mpsc::Receiver<Connection>,
) {
    let mut known: BTreeSet<EndpointId> = BTreeSet::new();
    let pairing = Arc::new(Mutex::new(PairingGate::default()));
    let mut peers: HashMap<EndpointId, mpsc::Sender<PeerCmd>> = HashMap::new();

    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                let Some(cmd) = cmd else { break; };
                match cmd {
                    MeshCmd::Shutdown => {
                        for tx in peers.values() {
                            let _ = tx.send(PeerCmd::Shutdown).await;
                        }
                        endpoint.close().await;
                        break;
                    }
                    MeshCmd::SetPeers { peers: next } => {
                        let stale: Vec<_> = peers.keys().copied().filter(|id| !next.contains(id)).collect();
                        for id in stale {
                            if let Some(tx) = peers.remove(&id) {
                                let _ = tx.send(PeerCmd::Shutdown).await;
                            }
                        }
                        known = next;
                        for id in &known {
                            ensure_peer(&mut peers, *id, &endpoint, &events);
                        }
                    }
                    MeshCmd::SetPairing { live, code } => {
                        let mut g = pairing.lock().expect("pairing gate");
                        g.fails = 0;
                        g.code = if live { code } else { None };
                    }
                    MeshCmd::Send { to, msg } => {
                        dispatch_out(&mut peers, &endpoint, &events, to, msg, None);
                    }
                    MeshCmd::SendSync { to, msg, ack } => {
                        dispatch_out(&mut peers, &endpoint, &events, to, msg, Some(ack));
                    }
                    MeshCmd::Broadcast { msg } => {
                        let ids: Vec<_> = known.iter().copied().collect();
                        for to in ids {
                            dispatch_out(&mut peers, &endpoint, &events, to, msg.clone(), None);
                        }
                    }
                    MeshCmd::SendBytes { to, bytes, ack } => {
                        let tx = ensure_peer(&mut peers, to, &endpoint, &events);
                        let _ = tx.send(PeerCmd::Out { bytes, ack }).await;
                    }
                    MeshCmd::DropPeer { to } => {
                        if let Some(tx) = peers.get(&to) {
                            let _ = tx.send(PeerCmd::Drop).await;
                        }
                    }
                }
            }
            conn = incoming.recv() => {
                let Some(conn) = conn else { break; };
                let from = conn.remote_id();
                if known.contains(&from) {
                    let tx = ensure_peer(&mut peers, from, &endpoint, &events);
                    let _ = tx.send(PeerCmd::Incoming(conn)).await;
                } else {
                    tokio::spawn(handle_unknown(conn, pairing.clone(), events.clone()));
                }
            }
        }
    }
}

fn dispatch_out(
    peers: &mut HashMap<EndpointId, mpsc::Sender<PeerCmd>>,
    endpoint: &Endpoint,
    events: &mpsc::Sender<MeshEvent>,
    to: EndpointId,
    msg: Wire,
    ack: Option<oneshot::Sender<anyhow::Result<()>>>,
) {
    let bytes = match encode_frame(&msg) {
        Ok(b) => b,
        Err(e) => {
            if let Some(ack) = ack {
                let _ = ack.send(Err(e));
            }
            return;
        }
    };
    let tx = ensure_peer(peers, to, endpoint, events);
    let send = tx.try_send(PeerCmd::Out { bytes, ack });
    if let Err(mpsc::error::TrySendError::Full(PeerCmd::Out { ack: Some(ack), .. })) = send {
        let _ = ack.send(Err(anyhow::anyhow!("peer queue full")));
    }
}

fn ensure_peer(
    peers: &mut HashMap<EndpointId, mpsc::Sender<PeerCmd>>,
    id: EndpointId,
    endpoint: &Endpoint,
    events: &mpsc::Sender<MeshEvent>,
) -> mpsc::Sender<PeerCmd> {
    if let Some(tx) = peers.get(&id) {
        return tx.clone();
    }
    let (tx, rx) = mpsc::channel(64);
    tokio::spawn(peer_loop(id, endpoint.clone(), rx, events.clone()));
    peers.insert(id, tx.clone());
    tx
}

async fn handle_unknown(
    conn: Connection,
    pairing: Arc<Mutex<PairingGate>>,
    events: mpsc::Sender<MeshEvent>,
) {
    let from = conn.remote_id();
    let Ok((mut send, recv)) = conn.accept_bi().await else {
        conn.close(0u32.into(), b"deny");
        return;
    };
    let mut reader = FrameReader::new(recv);
    let decoded = match reader.next().await {
        Ok(Some(line)) => match decode_frame(&line) {
            Ok(d) => d,
            Err(e) => {
                debug!(peer = %from, "bad unknown frame: {e:#}");
                conn.close(0u32.into(), b"deny");
                return;
            }
        },
        _ => {
            conn.close(0u32.into(), b"deny");
            return;
        }
    };
    let (action, exhausted) = {
        let mut g = pairing.lock().expect("pairing gate");
        let action = accept_action(false, g.code.as_deref(), decoded.as_ref(), g.fails);
        let mut exhausted = false;
        if action == AcceptAction::Close
            && matches!(decoded, Some(Wire::PairAck { .. }))
            && g.code.is_some()
        {
            g.fails = g.fails.saturating_add(1);
            if g.fails >= 5 {
                g.code = None;
                exhausted = true;
            }
        }
        (action, exhausted)
    };
    if exhausted {
        let _ = events.send(MeshEvent::PairingRateLimited).await;
    }
    match action {
        AcceptAction::AllowUnknownPairAck => {
            if let Some(msg) = decoded {
                let echoed = if let Ok(bytes) = encode_frame(&msg) {
                    if send.write_all(&bytes).await.is_ok() && send.finish().is_ok() {
                        let _ = send.stopped().await;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if echoed {
                    let _ = events.send(MeshEvent::IncomingUnknown { from, msg }).await;
                } else {
                    debug!(peer = %from, "pair ack echo failed");
                    conn.close(0u32.into(), b"deny");
                }
            }
        }
        AcceptAction::IgnoreTag => {
            info!(peer = %from, "unknown wire tag, ignoring");
        }
        AcceptAction::AllowKnown | AcceptAction::Close => {
            conn.close(0u32.into(), b"deny");
        }
    }
}

async fn peer_loop(
    id: EndpointId,
    endpoint: Endpoint,
    mut cmds: mpsc::Receiver<PeerCmd>,
    events: mpsc::Sender<MeshEvent>,
) {
    let mut backoff = Duration::from_secs(1);
    let mut last_fail: Option<Instant> = None;
    let mut last_seen = Instant::now();
    let mut down = false;
    let mut pending: VecDeque<Out> = VecDeque::new();
    let mut incoming: Option<Connection> = None;
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        if incoming.is_none() && pending.is_empty() {
            tokio::select! {
                cmd = cmds.recv() => {
                    if handle_peer_cmd(cmd, &mut pending, &mut incoming) {
                        return;
                    }
                }
                _ = tick.tick() => {
                    maybe_peer_down(id, &mut last_seen, &mut down, &events).await;
                }
            }
            continue;
        }

        if incoming.is_none() {
            if let Some(t) = last_fail {
                let wait = backoff.saturating_sub(t.elapsed());
                if !wait.is_zero() {
                    let sleep = tokio::time::sleep(wait);
                    tokio::pin!(sleep);
                    tokio::select! {
                        _ = &mut sleep => {}
                        cmd = cmds.recv() => {
                            if handle_peer_cmd(cmd, &mut pending, &mut incoming) {
                                return;
                            }
                            continue;
                        }
                        _ = tick.tick() => {
                            maybe_peer_down(id, &mut last_seen, &mut down, &events).await;
                            continue;
                        }
                    }
                }
            }
        }

        let (conn, initiator) = if let Some(c) = incoming.take() {
            let _ = last_fail.take();
            (c, false)
        } else {
            match connect_peer(&endpoint, id).await {
                Ok(c) => {
                    backoff = Duration::from_secs(1);
                    let _ = last_fail.take();
                    (c, true)
                }
                Err(e) => {
                    debug!(peer = %id, "connect: {e:#}");
                    last_fail = Some(Instant::now());
                    backoff = next_backoff(backoff);
                    continue;
                }
            }
        };

        last_seen = Instant::now();
        down = false;
        let path = path_kind(&endpoint, id).await;
        info!(peer = %id, path = ?path, "mesh connected");
        let _ = events.send(MeshEvent::PathChanged { from: id, path }).await;

        match run_session(
            &conn,
            initiator,
            SessionCtx {
                endpoint: &endpoint,
                id,
                pending: &mut pending,
                cmds: &mut cmds,
                events: &events,
                last_seen: &mut last_seen,
                down: &mut down,
            },
        )
        .await
        {
            SessionEnd::Shutdown => {
                conn.close(0u32.into(), b"bye");
                return;
            }
            SessionEnd::Drop => {
                conn.close(0u32.into(), b"drop");
                last_fail = Some(Instant::now());
                backoff = Duration::from_secs(1);
            }
            SessionEnd::Error => {
                conn.close(0u32.into(), b"err");
                last_fail = Some(Instant::now());
                backoff = next_backoff(backoff);
            }
            SessionEnd::Replaced(c) => {
                conn.close(0u32.into(), b"replaced");
                incoming = Some(c);
                last_fail = None;
                backoff = Duration::from_secs(1);
            }
        }
    }
}

fn handle_peer_cmd(
    cmd: Option<PeerCmd>,
    pending: &mut VecDeque<Out>,
    incoming: &mut Option<Connection>,
) -> bool {
    match cmd {
        None | Some(PeerCmd::Shutdown) => true,
        Some(PeerCmd::Drop) => {
            incoming.take();
            false
        }
        Some(PeerCmd::Incoming(c)) => {
            *incoming = Some(c);
            false
        }
        Some(PeerCmd::Out { bytes, ack }) => {
            pending.push_back(Out { bytes, ack });
            false
        }
    }
}

async fn maybe_peer_down(
    id: EndpointId,
    last_seen: &mut Instant,
    down: &mut bool,
    events: &mpsc::Sender<MeshEvent>,
) {
    if !*down && last_seen.elapsed() >= PEER_DOWN_AFTER {
        *down = true;
        let _ = events.send(MeshEvent::PeerDown { from: id }).await;
    }
}

async fn connect_peer(ep: &Endpoint, id: EndpointId) -> anyhow::Result<Connection> {
    let mut addr = EndpointAddr::new(id);
    if let Some(info) = ep.remote_info(id).await {
        addr = EndpointAddr::from_parts(id, info.into_addrs().map(|a| a.into_addr()));
        if addr.addrs.is_empty() {
            addr = EndpointAddr::new(id);
        }
    }
    match tokio::time::timeout(CONNECT_TIMEOUT, ep.connect(addr, ALPN)).await {
        Ok(Ok(conn)) => Ok(conn),
        Ok(Err(e)) => Err(anyhow::anyhow!("connect: {e}")),
        Err(_) => Err(anyhow::anyhow!("connect timeout")),
    }
}

struct SessionCtx<'a> {
    endpoint: &'a Endpoint,
    id: EndpointId,
    pending: &'a mut VecDeque<Out>,
    cmds: &'a mut mpsc::Receiver<PeerCmd>,
    events: &'a mpsc::Sender<MeshEvent>,
    last_seen: &'a mut Instant,
    down: &'a mut bool,
}

async fn first_out(ctx: &mut SessionCtx<'_>) -> Result<Out, SessionEnd> {
    if let Some(o) = ctx.pending.pop_front() {
        return Ok(o);
    }
    match ctx.cmds.recv().await {
        None | Some(PeerCmd::Shutdown) => Err(SessionEnd::Shutdown),
        Some(PeerCmd::Drop) => Err(SessionEnd::Drop),
        Some(PeerCmd::Incoming(c)) => Err(SessionEnd::Replaced(c)),
        Some(PeerCmd::Out { bytes, ack }) => Ok(Out { bytes, ack }),
    }
}

async fn run_session(conn: &Connection, initiator: bool, ctx: SessionCtx<'_>) -> SessionEnd {
    let SessionCtx {
        endpoint,
        id,
        pending,
        cmds,
        events,
        last_seen,
        down,
    } = ctx;
    let (mut send, recv) = if initiator {
        let first = match first_out(&mut SessionCtx {
            endpoint,
            id,
            pending,
            cmds,
            events,
            last_seen,
            down,
        })
        .await
        {
            Ok(o) => o,
            Err(end) => return end,
        };
        pending.push_front(first);
        let (mut send, recv) = match conn.open_bi().await {
            Ok(p) => p,
            Err(e) => {
                if let Some(first) = pending.pop_front() {
                    nack(first.ack, format!("open_bi: {e}"));
                }
                return SessionEnd::Error;
            }
        };
        if let Err(e) = write_all_pending(&mut send, pending).await {
            debug!(peer = %id, "write pending: {e:#}");
            return SessionEnd::Error;
        }
        (send, recv)
    } else {
        let (mut send, recv) = match conn.accept_bi().await {
            Ok(p) => p,
            Err(_) => return SessionEnd::Error,
        };
        if let Err(e) = write_all_pending(&mut send, pending).await {
            debug!(peer = %id, "write pending: {e:#}");
            return SessionEnd::Error;
        }
        (send, recv)
    };

    let mut reader = FrameReader::new(recv);
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            cmd = cmds.recv() => {
                match cmd {
                    None | Some(PeerCmd::Shutdown) => return SessionEnd::Shutdown,
                    Some(PeerCmd::Drop) => return SessionEnd::Drop,
                    Some(PeerCmd::Incoming(c)) => return SessionEnd::Replaced(c),
                    Some(PeerCmd::Out { bytes, ack }) => {
                        if let Err(e) = send.write_all(&bytes).await {
                            nack(ack, format!("write: {e}"));
                            return SessionEnd::Error;
                        }
                        if let Some(ack) = ack {
                            let _ = ack.send(Ok(()));
                        }
                    }
                }
            }
            frame = reader.next() => {
                match frame {
                    Ok(Some(line)) => match decode_frame(&line) {
                        Ok(None) => {
                            info!(peer = %id, "unknown wire tag, ignoring");
                        }
                        Ok(Some(msg)) => {
                            if matches!(msg, Wire::Hello { .. } | Wire::Heartbeat { .. }) {
                                *last_seen = Instant::now();
                                *down = false;
                            }
                            let path = path_kind(endpoint, id).await;
                            let _ = events
                                .send(MeshEvent::Recv { from: id, msg, path })
                                .await;
                        }
                        Err(e) => warn!(peer = %id, "bad frame: {e:#}"),
                    },
                    Ok(None) => match reopen_stream(conn, initiator, pending, &mut send).await {
                        Ok(recv) => reader = FrameReader::new(recv),
                        Err(_) => return SessionEnd::Error,
                    },
                    Err(_) => return SessionEnd::Error,
                }
            }
            _ = tick.tick() => {
                maybe_peer_down(id, last_seen, down, events).await;
            }
        }
    }
}

async fn write_all_pending(
    send: &mut SendStream,
    pending: &mut VecDeque<Out>,
) -> anyhow::Result<()> {
    while let Some(out) = pending.pop_front() {
        if let Err(e) = send.write_all(&out.bytes).await {
            nack(out.ack, format!("write: {e}"));
            return Err(anyhow::anyhow!("write: {e}"));
        }
        if let Some(ack) = out.ack {
            let _ = ack.send(Ok(()));
        }
    }
    Ok(())
}

async fn reopen_stream(
    conn: &Connection,
    initiator: bool,
    pending: &mut VecDeque<Out>,
    send: &mut SendStream,
) -> anyhow::Result<RecvStream> {
    if initiator {
        if pending.is_empty() {
            anyhow::bail!("half-close with empty queue");
        }
        let (mut new_send, recv) = conn
            .open_bi()
            .await
            .map_err(|e| anyhow::anyhow!("reopen open_bi: {e}"))?;
        write_all_pending(&mut new_send, pending).await?;
        *send = new_send;
        Ok(recv)
    } else {
        let (mut new_send, recv) = conn
            .accept_bi()
            .await
            .map_err(|e| anyhow::anyhow!("reopen accept_bi: {e}"))?;
        write_all_pending(&mut new_send, pending).await?;
        *send = new_send;
        Ok(recv)
    }
}

fn nack(ack: Option<oneshot::Sender<anyhow::Result<()>>>, err: String) {
    if let Some(ack) = ack {
        let _ = ack.send(Err(anyhow::anyhow!(err)));
    }
}

impl FrameReader {
    fn new(recv: RecvStream) -> Self {
        Self {
            recv,
            buf: Vec::new(),
        }
    }

    async fn next(&mut self) -> anyhow::Result<Option<Vec<u8>>> {
        loop {
            if let Some(pos) = self.buf.iter().position(|b| *b == b'\n') {
                let mut line: Vec<u8> = self.buf.drain(..=pos).collect();
                line.pop();
                if line.len() > MAX_FRAME {
                    anyhow::bail!("frame too large");
                }
                return Ok(Some(line));
            }
            if self.buf.len() > MAX_FRAME {
                anyhow::bail!("frame too large");
            }
            let mut tmp = [0u8; 1024];
            match self.recv.read(&mut tmp).await {
                Ok(Some(n)) => self.buf.extend_from_slice(&tmp[..n]),
                Ok(None) => {
                    if self.buf.is_empty() {
                        return Ok(None);
                    }
                    anyhow::bail!("incomplete frame");
                }
                Err(e) => return Err(anyhow::anyhow!("read: {e}")),
            }
        }
    }
}

#[cfg(test)]
pub(crate) async fn bind_memory_pair() -> (
    MeshHandle,
    mpsc::Receiver<MeshEvent>,
    MeshHandle,
    mpsc::Receiver<MeshEvent>,
) {
    use iroh::address_lookup::MemoryLookup;
    use iroh::RelayMode;
    let lookup = MemoryLookup::new();
    let a_ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .address_lookup(lookup.clone())
        .alpns(vec![ALPN.to_vec()])
        .secret_key(SecretKey::generate())
        .bind()
        .await
        .expect("bind a");
    let b_ep = Endpoint::builder(presets::Minimal)
        .relay_mode(RelayMode::Disabled)
        .address_lookup(lookup.clone())
        .alpns(vec![ALPN.to_vec()])
        .secret_key(SecretKey::generate())
        .bind()
        .await
        .expect("bind b");
    for _ in 0..50 {
        if !a_ep.addr().addrs.is_empty() && !b_ep.addr().addrs.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    lookup.add_endpoint_info(a_ep.addr());
    lookup.add_endpoint_info(b_ep.addr());
    let (a, a_ev) = spawn_mesh(a_ep);
    let (b, b_ev) = spawn_mesh(b_ep);
    (a, a_ev, b, b_ev)
}

#[cfg(test)]
pub(crate) async fn recv_until(
    ev: &mut mpsc::Receiver<MeshEvent>,
    pred: impl Fn(&MeshEvent) -> bool,
) -> MeshEvent {
    let deadline = tokio::time::sleep(Duration::from_secs(15));
    tokio::pin!(deadline);
    loop {
        tokio::select! {
            msg = ev.recv() => {
                let msg = msg.expect("event stream closed");
                if pred(&msg) {
                    return msg;
                }
            }
            _ = &mut deadline => panic!("timed out waiting for mesh event"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::{Device, Role, Telemetry};
    use crate::store;
    use iroh::address_lookup::MemoryLookup;
    use iroh::RelayMode;

    #[test]
    fn key_survives_crash_before_bind() {
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        let first = load_or_create_key(&path).unwrap();
        let bytes = first.to_bytes();
        // Crash-before-bind: file already on disk, next start must not mint another.
        let second = load_or_create_key(&path).unwrap();
        assert_eq!(bytes, second.to_bytes());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[cfg(unix)]
    fn endpoint_key_created_0o600() {
        use std::os::unix::fs::PermissionsExt;
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        load_or_create_key(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn exclusive_create_does_not_replace_winner() {
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        let first = load_or_create_key(&path).unwrap();
        let other = [9u8; 32];
        let err = store::write_bytes_600_exclusive(&path, &other).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        let second = load_or_create_key(&path).unwrap();
        assert_eq!(first.to_bytes(), second.to_bytes());
        assert_ne!(second.to_bytes(), other);
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn crash_before_dest_exists_may_mint() {
        let dir = store::test_dir();
        let path = dir.join("endpoint.key");
        // Leftover unique tmp, dest never linked — next start must still mint.
        std::fs::write(dir.join("endpoint.key.1.0.tmp"), [1u8; 32]).unwrap();
        assert!(!path.exists());
        let key = load_or_create_key(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), key.to_bytes());
        assert_eq!(std::fs::metadata(&path).unwrap().len(), 32);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backoff_doubles_and_caps() {
        let mut b = Duration::ZERO;
        b = next_backoff(b);
        assert_eq!(b, Duration::from_secs(1));
        b = next_backoff(b);
        assert_eq!(b, Duration::from_secs(2));
        b = next_backoff(b);
        assert_eq!(b, Duration::from_secs(4));
        for _ in 0..8 {
            b = next_backoff(b);
        }
        assert_eq!(b, Duration::from_secs(30));
    }

    #[test]
    fn accept_filter_known_and_pairing() {
        let hb = Wire::Heartbeat {
            telem: Telemetry::default(),
        };
        assert_eq!(
            accept_action(true, None, Some(&hb), 0),
            AcceptAction::AllowKnown
        );
        assert_eq!(
            accept_action(false, None, Some(&hb), 0),
            AcceptAction::Close
        );
        assert_eq!(accept_action(true, None, None, 0), AcceptAction::IgnoreTag);

        let ack = Wire::PairAck {
            code: "K7M-P2Q".into(),
            device: test_device("guest"),
        };
        assert_eq!(
            accept_action(false, Some("K7M-P2Q"), Some(&ack), 0),
            AcceptAction::AllowUnknownPairAck
        );
        assert_eq!(
            accept_action(false, Some("XXXXXX"), Some(&ack), 0),
            AcceptAction::Close
        );
        assert_eq!(
            accept_action(false, Some("K7M-P2Q"), Some(&ack), 5),
            AcceptAction::Close
        );
        assert_eq!(
            accept_action(false, None, Some(&ack), 0),
            AcceptAction::Close
        );
    }

    fn test_device(id: &str) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            hostname: id.into(),
            role: Role::Child,
            paired: false,
            online: true,
            place: "home".into(),
            app_class: None,
            app_title: None,
            minutes_today: 0,
            limit_minutes: 120,
            extra_minutes: 0,
            bedtime: "20:30".into(),
            wake: "07:00".into(),
            update_available: false,
            locked: false,
            endpoint_id: id.into(),
            path: PathKind::Lan,
            schedule: Default::default(),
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

    async fn bind_pair() -> (
        MeshHandle,
        mpsc::Receiver<MeshEvent>,
        MeshHandle,
        mpsc::Receiver<MeshEvent>,
    ) {
        let (a, a_ev, b, b_ev) = bind_memory_pair().await;
        let mut a_peers = BTreeSet::new();
        a_peers.insert(b.id());
        let mut b_peers = BTreeSet::new();
        b_peers.insert(a.id());
        a.set_peers(a_peers).await.unwrap();
        b.set_peers(b_peers).await.unwrap();
        (a, a_ev, b, b_ev)
    }

    fn hb(n: u32) -> Wire {
        Wire::Heartbeat {
            telem: Telemetry {
                minutes_today: n,
                ..Default::default()
            },
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn two_endpoints_framing() {
        let (a, mut _a_ev, b, mut b_ev) = bind_pair().await;
        a.send_sync(b.id(), hb(1)).await.expect("first frame");
        a.send_sync(b.id(), hb(2)).await.expect("second frame");
        let first = recv_until(&mut b_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 1)
        })
        .await;
        let MeshEvent::Recv { from, .. } = first else {
            panic!("expected recv");
        };
        assert_eq!(from, a.id());
        recv_until(&mut b_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 2)
        })
        .await;
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reconnect_after_drop() {
        let (a, mut _a_ev, b, mut b_ev) = bind_pair().await;
        a.send_sync(b.id(), hb(1)).await.expect("before drop");
        recv_until(&mut b_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 1)
        })
        .await;
        a.drop_peer(b.id()).await.unwrap();
        a.send_sync(b.id(), hb(2)).await.expect("after reconnect");
        recv_until(&mut b_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 2)
        })
        .await;
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn acceptor_drains_pending_send_sync() {
        let lookup = MemoryLookup::new();
        let a_ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .address_lookup(lookup.clone())
            .alpns(vec![ALPN.to_vec()])
            .secret_key(SecretKey::generate())
            .bind()
            .await
            .expect("bind a");
        let b_ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .address_lookup(lookup.clone())
            .alpns(vec![ALPN.to_vec()])
            .secret_key(SecretKey::generate())
            .bind()
            .await
            .expect("bind b");
        for _ in 0..50 {
            if !a_ep.addr().addrs.is_empty() && !b_ep.addr().addrs.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        lookup.add_endpoint_info(a_ep.addr());
        let (a, mut a_ev) = spawn_mesh(a_ep);
        let (b, mut b_ev) = spawn_mesh(b_ep);
        let mut a_peers = BTreeSet::new();
        a_peers.insert(b.id());
        a.set_peers(a_peers).await.unwrap();
        let mut b_peers = BTreeSet::new();
        b_peers.insert(a.id());
        b.set_peers(b_peers).await.unwrap();

        let a_send = a.clone();
        let b_id = b.id();
        let pending = tokio::spawn(async move { a_send.send_sync(b_id, hb(1)).await });
        tokio::time::sleep(Duration::from_millis(400)).await;

        lookup.add_endpoint_info(b.endpoint().addr());
        b.send_sync(a.id(), hb(2)).await.expect("b dials first");
        pending
            .await
            .expect("join")
            .expect("acceptor must ack queued SendSync");

        recv_until(&mut b_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 1)
        })
        .await;
        recv_until(&mut a_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 2)
        })
        .await;

        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn path_kind_from_remote_info() {
        let (a, mut a_ev, b, mut _b_ev) = bind_pair().await;
        a.send_sync(b.id(), hb(1)).await.expect("connect");
        recv_until(&mut a_ev, |e| {
            matches!(e, MeshEvent::PathChanged { from, path } if *from == b.id() && *path != PathKind::Offline)
        })
        .await;
        let kind = path_kind(a.endpoint(), b.id()).await;
        assert_ne!(kind, PathKind::Offline);
        assert!(matches!(kind, PathKind::Lan | PathKind::Direct));
        a.shutdown().await;
        b.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn accept_filters_pairing_and_unknown() {
        let lookup = MemoryLookup::new();
        let parent_ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .address_lookup(lookup.clone())
            .alpns(vec![ALPN.to_vec()])
            .secret_key(SecretKey::generate())
            .bind()
            .await
            .unwrap();
        let child_ep = Endpoint::builder(presets::Minimal)
            .relay_mode(RelayMode::Disabled)
            .address_lookup(lookup.clone())
            .alpns(vec![ALPN.to_vec()])
            .secret_key(SecretKey::generate())
            .bind()
            .await
            .unwrap();
        for _ in 0..50 {
            if !parent_ep.addr().addrs.is_empty() && !child_ep.addr().addrs.is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        lookup.add_endpoint_info(parent_ep.addr());
        lookup.add_endpoint_info(child_ep.addr());
        let (parent, mut parent_ev) = spawn_mesh(parent_ep);
        let (child, mut _child_ev) = spawn_mesh(child_ep);

        parent
            .set_pairing(true, Some("K7M-P2Q".into()))
            .await
            .unwrap();

        child
            .send_sync(
                parent.id(),
                Wire::PairAck {
                    code: "K7M-P2Q".into(),
                    device: test_device("guest"),
                },
            )
            .await
            .expect("pair ack write");
        recv_until(&mut parent_ev, |e| {
            matches!(
                e,
                MeshEvent::IncomingUnknown {
                    msg: Wire::PairAck { .. },
                    ..
                }
            )
        })
        .await;

        child
            .send_sync(parent.id(), hb(9))
            .await
            .expect("hello from unknown still writes");
        let stray = tokio::time::timeout(Duration::from_millis(400), parent_ev.recv()).await;
        if let Ok(Some(ev)) = stray {
            assert!(
                !matches!(ev, MeshEvent::Recv { .. }),
                "unknown Hello must not become Recv: {ev:?}"
            );
        }

        let mut known = BTreeSet::new();
        known.insert(child.id());
        parent.set_peers(known).await.unwrap();
        parent.set_pairing(false, None).await.unwrap();

        child
            .send_bytes(parent.id(), b"{\"kind\":\"not_a_real_kind\"}\n".to_vec())
            .await
            .expect("unknown tag write");
        child
            .send_sync(parent.id(), hb(3))
            .await
            .expect("after tag");
        recv_until(&mut parent_ev, |e| {
            matches!(e, MeshEvent::Recv { msg: Wire::Heartbeat { telem }, .. } if telem.minutes_today == 3)
        })
        .await;

        parent.shutdown().await;
        child.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn five_failed_pair_acks_cancel_pairing() {
        let (parent, mut parent_ev, child, mut _child_ev) = bind_memory_pair().await;
        parent
            .set_pairing(true, Some("K7M-P2Q".into()))
            .await
            .unwrap();
        for i in 0..5 {
            let code = format!("XXXXX{i}");
            child
                .send_sync(
                    parent.id(),
                    Wire::PairAck {
                        code,
                        device: test_device("guest"),
                    },
                )
                .await
                .expect("write failed ack");
            // Let the parent accept-filter count the miss before we tear down.
            tokio::time::sleep(Duration::from_millis(100)).await;
            // Reset reconnect backoff so the next unknown PairAck is not
            // stuck behind 1s/2s/4s… waits that exceed SendSync's 10s.
            let _ = child.drop_peer(parent.id()).await;
        }
        let deadline = tokio::time::sleep(Duration::from_secs(45));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                msg = parent_ev.recv() => {
                    if matches!(msg.expect("event stream closed"), MeshEvent::PairingRateLimited) {
                        break;
                    }
                }
                _ = &mut deadline => panic!("timed out waiting for PairingRateLimited"),
            }
        }

        child
            .send_sync(
                parent.id(),
                Wire::PairAck {
                    code: "K7M-P2Q".into(),
                    device: test_device("guest"),
                },
            )
            .await
            .expect("write matching after cancel");
        let stray = tokio::time::timeout(Duration::from_millis(400), parent_ev.recv()).await;
        if let Ok(Some(ev)) = stray {
            assert!(
                !matches!(
                    ev,
                    MeshEvent::IncomingUnknown {
                        msg: Wire::PairAck { .. },
                        ..
                    }
                ),
                "matching PairAck after 5 failures must not be accepted: {ev:?}"
            );
        }

        parent.shutdown().await;
        child.shutdown().await;
    }

    #[test]
    fn lan_ip_rfc1918_link_local_ula() {
        assert!(is_lan_ip("192.168.1.1".parse().unwrap()));
        assert!(is_lan_ip("10.0.0.1".parse().unwrap()));
        assert!(is_lan_ip("172.16.0.1".parse().unwrap()));
        assert!(is_lan_ip("169.254.1.1".parse().unwrap()));
        assert!(is_lan_ip("fd12:3456::1".parse().unwrap()));
        assert!(is_lan_ip("fe80::1".parse().unwrap()));
        assert!(!is_lan_ip("1.1.1.1".parse().unwrap()));
        assert!(!is_lan_ip("8.8.8.8".parse().unwrap()));
    }
}
