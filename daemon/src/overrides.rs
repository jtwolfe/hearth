//! Parent-minted override codes. Child stores hash only; redeem is local.

use crate::pairing;
use crate::proto::{Device, OverrideSpec};
use chrono::{DateTime, Duration, Utc};
use rand::Rng;
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub const DEFAULT_MINUTES: u32 = 30;
pub const DEFAULT_TTL_SECS: u64 = 86_400;
const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
const DOMAIN: &[u8] = b"hearth-override-v1";
const SEP: u8 = 0x1f;

pub struct Minted {
    pub code: String,
    pub spec: OverrideSpec,
}

pub fn normalize_code(code: &str) -> String {
    pairing::normalize_code(code)
}

pub fn display_code(code: &str) -> String {
    let n = normalize_code(code);
    if n.len() == 8 {
        format!("{}-{}", &n[..4], &n[4..])
    } else {
        n
    }
}

pub fn generate(
    child_endpoint_id: &str,
    minutes: u32,
    ttl_secs: u64,
    now: DateTime<Utc>,
) -> Minted {
    let minutes = if minutes == 0 {
        DEFAULT_MINUTES
    } else {
        minutes
    };
    let mut rng = rand::thread_rng();
    let mut chars = [0u8; 8];
    for slot in &mut chars {
        *slot = ALPHABET[rng.gen_range(0..ALPHABET.len())];
    }
    let normalized: String = chars.iter().map(|b| *b as char).collect();
    let mut nonce_bytes = [0u8; 16];
    rng.fill(&mut nonce_bytes);
    let nonce = hex_encode(&nonce_bytes);
    let child = child_endpoint_id.trim().to_ascii_lowercase();
    let hash = hex_encode(&hash_bytes(&child, &nonce, &normalized));
    let expires_at = (now + Duration::seconds(ttl_secs as i64)).to_rfc3339();
    let code = display_code(&normalized);
    Minted {
        spec: OverrideSpec {
            hash,
            nonce,
            expires_at,
            minutes,
            used: false,
            code: code.clone(),
            used_at: None,
            acked: false,
        },
        code,
    }
}

pub fn hash_bytes(child_endpoint_id: &str, nonce_hex: &str, code_normalized: &str) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(DOMAIN);
    h.update([SEP]);
    h.update(child_endpoint_id.as_bytes());
    h.update([SEP]);
    h.update(nonce_hex.as_bytes());
    h.update([SEP]);
    h.update(code_normalized.as_bytes());
    h.finalize().into()
}

pub fn hashes_eq(a: &[u8], b: &[u8]) -> bool {
    a.ct_eq(b).into()
}

fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0xf) as usize] as char);
    }
    s
}

fn hex_decode32(s: &str) -> Option<[u8; 32]> {
    if s.len() != 64 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = [0u8; 32];
    for i in 0..32 {
        out[i] = (nibble(bytes[i * 2])? << 4) | nibble(bytes[i * 2 + 1])?;
    }
    Some(out)
}

fn nibble(b: u8) -> Option<u8> {
    Some(match b {
        b'0'..=b'9' => b - b'0',
        b'a'..=b'f' => b - b'a' + 10,
        b'A'..=b'F' => b - b'A' + 10,
        _ => return None,
    })
}

