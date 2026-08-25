use crate::mesh::MeshHandle;
use crate::proto::{Device, Pairing, Wire};
use anyhow::bail;
use iroh::EndpointId;
use rand::Rng;
use std::str::FromStr;

const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
pub const PAIRING_TTL_MINS: i64 = 10;
pub const LAN_MISS: &str = "not found on this LAN — paste the ticket or scan the QR";

pub enum JoinInput {
    Code(String),
    Ticket { endpoint_id: String, code: String },
}

#[derive(Debug, Clone)]
pub struct JoinResult {
    pub parent_id: String,
    pub code: String,
    pub ticket: String,
    pub parent_name: Option<String>,
}

pub fn short_code() -> String {
    let mut rng = rand::thread_rng();
    let mut chars = [0u8; 6];
    for slot in &mut chars {
        *slot = ALPHABET[rng.gen_range(0..ALPHABET.len())];
    }
    display_code(&chars.iter().map(|b| *b as char).collect::<String>())
}

pub fn normalize_code(code: &str) -> String {
    code.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .map(|c| c.to_ascii_uppercase())
        .collect()
}

pub fn codes_match(a: &str, b: &str) -> bool {
    normalize_code(a) == normalize_code(b)
}

pub fn display_code(code: &str) -> String {
    let n = normalize_code(code);
    if n.len() == 6 {
        format!("{}-{}", &n[..3], &n[3..])
    } else {
        n
    }
}

/// BIP39 24-word encoding of a 32-byte Iroh endpoint id. Empty if `id` is not 64 hex.
pub fn endpoint_words(id: &str) -> Vec<String> {
    let Some(bytes) = endpoint_bytes(id) else {
        return Vec::new();
    };
    match bip39::Mnemonic::from_entropy(&bytes) {
        Ok(m) => m.to_string().split_whitespace().map(|s| s.to_string()).collect(),
        Err(_) => Vec::new(),
    }
}

