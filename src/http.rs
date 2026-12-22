use crate::session_registry::Activity;
use crate::{events::Events, launch, State};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    env,
    io::{self, Read},
    sync::Arc,
    thread,
};
use tiny_http::{Header, Method, Response, Server, StatusCode};

fn equal(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |x, (a, b)| x | (a ^ b)) == 0
}
fn response(status: u16, body: String) -> Response<std::io::Cursor<Vec<u8>>> {
    let mut r = Response::from_string(body).with_status_code(StatusCode(status));
    r.add_header(Header::from_bytes("Content-Type", "application/json").unwrap());
    r
}

fn pause_for_exit(sessions: &crate::session_registry::Sessions, events: &Events) -> rusqlite::Result<usize> {
    let mut rows = sessions.lock().unwrap();
    rows.pause_for_exit()?;
    let mut turns = std::collections::HashSet::new();
    for row in rows.values() {
        let current = row["turn_id"].as_str().map(|id| (id, row));
        let history = row["previous_turns"].as_object().into_iter().flatten()
            .map(|(id, turn)| (id.as_str(), turn));
        for (id, turn) in current.into_iter().chain(history) {
            if matches!(turn["status"].as_str(), Some("running" | "cancelling" | "completion_pending" | "recovering")) {
                turns.insert(id.to_owned());
            }
        }
    }
    // Publication takes the events lock before the registry. Never nest in reverse.
    drop(rows);
    events.include_pending_notices(&mut turns);
    Ok(turns.len())
}

