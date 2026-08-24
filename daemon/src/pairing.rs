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