fn endpoint_bytes(id: &str) -> Option<[u8; 32]> {
    let s = id.trim();
    if s.len() != 64 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = u8::from_str_radix(&s[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Normalize pasted BIP39 (spaces, commas, numbered lists).
pub fn normalize_words(input: &str) -> String {
    let mut s = input.trim().to_string();
    if (s.starts_with('"') && s.ends_with('"')) || (s.starts_with('\'') && s.ends_with('\'')) {
        s = s[1..s.len() - 1].trim().to_string();
    }
    let mut words = Vec::new();
    for tok in s.split(|c: char| c.is_whitespace() || matches!(c, ',' | ';' | '|' | '/' | '\\')) {
        let t = tok.trim();
        if t.is_empty() {
            continue;
        }
        if t.chars().all(|c| c.is_ascii_digit() || c == '.' || c == ')') {
            continue;
        }
        let t = t
            .trim_start_matches(|c: char| c.is_ascii_digit())
            .trim_start_matches(['.', ')', ':', '-'])
            .trim();
        if t.is_empty() {
            continue;
        }
        if t.chars().all(|c| c.is_ascii_alphabetic()) {
            words.push(t.to_lowercase());
        }
    }
    words.join(" ")
}

/// Decode 24 BIP39 English words to a 64-char hex endpoint id.
pub fn words_to_endpoint_id(input: &str) -> anyhow::Result<String> {
    let phrase = normalize_words(input);
    let n = phrase.split_whitespace().count();
    if n != 24 {
        bail!("need 24 words, got {n}");
    }
    let m = bip39::Mnemonic::parse_normalized(&phrase)
        .map_err(|e| anyhow::anyhow!("invalid word list: {e}"))?;
    let ent = m.to_entropy();
    if ent.len() != 32 {
        bail!("word list must encode a 32-byte id");
    }
    Ok(bytes_to_hex(&ent))
}

/// Build a ticket from 24 words + the 6-character session code.
pub fn ticket_from_words(words: &str, code: &str) -> anyhow::Result<String> {
    let endpoint_id = words_to_endpoint_id(words)?;
    let code = normalize_code(code);
    if code.len() != 6 {
        bail!("session code must be 6 characters");
    }
    Ok(ticket(&endpoint_id, &code))
}

pub fn ticket(endpoint_id: &str, code: &str) -> String {
    format!(
        "hearth1:{endpoint_id}:{}",
        normalize_code(code).to_lowercase()
    )
}

fn ticket_body(s: &str) -> Option<&str> {
    let s = s.trim();
    if s.len() >= 8 && s[..8].eq_ignore_ascii_case("hearth1:") {
        Some(&s[8..])
    } else {
        None
    }
}

pub fn parse_ticket(s: &str) -> anyhow::Result<(String, String)> {
    let Some(rest) = ticket_body(s) else {
        bail!("ticket must start with hearth1:");
    };
    let Some((endpoint_id, code)) = rest.rsplit_once(':') else {
        bail!("malformed ticket");
    };
    if endpoint_id.is_empty() || code.is_empty() {
        bail!("malformed ticket");
    }
    Ok((endpoint_id.to_string(), normalize_code(code)))
}

pub fn parse_join(s: &str) -> anyhow::Result<JoinInput> {
    let s = s.trim();
    if s.is_empty() {
        bail!("code or ticket required");
    }
    if ticket_body(s).is_some() {
        let (endpoint_id, code) = parse_ticket(s)?;
        if code.len() != 6 {
            bail!("malformed ticket");
        }
        return Ok(JoinInput::Ticket { endpoint_id, code });
    }
    let code = normalize_code(s);
    if code.len() != 6 {
        bail!("need a 6-character session code, a hearth1: ticket, or 24 words plus --code");
    }
    Ok(JoinInput::Code(code))
}

pub fn qr_string(ticket: &str) -> String {
    match qrcode::QrCode::new(ticket.as_bytes()) {
        Ok(code) => code
            .render::<char>()
            .quiet_zone(false)
            .module_dimensions(1, 1)
            .build(),
        Err(_) => ticket.to_string(),
    }
}

/// `"1"`/`"0"` rows for the panel Grid (quiet zone included, like omarchy.wifiqr).
pub fn qr_rows(ticket: &str) -> Vec<String> {
    let Ok(code) = qrcode::QrCode::new(ticket.as_bytes()) else {
        return Vec::new();
    };
    let w = code.width();
    let colors = code.to_colors();
    const QZ: usize = 4;
    let dim = w + QZ * 2;
    let mut rows = vec!["0".repeat(dim); dim];
    for y in 0..w {
        let mut row = String::from("0").repeat(QZ);
        for x in 0..w {
            row.push(colors[y * w + x].select('1', '0'));
        }
        row.push_str(&"0".repeat(QZ));
        rows[y + QZ] = row;
    }
    rows
}

pub fn expires_at_rfc3339() -> String {
    (chrono::Utc::now() + chrono::Duration::minutes(PAIRING_TTL_MINS)).to_rfc3339()
}

pub fn mint(self_id: &str) -> Pairing {
    let code = short_code();
    let ticket = ticket(self_id, &code);
    Pairing {
        code,
        ticket,
        host_id: self_id.to_string(),
        guest_id: None,
        guest_endpoint: None,
        guest_name: None,
        guest_hostname: None,
        expires_at: expires_at_rfc3339(),
        qr: Vec::new(),
        words: Vec::new(),
    }
}

pub fn is_expired(p: &Pairing) -> bool {
    if p.expires_at.is_empty() {
        return true;
    }
    match chrono::DateTime::parse_from_rfc3339(&p.expires_at) {
        Ok(t) => t <= chrono::Utc::now(),
        Err(_) => true,
    }
}

pub fn with_qr(mut p: Pairing) -> Pairing {
    if p.qr.is_empty() && !p.ticket.is_empty() {
        p.qr = qr_rows(&p.ticket);
    }
    if p.words.is_empty() {
        p.words = endpoint_words(&p.host_id);
    }
    p
}

pub fn record_guest(
    p: &mut Pairing,
    from: &str,
    name: Option<String>,
    hostname: Option<String>,
) {
    p.guest_id = Some(from.to_string());
    p.guest_endpoint = Some(from.to_string());
    if let Some(n) = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
        p.guest_name = Some(n);
    }
    if let Some(h) = hostname
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    {
        p.guest_hostname = Some(h);
    }
}

/// First guest wins. Returns false when a *different* endpoint already occupies guest_*.
pub fn record_guest_if_vacant(
    p: &mut Pairing,
    from: &str,
    name: Option<String>,
    hostname: Option<String>,
) -> bool {
    if let Some(existing) = p.guest_id.as_deref().or(p.guest_endpoint.as_deref()) {
        if existing != from {
            return false;
        }
        if p.guest_name.as_deref().unwrap_or("").trim().is_empty() {
            if let Some(n) = name.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) {
                p.guest_name = Some(n);
            }
        }
        if p.guest_hostname.as_deref().unwrap_or("").trim().is_empty() {
            if let Some(h) = hostname
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
            {
                p.guest_hostname = Some(h);
            }
        }
        return true;
    }
    record_guest(p, from, name, hostname);
    true
}

pub fn short_id(id: &str) -> String {
    id.chars().take(8).collect()
}

pub fn guest_label(p: &Pairing) -> String {
    if let Some(n) = p
        .guest_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return n.to_string();
    }
    short_id(
        p.guest_id
            .as_deref()
            .or(p.guest_endpoint.as_deref())
            .unwrap_or(""),
    )
}

