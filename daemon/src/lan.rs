//! Opportunistic UDP multicast pairing beacons. Ticket/QR is the real join path.

use crate::pairing;
use crate::proto::Wire;
use anyhow::Context;
use socket2::{Domain, Protocol, Socket, Type};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::time::Duration;
use tokio::net::UdpSocket;

pub const GROUP: Ipv4Addr = Ipv4Addr::new(239, 18, 42, 1);
pub const DEFAULT_PORT: u16 = 18442;
pub const LISTEN_FOR: Duration = Duration::from_secs(3);
pub const BEACON_EVERY: Duration = Duration::from_secs(1);
const MAX_OFFER: usize = 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PairOffer {
    pub code: String,
    pub ticket: String,
    pub endpoint_id: String,
    pub name: String,
}

pub fn enabled() -> bool {
    !matches!(std::env::var("HEARTH_LAN"), Ok(v) if v == "0")
}

pub fn port() -> u16 {
    std::env::var("HEARTH_LAN_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|p| *p != 0)
        .unwrap_or(DEFAULT_PORT)
}

fn bind_udp(port: u16) -> anyhow::Result<UdpSocket> {
    let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    sock.set_reuse_address(true)?;
    sock.set_nonblocking(true)?;
    sock.set_multicast_ttl_v4(1)?;
    sock.set_multicast_loop_v4(true)?;
    sock.bind(&SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port).into())?;
    let std: std::net::UdpSocket = sock.into();
    Ok(UdpSocket::from_std(std)?)
}

pub fn bind_sender(_port: u16) -> anyhow::Result<UdpSocket> {
    // Ephemeral source port so we do not share HEARTH_LAN_PORT with listeners
    // (SO_REUSEPORT would hash datagrams onto one of the bound sockets).
    bind_udp(0)
}

pub fn bind_listener(port: u16) -> anyhow::Result<UdpSocket> {
    let sock = bind_udp(port)?;
    sock.join_multicast_v4(GROUP, Ipv4Addr::UNSPECIFIED)
        .context("join multicast 239.18.42.1")?;
    Ok(sock)
}

pub async fn send_offer(sock: &UdpSocket, port: u16, offer: &Wire) -> anyhow::Result<()> {
    let bytes = serde_json::to_vec(offer)?;
    if bytes.len() > MAX_OFFER {
        anyhow::bail!("pair offer too large");
    }
    sock.send_to(&bytes, (GROUP, port)).await?;
    // Same-host join (tests / two daemons on one box) without relying on
    // multicast loopback routing.
    let _ = sock.send_to(&bytes, (Ipv4Addr::LOCALHOST, port)).await;
    Ok(())
}

pub async fn listen_on(port: u16, code: &str, wait: Duration) -> anyhow::Result<Option<PairOffer>> {
    let sock = bind_listener(port)?;
    let deadline = tokio::time::Instant::now() + wait;
    let mut buf = vec![0u8; 2048];
    loop {
        let left = deadline.saturating_duration_since(tokio::time::Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        match tokio::time::timeout(left, sock.recv_from(&mut buf)).await {
            Ok(Ok((n, _))) => {
                if let Some(found) = decode_offer(&buf[..n]) {
                    if pairing::codes_match(&found.code, code) {
                        return Ok(Some(found));
                    }
                }
            }
            Ok(Err(e)) => return Err(e.into()),
            Err(_) => return Ok(None),
        }
    }
}

/// Best-effort 3s LAN probe. `HEARTH_LAN=0` skips multicast (immediate miss).
pub async fn listen_for_code(code: &str) -> anyhow::Result<Option<PairOffer>> {
    if !enabled() {
        return Ok(None);
    }
    match listen_on(port(), code, LISTEN_FOR).await {
        Ok(v) => Ok(v),
        Err(e) => {
            tracing::debug!("lan listen: {e:#}");
            Ok(None)
        }
    }
}

fn decode_offer(bytes: &[u8]) -> Option<PairOffer> {
    let line = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    match serde_json::from_slice::<Wire>(line) {
        Ok(Wire::PairOffer {
            code,
            ticket,
            endpoint_id,
            name,
        }) => Some(PairOffer {
            code,
            ticket,
            endpoint_id,
            name,
        }),
        _ => None,
    }
}

#[cfg(test)]
pub(crate) static ENV_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[cfg(test)]
fn test_port() -> u16 {
    use std::sync::atomic::{AtomicU16, Ordering};
    static NEXT: AtomicU16 = AtomicU16::new(0);
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    21000 + (std::process::id() as u16 % 800) + n
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn offer(code: &str, id: &str) -> Wire {
        Wire::PairOffer {
            code: code.into(),
            ticket: pairing::ticket(id, code),
            endpoint_id: id.into(),
            name: "parent".into(),
        }
    }

    #[test]
    fn hearth_lan_zero_disables() {
        let _g = ENV_LOCK.blocking_lock();
        let prev_lan = std::env::var("HEARTH_LAN").ok();
        let prev_port = std::env::var("HEARTH_LAN_PORT").ok();
        std::env::set_var("HEARTH_LAN", "0");
        assert!(!enabled());
        std::env::set_var("HEARTH_LAN", "1");
        std::env::set_var("HEARTH_LAN_PORT", "18499");
        assert!(enabled());
        assert_eq!(port(), 18499);
        match prev_lan {
            Some(v) => std::env::set_var("HEARTH_LAN", v),
            None => std::env::remove_var("HEARTH_LAN"),
        }
        match prev_port {
            Some(v) => std::env::set_var("HEARTH_LAN_PORT", v),
            None => std::env::remove_var("HEARTH_LAN_PORT"),
        }
    }

    #[tokio::test]
    async fn reuseaddr_two_listeners() {
        let port = test_port();
        let a = bind_listener(port).expect("listener a");
        let b = bind_listener(port).expect("listener b");
        drop(a);
        drop(b);
    }

    #[tokio::test]
    async fn beacon_matches_code_on_loopback() {
        let port = test_port();
        let msg = offer("K7M-P2Q", "abcdeff012");
        let sender = tokio::spawn(async move {
            let sock = bind_sender(port).expect("sender");
            for _ in 0..8 {
                let _ = send_offer(&sock, port, &msg).await;
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
        let found = listen_on(port, "k7mp2q", Duration::from_secs(2))
            .await
            .expect("listen");
        assert!(
            found.is_some(),
            "loopback multicast should deliver PairOffer"
        );
        let found = found.unwrap();
        assert!(pairing::codes_match(&found.code, "K7M-P2Q"));
        assert_eq!(found.endpoint_id, "abcdeff012");
        assert_eq!(found.name, "parent");
        let _ = sender.await;
    }

    #[tokio::test]
    async fn listen_timeout_is_none() {
        let port = test_port();
        let found = listen_on(port, "XXXXXX", Duration::from_millis(200))
            .await
            .expect("listen");
        assert!(found.is_none());
    }

    #[tokio::test]
    async fn listen_for_code_skips_when_disabled() {
        let _g = ENV_LOCK.lock().await;
        let prev = std::env::var("HEARTH_LAN").ok();
        std::env::set_var("HEARTH_LAN", "0");
        let start = std::time::Instant::now();
        let found = listen_for_code("K7M-P2Q").await.unwrap();
        assert!(found.is_none());
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "HEARTH_LAN=0 must not wait 3s"
        );
        match prev {
            Some(v) => std::env::set_var("HEARTH_LAN", v),
            None => std::env::remove_var("HEARTH_LAN"),
        }
    }
}
