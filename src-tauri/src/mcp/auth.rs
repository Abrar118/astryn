//! Mutual challenge-response between the stdio shim and the app, so the access
//! token itself never crosses the socket: a program squatting on the port
//! learns nothing it can reuse, and the shim sends no request until the other
//! end has proved it knows the token.
//!
//! Per connection: server sends `ns`; client sends `nc proof("c", ns, nc)`;
//! server checks it and answers `proof("s", ns, nc)`; client checks that, then
//! sends the request.

use hmac::{Hmac, Mac};
use sha2::Sha256;

type Hm = Hmac<Sha256>;

pub const CLIENT: &str = "c";
pub const SERVER: &str = "s";

pub fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(s: &str) -> Option<Vec<u8>> {
    if !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok())
        .collect()
}

/// 16 random bytes as hex.
pub fn nonce() -> Option<String> {
    let mut buf = [0u8; 16];
    getrandom::fill(&mut buf).ok()?;
    Some(to_hex(&buf))
}

fn mac(token: &str, role: &str, ns: &str, nc: &str) -> Hm {
    let mut m = Hm::new_from_slice(token.as_bytes()).expect("HMAC takes any key length");
    m.update(format!("astryn-mcp-v1|{role}|{ns}|{nc}").as_bytes());
    m
}

pub fn proof(token: &str, role: &str, ns: &str, nc: &str) -> String {
    to_hex(&mac(token, role, ns, nc).finalize().into_bytes())
}

/// Constant-time check of a hex proof.
pub fn verify(token: &str, role: &str, ns: &str, nc: &str, given: &str) -> bool {
    from_hex(given).is_some_and(|b| mac(token, role, ns, nc).verify_slice(&b).is_ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_proof_verifies_only_for_its_token_role_and_nonces() {
        let p = proof("tok", CLIENT, "ns", "nc");
        assert!(verify("tok", CLIENT, "ns", "nc", &p));
        assert!(!verify("other", CLIENT, "ns", "nc", &p));
        assert!(!verify("tok", SERVER, "ns", "nc", &p)); // no reflecting one side's proof back
        assert!(!verify("tok", CLIENT, "ns2", "nc", &p));
        assert!(!verify("tok", CLIENT, "ns", "nc", "zz"));
        assert!(!verify("tok", CLIENT, "ns", "nc", ""));
    }

    #[test]
    fn the_proof_does_not_contain_the_token() {
        assert!(!proof("secret-token", CLIENT, "a", "b").contains("secret-token"));
    }
}
