//! `astryn --mcp`: the stdio side of agent access. An agent launches this as
//! its MCP server; it relays each JSON-RPC line to the running app over
//! loopback, one short connection per request, so it survives app restarts and
//! token changes. The token comes from the OS keychain at run time, so the
//! agent's config holds no secret.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};

use super::protocol::{error_response, initialize_result};
use super::TOKEN_ACCOUNT;
use crate::secrets::{KeyringSecretStore, SecretStore};

const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
const MAX_REPLY: u64 = 4 << 20;
const DOWN: &str = "Astryn is not running, or agent access is off (Settings → Agent access).";

enum Exchange {
    Reply(Option<String>),
    /// The app answered nothing: wrong token, or closed on us.
    Rejected,
    Unreachable,
}

fn exchange(port: u16, token: &str, line: &str, wants_reply: bool) -> Exchange {
    let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, port));
    let Ok(mut stream) = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT) else {
        return Exchange::Unreachable;
    };
    if stream
        .write_all(format!("{token}\n{line}\n").as_bytes())
        .is_err()
    {
        return Exchange::Rejected;
    }
    if !wants_reply {
        return Exchange::Reply(None);
    }
    let mut reply = String::new();
    match BufReader::new(Read::by_ref(&mut stream).take(MAX_REPLY)).read_line(&mut reply) {
        Ok(n) if n > 0 => Exchange::Reply(Some(reply.trim_end().to_string())),
        _ => Exchange::Rejected,
    }
}

fn read_token(store: &dyn SecretStore) -> Option<String> {
    store.get(TOKEN_ACCOUNT).ok().flatten()
}

/// The reply line for one request line, if it needs one.
fn forward(
    store: &dyn SecretStore,
    port: u16,
    token: &Mutex<Option<String>>,
    line: &str,
) -> Option<String> {
    let msg: Value = serde_json::from_str(line).ok()?;
    let id = msg.get("id").cloned();
    let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
    let fail = |text: &str| id.clone().map(|id| error_response(id, -32000, text));

    // Up to two tries: the second after re-reading a token that was replaced.
    for attempt in 0..2 {
        let current = {
            let mut cached = token.lock().unwrap_or_else(|e| e.into_inner());
            if attempt == 1 || cached.is_none() {
                *cached = read_token(store);
            }
            cached.clone()
        };
        let Some(current) = current else {
            return fail(
                "Agent access has not been set up. Turn it on in Astryn → Settings → Agent access.",
            );
        };
        match exchange(port, &current, line, id.is_some()) {
            Exchange::Reply(reply) => return reply,
            Exchange::Rejected => continue,
            Exchange::Unreachable => {
                // Stay connected for the handshake so the agent reports a clear
                // per-call error instead of a dead server.
                if method == "initialize" {
                    let params = msg.get("params");
                    return id.map(|id| json!({ "jsonrpc": "2.0", "id": id, "result": initialize_result(params) }).to_string());
                }
                return fail(DOWN);
            }
        }
    }
    fail("Astryn rejected the access token. Restart the agent, or turn agent access off and on.")
}

/// Run until stdin closes. Each request is handled on its own thread so a slow
/// sync doesn't hold up the others.
pub fn run(port: u16) {
    let store: Arc<dyn SecretStore> = Arc::new(KeyringSecretStore::new(crate::KEYCHAIN_SERVICE));
    let token = Arc::new(Mutex::new(None));
    let out = Arc::new(Mutex::new(std::io::stdout()));
    let mut workers = Vec::new();
    for line in std::io::stdin().lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let (store, token, out) = (store.clone(), token.clone(), out.clone());
        workers.push(std::thread::spawn(move || {
            if let Some(reply) = forward(store.as_ref(), port, &token, &line) {
                let mut out = out.lock().unwrap_or_else(|e| e.into_inner());
                let _ = writeln!(out, "{reply}");
                let _ = out.flush();
            }
        }));
    }
    for w in workers {
        let _ = w.join();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::fake::FakeSecretStore;
    use std::net::TcpListener;

    /// Answers `reply` to connections presenting `token`; drops the rest.
    fn fake_app(token: &'static str, reply: &'static str) -> u16 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                let mut lines = BufReader::new(stream.try_clone().unwrap());
                let mut given = String::new();
                lines.read_line(&mut given).unwrap();
                if given.trim() != token {
                    continue; // close without a reply
                }
                let mut request = String::new();
                lines.read_line(&mut request).unwrap();
                writeln!(stream, "{reply}").unwrap();
            }
        });
        port
    }

    fn store_with(token: &str) -> FakeSecretStore {
        let s = FakeSecretStore::default();
        s.set(TOKEN_ACCOUNT, token).unwrap();
        s
    }

    const LIST: &str = r#"{"jsonrpc":"2.0","id":1,"method":"tools/list"}"#;

    #[test]
    fn forwards_a_request_with_the_keychain_token() {
        let port = fake_app("tok", r#"{"id":1,"result":{}}"#);
        let reply = forward(&store_with("tok"), port, &Mutex::new(None), LIST);
        assert_eq!(reply.as_deref(), Some(r#"{"id":1,"result":{}}"#));
    }

    #[test]
    fn rereads_the_keychain_after_the_token_changes() {
        let port = fake_app("new", r#"{"id":1,"result":{}}"#);
        let stale = Mutex::new(Some("old".to_string()));
        let reply = forward(&store_with("new"), port, &stale, LIST);
        assert_eq!(reply.as_deref(), Some(r#"{"id":1,"result":{}}"#));
    }

    #[test]
    fn a_wrong_token_is_reported_not_retried_forever() {
        let port = fake_app("right", "{}");
        let reply = forward(&store_with("wrong"), port, &Mutex::new(None), LIST).unwrap();
        assert!(reply.contains("rejected"), "{reply}");
    }

    #[test]
    fn app_down_still_completes_the_handshake_then_errors_per_call() {
        let free = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        drop(free);
        let store = store_with("tok");
        let init = r#"{"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-06-18"}}"#;
        let reply = forward(&store, port, &Mutex::new(None), init).unwrap();
        assert!(reply.contains("serverInfo"), "{reply}");
        let reply = forward(&store, port, &Mutex::new(None), LIST).unwrap();
        assert!(reply.contains("not running"), "{reply}");
    }

    #[test]
    fn notifications_get_no_reply() {
        let note = r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#;
        let port = fake_app("tok", "{}");
        assert_eq!(
            forward(&store_with("tok"), port, &Mutex::new(None), note),
            None
        );
    }
}