fn verify(child_endpoint_id: &str, nonce_hex: &str, code: &str, stored_hash_hex: &str) -> bool {
    let expected = hash_bytes(
        &child_endpoint_id.trim().to_ascii_lowercase(),
        nonce_hex,
        &normalize_code(code),
    );
    match hex_decode32(stored_hash_hex) {
        Some(stored) => hashes_eq(&expected, &stored),
        None => {
            let _ = hashes_eq(&expected, &[0u8; 32]);
            false
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RedeemError {
    None,
    Used,
    Expired,
    Invalid,
}

impl RedeemError {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::None => "no override code",
            Self::Used => "already used",
            Self::Expired => "expired",
            Self::Invalid => "invalid code",
        }
    }
}

impl std::fmt::Display for RedeemError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::error::Error for RedeemError {}

fn is_expired(expires_at: &str, now: DateTime<Utc>) -> bool {
    DateTime::parse_from_rfc3339(expires_at)
        .map(|t| now >= t.with_timezone(&Utc))
        .unwrap_or(true)
}

/// Redeem on the child. Sets `used` and `override_until`. Never clears `parent_lock`.
pub fn redeem(device: &mut Device, code: &str, now: DateTime<Utc>) -> Result<(), RedeemError> {
    let spec = device.r#override.as_ref().ok_or(RedeemError::None)?;
    if spec.used {
        return Err(RedeemError::Used);
    }
    if is_expired(&spec.expires_at, now) {
        return Err(RedeemError::Expired);
    }
    let child_id = if device.endpoint_id.is_empty() {
        device.id.as_str()
    } else {
        device.endpoint_id.as_str()
    };
    let ok = verify(child_id, &spec.nonce, code, &spec.hash);
    if !ok {
        return Err(RedeemError::Invalid);
    }
    let minutes = if spec.minutes == 0 {
        DEFAULT_MINUTES
    } else {
        spec.minutes
    };
    let until = now + Duration::minutes(i64::from(minutes));
    if let Some(spec) = device.r#override.as_mut() {
        spec.used = true;
        spec.used_at = Some(now.to_rfc3339());
    }
    device.override_until = Some(until.to_rfc3339());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lock::{self, LockState};
    use crate::proto::{PathKind, Role, Schedule};

    fn child() -> Device {
        Device {
            id: "aabbccddeeff0011".into(),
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
            extra_minutes: 0,
            bedtime: "20:30".into(),
            wake: "07:00".into(),
            update_available: false,
            locked: true,
            endpoint_id: "aabbccddeeff0011".into(),
            path: PathKind::Lan,
            schedule: Schedule::from_v1(120, "20:30", "07:00"),
            schedule_revision: 0,
            parent_lock: true,
            r#override: None,
            override_until: None,
            date_key: String::new(),
            tz: String::new(),
            lock_reason: Some(lock::REASON_PARENT.into()),
            update_error: None,
            messages: Vec::new(),
        }
    }

    #[test]
    fn hash_bytes_match_domain_sep_layout() {
        let got = hash_bytes(
            "aabbccddeeff0011",
            "00112233445566778899aabbccddeeff",
            "R4K29NMP",
        );
        assert_eq!(
            hex_encode(&got),
            "eac0f275e7c1e2df41a76a4ffed429f705864bdeebe005025c066a158b321411"
        );
    }

    #[test]
    fn ct_eq_mismatch() {
        let a = hash_bytes(
            "aabbccddeeff0011",
            "00112233445566778899aabbccddeeff",
            "R4K29NMP",
        );
        let b = hash_bytes(
            "aabbccddeeff0011",
            "00112233445566778899aabbccddeeff",
            "AAAAAAAA",
        );
        assert!(hashes_eq(&a, &a));
        assert!(!hashes_eq(&a, &b));
        assert!(!verify(
            "aabbccddeeff0011",
            "00112233445566778899aabbccddeeff",
            "AAAAAAAA",
            &hex_encode(&a)
        ));
    }

    #[test]
    fn hash_is_bound_to_child_endpoint() {
        let nonce = "00112233445566778899aabbccddeeff";
        let a = hash_bytes("aaaa", nonce, "R4K29NMP");
        let b = hash_bytes("bbbb", nonce, "R4K29NMP");
        assert!(!hashes_eq(&a, &b));
    }

    #[test]
    fn redeem_does_not_clear_parent_lock() {
        let mut d = child();
        let minted = generate(&d.endpoint_id, 30, 86400, Utc::now());
        d.r#override = Some(minted.spec);
        redeem(&mut d, &minted.code, Utc::now()).unwrap();
        assert!(d.parent_lock, "redeem must not write parent_lock=false");
        assert!(d.r#override.as_ref().unwrap().used);
        assert!(d.override_until.is_some());
        let state = LockState {
            parent_lock: d.parent_lock,
            reasons: Vec::new(),
            override_until: lock::parse_override_until(d.override_until.as_deref()),
        };
        assert!(
            !lock::is_locked(&state),
            "override_until bypasses while parent_lock stays set"
        );
    }

    #[test]
    fn display_is_xxxx_xxxx() {
        assert_eq!(display_code("r4k29nmp"), "R4K2-9NMP");
        assert_eq!(normalize_code("R4K2-9NMP"), "R4K29NMP");
    }

    #[test]
    fn sibling_copy_does_not_redeem() {
        let mut d = child();
        let minted = generate("otherchildid0001", 30, 86400, Utc::now());
        d.r#override = Some(minted.spec.for_child());
        assert_eq!(
            redeem(&mut d, &minted.code, Utc::now()),
            Err(RedeemError::Invalid)
        );
        assert!(d.parent_lock);
        assert!(d.override_until.is_none());
    }
}