fn start_local_reader(
    clients: crate::local::Pool,
    sessions: crate::session_registry::Sessions,
    events: Arc<Events>,
    mcp_token: &str,
) -> io::Result<()> {
    let port = env::var_os("SESSION_SCHEDULER_LOCAL_READ_PORT");
    let token = env::var_os("SESSION_SCHEDULER_LOCAL_READ_TOKEN");
    if port.is_none() && token.is_none() {
        return Ok(());
    }
    let port = port
        .and_then(|s| s.to_str()?.parse::<u16>().ok())
        .filter(|port| *port != 0)
        .ok_or_else(|| io::Error::other("invalid local reader port"))?;
    let token = token
        .and_then(|s| s.into_string().ok())
        .filter(|s| !s.is_empty() && s != mcp_token && s.bytes().all(|b| b.is_ascii_graphic()))
        .ok_or_else(|| io::Error::other("local reader requires a separate credential"))?;
    let server = Server::http(("127.0.0.1", port)).map_err(io::Error::other)?;
    let expected = format!("Bearer {token}");
    thread::spawn(move || {
        for request in server.incoming_requests() {
            let authorized = request.headers().iter().any(|h| {
                h.field.equiv("Authorization") && equal(h.value.as_bytes(), expected.as_bytes())
            });
            let reply = if !authorized {
                response(401, String::new())
            } else if request.headers().iter().any(|h| h.field.equiv("Origin")) {
                response(403, String::new())
            } else if request.url() == "/quit" && request.method() == &Method::Post {
                match pause_for_exit(&sessions, &events) {
                    Ok(remaining) => response(200, json!({"remaining":remaining}).to_string()),
                    Err(_) => response(503, String::new()),
                }
            } else if request.url() != "/sessions" {
                response(404, String::new())
            } else if request.method() != &Method::Get {
                response(405, String::new())
            } else {
                let revoked = crate::access::policy()["revoked"] == true;
                let records = sessions.lock().unwrap();
                let rows: Vec<_> = records
                    .values()
                    .map(|s| {
                        let mut row=json!({
                            "session_id": s["session_id"], "turn_id": s["turn_id"],
                            "workspace": s["workspace"], "agent": s["agent"],
                            "status": s["status"], "stop_reason": s["stop_reason"],
                            "archived": s["archived"] == true,
                            "created_at": s["created_at"],
                        });
                        let count = crate::queue::waiting(s).len();
                        if records.exiting() {
                            row["queue_pause"] = json!("app_exiting");
                        } else if revoked {
                            row["queue_pause"] = json!("access_revoked");
                        } else if s["queue_pause"].is_string() {
                            row["queue_pause"] = s["queue_pause"].clone();
                        }
                        if count > 0 { row["queued_count"] = json!(count); }
                        if crate::access::managed(){
                            row["messages"]=s["messages"].as_array().cloned().map(Value::Array).unwrap_or_else(||Value::Array(s["history"].as_array().into_iter().flatten().map(|m|json!({"author":if m["role"]=="agent" {"Agent"}else{"User"},"text":m["text"]})).collect()));
                            row["permission_pending"]=json!(crate::approvals::waiting(s));
                            row["unavailable_reason"]=s["unavailable_reason"].clone();
                            for key in ["question","capabilities"]{if s[key].is_object(){row[key]=s[key].clone();}}
                            crate::local::refresh(&clients, &mut row);
                        }
                        row
                    })
                    .collect();
                drop(records);
                let mut snapshot = json!({"sessions":rows});
                if let Some(at) = sessions.last_activity(Activity::Read) {
                    snapshot["last_read_at"] = json!(at);
                }
                if let Some(at) = sessions.last_activity(Activity::Subscription) {
                    snapshot["last_subscription_at"] = json!(at);
                }
                if crate::access::managed() {
                    snapshot["access"] = crate::access::snapshot();
                    let (confirmed, receipt) = events.confirmations();
                    if let Some(id) = confirmed {
                        snapshot["confirmed_event"] = json!(id);
                    }
                    if let Some(receipt) = receipt {
                        snapshot["receipt"] = json!(receipt);
                    }
                }
                if let Some(status) = *events.last_delivery.lock().unwrap() {
                    snapshot["delivery"] = json!(status);
                }
                response(200, snapshot.to_string())
                    .with_header(Header::from_bytes("Cache-Control", "no-store").unwrap())
            };
            let _ = request.respond(reply);
        }
    });
    Ok(())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeGrant {
    grant: String,
}

pub fn serve() -> io::Result<()> {
    let port: u16 = env::var("SESSION_SCHEDULER_HTTP_PORT")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|p| *p != 0)
        .ok_or_else(|| io::Error::other("invalid port"))?;
    let token = env::var("SESSION_SCHEDULER_BEARER_TOKEN")
        .ok()
        .filter(|s| !s.is_empty() && !s.contains(['\r', '\n']))
        .ok_or_else(|| io::Error::other("missing bearer token"))?;
    let events = Arc::new(Events::from_env()?);
    let state = Arc::new(State::new(Some(events.clone()))?);
    // Recover turn outcomes from the queue before finishing any interrupted revocation.
    events.resume_revocations()?;
    let server = Server::http(("127.0.0.1", port)).map_err(io::Error::other)?;
    start_local_reader(state.local_clients.clone(), state.sessions.clone(), events.clone(), &token)?;
    crate::native::restore(&state);
    crate::queue::start(&state);
    let server = Arc::new(server);
    if env::var("SESSION_SCHEDULER_PARENT_PIPE").as_deref() == Ok("1") {
        let listener = server.clone();
        thread::spawn(move || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
            listener.unblock();
        });
    }
    let worker_events = events.clone();
    thread::spawn(move || loop {
        if let Err(error) = worker_events.cleanup() {
            eprintln!("event cleanup failed: {error}");
        }
        if let Err(error) = worker_events.deliver_pending() {
            eprintln!("pending event delivery failed: {error}");
        }
        thread::sleep(std::time::Duration::from_secs(1));
    });
    for mut request in server.incoming_requests() {
        let state = state.clone();
        let events = events.clone();
        let token = token.clone();
        thread::spawn(move || {
            let header = |name: &str| {
                request
                    .headers()
                    .iter()
                    .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
                    .map(|h| h.value.as_str().to_owned())
            };
            let authorized = header("Authorization")
                .is_some_and(|v| equal(v.as_bytes(), format!("Bearer {token}").as_bytes()));
            if !authorized {
                let _ = request.respond(response(401, String::new()));
                return;
            }
            if header("Origin").is_some() {
                let _ = request.respond(response(403, String::new()));
                return;
            }
            let revocation = request.url() == "/revoke-grant";
            if request.url() != "/mcp" && !revocation {
                let _ = request.respond(response(404, String::new()));
                return;
            }
            if request.method() != &Method::Post {
                let _ = request.respond(response(405, String::new()));
                return;
            }
            if !header("Content-Type").is_some_and(|v| {
                v.split(';')
                    .next()
                    .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
            }) {
                let _ = request.respond(response(415, String::new()));
                return;
            }
            if header("MCP-Protocol-Version")
                .is_some_and(|v| !matches!(v.as_str(), "2025-03-26" | "2025-11-25"))
            {
                let _ = request.respond(response(400, String::new()));
                return;
            }
            let maximum = if revocation { 1024 } else { 1_048_576 };
            let mut body = Vec::new();
            if request
                .as_reader()
                .take(maximum + 1)
                .read_to_end(&mut body)
                .is_err()
                || body.len() as u64 > maximum
            {
                let _ = request.respond(response(413, String::new()));
                return;
            }
            if revocation {
                let command = serde_json::from_slice::<RevokeGrant>(&body);
                let (status, body) = match command {
                    Ok(command)
                        if command.grant.len() == 64
                            && command.grant.bytes().all(|b| b.is_ascii_hexdigit()) =>
                    {
                        match events.revoke_grant(&command.grant) {
                            Ok(()) => (200, json!({"revoked": true}).to_string()),
                            Err(_) => (500, String::new()),
                        }
                    }
                    _ => (400, String::new()),
                };
                let _ = request.respond(response(status, body));
                return;
            }
            let parsed = serde_json::from_slice::<Value>(&body);
            let result = match parsed {
                Ok(value)
                    if value.is_object()
                        && value["jsonrpc"] == "2.0"
                        && value["method"].is_string() =>
                {
                    state.dispatch(value)
                }
                _ => (
                    Some(
                        json!({"jsonrpc":"2.0","id":null,"error":{"code":-32600,"message":"Invalid request"}}),
                    ),
                    None,
                ),
            };
            let (result, job) = result;
            let (status, body) = match result {
                Some(v) => (200, v.to_string()),
                None => (202, String::new()),
            };
            if request.respond(response(status, body)).is_ok() {
                if let Some(job) = job {
                    launch(job);
                }
            }
        });
    }
    crate::local::shutdown(&state.local_clients);
    Ok(())
}
