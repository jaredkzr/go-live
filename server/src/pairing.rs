//! Pairing a phone: its token, the link Go Live opens to pair, and that link
//! as a QR code. The server keeps only a SHA-256 of each phone's token.

use std::io::Read;

use sha2::{Digest, Sha256};

use crate::spec;

/// Phone tokens start with this, so they can't be mistaken for the admin token.
pub const TOKEN_PREFIX: &str = spec::TOKEN_PREFIX;
const NAME_MAX: usize = spec::NAME_MAX;

/// `n` random bytes as hex.
pub fn random_hex(n: usize) -> std::io::Result<String> {
    let mut bytes = vec![0u8; n];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(hex(&bytes))
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A fresh phone token: the prefix and 192 random bits.
pub fn new_token() -> std::io::Result<String> {
    Ok(format!("{TOKEN_PREFIX}{}", random_hex(spec::TOKEN_HEX_DIGITS / 2)?))
}

/// What the database keeps instead of the token.
pub fn hash(token: &str) -> String {
    hex(&Sha256::digest(token.as_bytes()))
}

/// A phone's name, trimmed: 1 to 40 characters, no control characters.
pub fn clean_name(name: &str) -> Result<String, String> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > NAME_MAX || name.chars().any(char::is_control) {
        return Err(format!("a phone's name is 1 to {NAME_MAX} characters"));
    }
    Ok(name.to_owned())
}

/// Percent-encodes everything but RFC 3986's unreserved characters.
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// The link Go Live opens to pair: the server to send to, and who it is there.
pub fn pair_url(server: &str, id: i64, name: &str, token: &str) -> String {
    format!(
        "{}?v={}&url={}&id={id}&name={}&token={}",
        spec::PAIR_LINK,
        spec::PAIR_VERSION,
        encode(server.trim_end_matches('/')),
        encode(name),
        encode(token)
    )
}

/// `text` as a QR code, in SVG.
pub fn qr_svg(text: &str) -> Result<String, String> {
    let code = qrcode::QrCode::new(text.as_bytes()).map_err(|e| e.to_string())?;
    Ok(code
        .render::<qrcode::render::svg::Color>()
        .min_dimensions(240, 240)
        .quiet_zone(true)
        .dark_color(qrcode::render::svg::Color("#000000"))
        .light_color(qrcode::render::svg::Color("#ffffff"))
        .build())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_are_prefixed_and_hash_stably() {
        let t = new_token().unwrap();
        assert!(t.starts_with(TOKEN_PREFIX) && t.len() == TOKEN_PREFIX.len() + 48, "{t}");
        assert_ne!(t, new_token().unwrap());
        // SHA-256 of "abc".
        assert_eq!(hash("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn pair_urls_encode_their_parts() {
        let url = pair_url("https://host.ts.net/", 3, "Jo's Pixel 8", "glp_ab");
        assert_eq!(url, "golive://pair?v=1&url=https%3A%2F%2Fhost.ts.net&id=3&name=Jo%27s%20Pixel%208&token=glp_ab");
        assert!(qr_svg(&url).unwrap().starts_with("<?xml"));
    }

    #[test]
    fn names_are_checked() {
        assert_eq!(clean_name("  Pixel 8 ").unwrap(), "Pixel 8");
        assert!(clean_name("").is_err());
        assert!(clean_name("a\nb").is_err());
        assert!(clean_name(&"x".repeat(41)).is_err());
    }
}
