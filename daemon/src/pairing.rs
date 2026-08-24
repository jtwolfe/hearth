use anyhow::bail;
use rand::Rng;

const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

pub fn short_code() -> String {
    let mut rng = rand::thread_rng();
    let mut chars = [0u8; 6];
    for slot in &mut chars {
        *slot = ALPHABET[rng.gen_range(0..ALPHABET.len())];
    }
    format!(
        "{}{}{}-{}{}{}",
        chars[0] as char,
        chars[1] as char,
        chars[2] as char,
        chars[3] as char,
        chars[4] as char,
        chars[5] as char
    )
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

pub fn ticket(endpoint_id: &str, code: &str) -> String {
    format!(
        "hearth1:{endpoint_id}:{}",
        normalize_code(code).to_lowercase()
    )
}

pub fn parse_ticket(s: &str) -> anyhow::Result<(String, String)> {
    let s = s.trim();
    let Some(rest) = s.strip_prefix("hearth1:") else {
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

#[cfg(test)]
mod tests {
    use super::*;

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
    }
}