pub fn last4(code: &str) -> String {
    let n = normalize_code(code);
    n.chars()
        .rev()
        .take(4)
        .collect::<String>()
        .chars()
        .rev()
        .collect()
}

/// Production join: LAN probe for a 6-char code, Iroh `send_sync` for a ticket.
pub async fn join_parent(
    mesh: &MeshHandle,
    self_device: Device,
    input: &str,
) -> anyhow::Result<JoinResult> {
    match parse_join(input)? {
        JoinInput::Ticket { endpoint_id, code } => {
            let to = EndpointId::from_str(&endpoint_id)
                .map_err(|_| anyhow::anyhow!("malformed ticket"))?;
            mesh.send_pair_ack(
                to,
                Wire::PairAck {
                    code: code.clone(),
                    device: self_device,
                },
            )
            .await?;
            Ok(JoinResult {
                ticket: ticket(&endpoint_id, &code),
                parent_id: endpoint_id,
                code,
                parent_name: None,
            })
        }
        JoinInput::Code(code) => {
            let Some(offer) = crate::lan::listen_for_code(&code).await? else {
                bail!(LAN_MISS);
            };
            if !codes_match(&code, &offer.code) {
                bail!(LAN_MISS);
            }
            let to =
                EndpointId::from_str(&offer.endpoint_id).map_err(|_| anyhow::anyhow!(LAN_MISS))?;
            mesh.send_pair_ack(
                to,
                Wire::PairAck {
                    code: code.clone(),
                    device: self_device,
                },
            )
            .await?;
            let ticket = if offer.ticket.is_empty() {
                ticket(&offer.endpoint_id, &offer.code)
            } else {
                offer.ticket
            };
            Ok(JoinResult {
                parent_id: offer.endpoint_id,
                code,
                ticket,
                parent_name: if offer.name.trim().is_empty() {
                    None
                } else {
                    Some(offer.name)
                },
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::{self, MeshEvent};
    use crate::proto::{PathKind, Role};
    use crate::store::{self, Household};
    use std::time::Duration;

    #[test]
    fn codes_match_ignores_dashes_and_case() {
        assert!(codes_match("K7M-P2Q", "k7mp2q"));
        assert!(codes_match("K7MP2Q", "k7m-p2q"));
        assert!(codes_match("k7m-p2q", "K7M-P2Q"));
        assert!(!codes_match("K7M-P2Q", "K7M-P2R"));
        assert!(!codes_match("K7M-P2Q", "K7MP2"));
    }

    #[test]
    fn ticket_parse_roundtrip() {
        let t = ticket("abcdeff012", "K7M-P2Q");
        assert_eq!(t, "hearth1:abcdeff012:k7mp2q");
        let (id, code) = parse_ticket(&t).unwrap();
        assert_eq!(id, "abcdeff012");
        assert_eq!(code, "K7MP2Q");
        assert!(codes_match(&code, "k7m-p2q"));
        assert!(parse_ticket("K7M-P2Q").is_err());
        assert!(parse_ticket("hearth1:only-one-part").is_err());
        assert!(parse_ticket("hearth1::k7mp2q").is_err());
        let (id, code) = parse_ticket("HEARTH1:abcdeff012:k7mp2q").unwrap();
        assert_eq!(id, "abcdeff012");
        assert_eq!(code, "K7MP2Q");
        match parse_join("HEARTH1:abcdeff012:K7M-P2Q").unwrap() {
            JoinInput::Ticket { endpoint_id, code } => {
                assert_eq!(endpoint_id, "abcdeff012");
                assert_eq!(code, "K7MP2Q");
            }
            JoinInput::Code(_) => panic!("uppercase prefix must still be a ticket"),
        }
    }

    #[test]
    fn parse_join_accepts_code_or_ticket() {
        match parse_join("K7M-P2Q").unwrap() {
            JoinInput::Code(c) => assert_eq!(c, "K7MP2Q"),
            JoinInput::Ticket { .. } => panic!("code must not parse as ticket"),
        }
        match parse_join("hearth1:abcdeff012:k7mp2q").unwrap() {
            JoinInput::Ticket { endpoint_id, code } => {
                assert_eq!(endpoint_id, "abcdeff012");
                assert_eq!(code, "K7MP2Q");
            }
            JoinInput::Code(_) => panic!("ticket must not parse as code"),
        }
        assert!(parse_join("").is_err());
        assert!(parse_join("short").is_err());
    }

    #[test]
    fn words_roundtrip_32_byte_endpoint() {
        let id = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let words = endpoint_words(id);
        assert_eq!(words.len(), 24);
        let back = words_to_endpoint_id(&words.join(" ")).unwrap();
        assert_eq!(back, id);
        let numbered = words
            .iter()
            .enumerate()
            .map(|(i, w)| format!("{}. {w}", i + 1))
            .collect::<Vec<_>>()
            .join("\n");
        assert_eq!(words_to_endpoint_id(&numbered).unwrap(), id);
        let t = ticket_from_words(&words.join(" "), "8P4-H7V").unwrap();
        assert_eq!(t, ticket(id, "8P4-H7V"));
        assert!(endpoint_words("abcdeff012").is_empty());
        assert!(words_to_endpoint_id("not enough words").is_err());
    }

    #[test]
    fn qr_rows_are_one_zero_square() {
        let t = ticket("abcdeff012", "K7M-P2Q");
        let rows = qr_rows(&t);
        assert!(!rows.is_empty());
        let w = rows[0].len();
        assert_eq!(rows.len(), w);
        for row in &rows {
            assert_eq!(row.len(), w);
            assert!(row.chars().all(|c| c == '1' || c == '0'));
        }
        assert!(rows.iter().any(|r| r.contains('1')));
    }

    #[test]
    fn guest_label_falls_back_to_short_id() {
        let mut p = mint("abcdef0123456789");
        assert_eq!(guest_label(&p), "");
        record_guest(&mut p, "abcdef0123456789deadbeef", None, None);
        assert_eq!(guest_label(&p), "abcdef01");
        record_guest(
            &mut p,
            "abcdef0123456789deadbeef",
            Some("Child A".into()),
            Some("kid-omarchy".into()),
        );
        assert_eq!(guest_label(&p), "Child A");
    }

    #[test]
    fn first_guest_wins() {
        let mut p = mint("parent");
        assert!(record_guest_if_vacant(
            &mut p,
            "child-a",
            Some("Child A".into()),
            Some("kid-omarchy".into()),
        ));
        assert_eq!(p.guest_id.as_deref(), Some("child-a"));
        assert!(!record_guest_if_vacant(
            &mut p,
            "child-b",
            Some("Child B".into()),
            None,
        ));
        assert_eq!(p.guest_id.as_deref(), Some("child-a"));
        assert_eq!(p.guest_name.as_deref(), Some("Child A"));
        assert_eq!(p.guest_hostname.as_deref(), Some("kid-omarchy"));
        assert!(record_guest_if_vacant(&mut p, "child-a", None, None));
        assert_eq!(p.guest_name.as_deref(), Some("Child A"));
    }

    #[test]
    fn expired_empty_or_past() {
        let mut p = mint("abc");
        assert!(!is_expired(&p));
        p.expires_at.clear();
        assert!(is_expired(&p));
        p.expires_at = (chrono::Utc::now() - chrono::Duration::minutes(1)).to_rfc3339();
        assert!(is_expired(&p));
    }

    #[test]
    fn persist_pairing_omits_qr() {
        let dir = store::test_dir();
        let path = dir.join("household.json");
        let mut h = Household::new(Role::Parent, "p".into());
        h.self_device.endpoint_id = "abcdeff012".into();
        h.self_device.id = "abcdeff012".into();
        let mut p = mint(&h.self_device.endpoint_id);
        p.qr = qr_rows(&p.ticket);
        assert!(!p.qr.is_empty());
        h.pairing = Some(p);
        store::save(&path, &h).unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("\"qr\""), "qr must not be persisted: {raw}");
        assert!(!raw.contains("\"words\""), "words must not be persisted: {raw}");
        let loaded = store::load(&path).unwrap();
        let stored = loaded.pairing.as_ref().unwrap();
        assert!(stored.qr.is_empty());
        assert!(stored.words.is_empty());
        assert!(!stored.code.is_empty());
        let st = loaded.status(true);
        let shown = st.pairing.unwrap();
        assert!(!shown.qr.is_empty());
        assert!(shown.qr[0].chars().all(|c| c == '1' || c == '0'));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn trust_does_not_require_name() {
        let mut h = Household::new(Role::Parent, "p".into());
        let mut p = mint("parentid");
        record_guest(&mut p, "childid01deadbeef", None, None);
        h.pairing = Some(p);
        let peer = h.trust_pairing(None).unwrap();
        assert_eq!(peer.id, "childid01deadbeef");
        assert_eq!(peer.name, "childid0");
        assert!(matches!(peer.role, Role::Child));
        assert!(peer.paired);
        assert!(h.pairing.is_none());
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ticket_join_uses_send_sync() {
        let (parent, mut parent_ev, child, mut _child_ev) = mesh::bind_memory_pair().await;
        parent
            .set_pairing(true, Some("K7M-P2Q".into()))
            .await
            .unwrap();
        let ticket = ticket(&parent.id_hex(), "K7M-P2Q");
        let join = join_parent(&child, test_device("guest"), &ticket)
            .await
            .expect("ticket join");
        assert_eq!(join.parent_id, parent.id_hex());
        mesh::recv_until(&mut parent_ev, |e| {
            matches!(
                e,
                MeshEvent::IncomingUnknown {
                    msg: Wire::PairAck { .. },
                    ..
                }
            )
        })
        .await;
        parent.shutdown().await;
        child.shutdown().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn lan_code_join_then_pair_ack() {
        let _g = crate::lan::ENV_LOCK.lock().await;
        let port = 22000 + (std::process::id() as u16 % 700);
        let prev_lan = std::env::var("HEARTH_LAN").ok();
        let prev_port = std::env::var("HEARTH_LAN_PORT").ok();
        std::env::set_var("HEARTH_LAN", "1");
        std::env::set_var("HEARTH_LAN_PORT", port.to_string());

        let (parent, mut parent_ev, child, mut _child_ev) = mesh::bind_memory_pair().await;
        parent
            .set_pairing(true, Some("K7M-P2Q".into()))
            .await
            .unwrap();
        let offer = Wire::PairOffer {
            code: "K7M-P2Q".into(),
            ticket: ticket(&parent.id_hex(), "K7M-P2Q"),
            endpoint_id: parent.id_hex(),
            name: "Nest".into(),
        };
        let beacon = tokio::spawn(async move {
            let sock = crate::lan::bind_sender(port).expect("beacon");
            for _ in 0..20 {
                let _ = crate::lan::send_offer(&sock, port, &offer).await;
                tokio::time::sleep(Duration::from_millis(150)).await;
            }
        });

        let join = join_parent(&child, test_device("guest"), "K7M-P2Q")
            .await
            .expect("lan join");
        assert_eq!(join.parent_id, parent.id_hex());
        assert_eq!(join.parent_name.as_deref(), Some("Nest"));
        mesh::recv_until(&mut parent_ev, |e| {
            matches!(
                e,
                MeshEvent::IncomingUnknown {
                    msg: Wire::PairAck { .. },
                    ..
                }
            )
        })
        .await;

        let _ = beacon.await;
        parent.shutdown().await;
        child.shutdown().await;
        match prev_lan {
            Some(v) => std::env::set_var("HEARTH_LAN", v),
            None => std::env::remove_var("HEARTH_LAN"),
        }
        match prev_port {
            Some(v) => std::env::set_var("HEARTH_LAN_PORT", v),
            None => std::env::remove_var("HEARTH_LAN_PORT"),
        }
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn ticket_join_rejected_when_parent_not_pairing() {
        let (parent, mut _parent_ev, child, mut _child_ev) = mesh::bind_memory_pair().await;
        let ticket = ticket(&parent.id_hex(), "K7M-P2Q");
        let err = join_parent(&child, test_device("guest"), &ticket)
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("pairing rejected"),
            "deny must not look like a successful join: {err}"
        );
        parent.shutdown().await;
        child.shutdown().await;
    }

    #[tokio::test]
    async fn code_join_miss_when_lan_disabled() {
        let _g = crate::lan::ENV_LOCK.lock().await;
        let prev = std::env::var("HEARTH_LAN").ok();
        std::env::set_var("HEARTH_LAN", "0");
        let (child, _ev, other, _oev) = mesh::bind_memory_pair().await;
        let err = join_parent(&child, test_device("guest"), "K7M-P2Q")
            .await
            .unwrap_err();
        assert_eq!(err.to_string(), LAN_MISS);
        child.shutdown().await;
        other.shutdown().await;
        match prev {
            Some(v) => std::env::set_var("HEARTH_LAN", v),
            None => std::env::remove_var("HEARTH_LAN"),
        }
    }
}
