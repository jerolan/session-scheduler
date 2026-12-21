//! OpenCode 2.6.4 /api. Reconstruct the reply from the durable log, including
//! after restart. Neither an inbox acknowledgement nor session idle is a reply.
use reqwest::blocking::Client;
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read},
    path::Path,
    sync::{Arc, atomic::{AtomicBool, Ordering}},
    time::{Duration, Instant},
};
use url::Url;

const RECOVER: &str = "opencode_recovery_required";
const INVALID: &str = "opencode_unavailable";
const CANCELLED: &str = "opencode_cancelled";
#[derive(Clone)]
pub(crate) struct Api {
    base: Url,
    password: String,
    client: Client,
}

fn settings() -> Option<(Url, String)> {
    let base = Url::parse(&std::env::var("SESSION_SCHEDULER_V2_URL").ok()?).ok()?;
    let password = std::env::var("SESSION_SCHEDULER_V2_PASSWORD").ok()?;
    (base.scheme() == "http"
        && matches!(base.host_str(), Some("127.0.0.1" | "[::1]"))
        && base.username().is_empty()
        && base.password().is_none()
        && base.path() == "/"
        && base.query().is_none()
        && base.fragment().is_none()
        && !password.trim().is_empty())
    .then_some((base, password))
}

pub(crate) fn configured() -> bool {
    settings().is_some()
}

use crate::mode::RuntimeMode;

fn rules(mode: RuntimeMode) -> Value {
    if mode == RuntimeMode::FullAccess {
        return json!([{"action":"*","resource":"*","effect":"allow"}]);
    }
    let edit = if mode == RuntimeMode::AutoAcceptEdits { "allow" } else { "ask" };
    json!([
        {"action":"shell","resource":"*","effect":"ask"},
        {"action":"edit","resource":"*","effect":edit},
        {"action":"external_directory","resource":"*","effect":"ask"}
    ])
}

impl Api {
    pub(crate) fn new() -> Result<Self, String> {
        let (base, password) = settings().ok_or(INVALID)?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(20))
            .build()
            .map_err(|_| INVALID)?;
        Ok(Self {
            base,
            password,
            client,
        })
    }

    pub(crate) fn request(
        &self,
        path: &str,
        body: Option<Value>,
    ) -> Result<reqwest::blocking::Response, String> {
        let method = if body.is_some() { reqwest::Method::POST } else { reqwest::Method::GET };
        self.request_with_method(path, body, method)
    }

    fn request_with_method(&self, path: &str, body: Option<Value>, method: reqwest::Method) -> Result<reqwest::blocking::Response, String> {
        let url = self.base.join(path).map_err(|_| INVALID)?;
        let request = match body {
            Some(v) => self.client.request(method, url)
                .header("Content-Type", "application/json")
                .body(v.to_string()),
            None => self.client.request(method, url),
        };
        let response = request
            .basic_auth("opencode", Some(&self.password))
            .send()
            .map_err(|_| RECOVER)?;
        if !response.status().is_success() {
            return Err(if response.status().is_client_error() {
                INVALID
            } else {
                RECOVER
            }
            .into());
        }
        Ok(response)
    }

    pub(crate) fn data(&self, path: &str, body: Option<Value>) -> Result<Value, String> {
        let mut v: Value = serde_json::from_reader(self.request(path, body)?.take(4 * 1024 * 1024))
            .map_err(|_| RECOVER)?;
        Ok(v["data"].take())
    }

    pub(crate) fn session(
        &self,
        workspace: &Path,
        native: Option<&str>,
        turn: &str,
        mode: RuntimeMode,
    ) -> Result<String, String> {
        let directory = workspace.to_str().ok_or(INVALID)?;
        #[cfg(windows)]
        let directory = directory.strip_prefix(r"\\?\").unwrap_or(directory);
        let id = native
            .map(str::to_owned)
            .unwrap_or_else(|| format!("ses_{turn}"));
        if !id.starts_with("ses")
            || !id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        {
            return Err(INVALID.into());
        }
        let info = if native.is_some() {
            self.data(&format!("/api/session/{id}"), None)?
        } else {
            self.data(
                "/api/session",
                Some(json!({"id":id,"location":{"directory":directory},"permissions":rules(mode)})),
            )?
        };
        if info["id"] != id
            || Path::new(info["location"]["directory"].as_str().ok_or(INVALID)?)
                != Path::new(directory)
        {
            return Err(INVALID.into());
        }
        Ok(id)
    }
}

pub(crate) fn interrupt(session: &str) -> bool {
    let Ok(api) = Api::new() else { return false };
    let Ok(response) = api.request(&format!("/api/session/{session}/interrupt"), Some(json!({}))) else { return false };
    serde_json::from_reader::<_, Value>(response.take(4096)).is_ok_and(|v| v["interrupted"] == true)
}

pub(crate) fn steer(session: &str, inbox: &str, text: &Value) -> Result<(), &'static str> {
    let api = Api::new().map_err(|_| "steer_unsupported")?;
    let ack = api.data(&format!("/api/session/{session}/prompt"), Some(json!({
        "id":inbox, "text":text, "delivery":"steer", "resume":false
    }))).map_err(|e| if e == INVALID { "steer_rejected" } else { "steer_unconfirmed" })?;
    if ack["sessionID"] == session && ack["id"] == inbox && ack["type"] == "user" && ack["delivery"] == "steer" {
        Ok(())
    } else { Err("steer_unconfirmed") }
}

pub(crate) fn run(
    workspace: &Path,
    native: Option<&str>,
    prompt: &str,
    turn_id: &str,
    mode: RuntimeMode,
    authorized: impl FnOnce() -> bool,
    mut emit: impl FnMut(Value) -> bool,
) -> Result<String, String> {
    let api = Api::new()?;
    let session = api.session(workspace, native, turn_id, mode)?;
    let message = format!("msg_{turn_id}");
    if !emit(json!({"native_session_id":session,"native_message_id":message})) {
        return Err(CANCELLED.into());
    }
    if native.is_some() {
        api.request_with_method(&format!("/api/session/{session}"), Some(json!({"permissions":rules(mode)})), reqwest::Method::PATCH)
            .map_err(|_| INVALID)?;
        if !authorized() { return Err(CANCELLED.into()); }
    }
    let ack = api.data(
        &format!("/api/session/{session}/prompt"),
        Some(json!({"id":message,"text":prompt})),
    )?;
    if ack["sessionID"] != session || ack["id"] != message || ack["type"] != "user" {
        return Err(RECOVER.into());
    }
    api.follow(&session, &message, &Value::Null, emit)
}

pub(crate) fn resume(
    workspace: &Path,
    native: &str,
    turn_id: &str,
    question: &Value,
    emit: impl FnMut(Value) -> bool,
) -> Result<String, String> {
    let api = Api::new()?;
    let session = api.session(workspace, Some(native), turn_id, RuntimeMode::Supervised)?;
    api.follow(&session, &format!("msg_{turn_id}"), question, emit)
}

impl Api {
    fn follow(
        &self,
        session: &str,
        message: &str,
        question: &Value,
        mut emit: impl FnMut(Value) -> bool,
    ) -> Result<String, String> {
        let mut pending = question.clone();
        let mut requests = std::collections::BTreeMap::<String, (crate::approvals::Request, Arc<AtomicBool>)>::new();
        let mut reconcile = |pending: &mut Value, emit: &mut dyn FnMut(Value) -> bool| {
            let path = format!("/api/session/{session}/permission");
            let permissions = self.data(&path, None)?;
            let owned: Vec<_> = permissions.as_array().ok_or(RECOVER)?.iter()
                .filter(|v| v["sessionID"] == session).collect();
            // After a failed POST, only a fresh native listing can authorize
            // a new request. Never replay a decision automatically.
            requests.retain(|id, (_, failed)| !failed.load(Ordering::Acquire)
                && owned.iter().any(|v| v["id"] == *id));
            for action in &owned {
                let id = action["id"].as_str().filter(|s| s.starts_with("per") && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b,b'_' | b'-'))).ok_or(RECOVER)?;
                if requests.contains_key(id) { continue; }
                let mut decisions = vec!["once", "reject"];
                if action["save"].as_array().is_some_and(|a| !a.is_empty()) { decisions.push("always"); }
                let failed = Arc::new(AtomicBool::new(false));
                let retry = failed.clone();
                let api = self.clone();
                let endpoint = format!("{path}/{id}/reply");
                let request = crate::approvals::Request::open((*action).clone(), decisions, move |decision, reason| {
                    let mut body = json!({"decision":decision});
                    if let Some(text) = reason { body["message"] = json!(text); }
                    if let Err(error) = api.request(&endpoint, Some(body)) {
                        if error == INVALID { return Err("approval_not_pending"); }
                        retry.store(true, Ordering::Release);
                        return Err("approval_delivery_failed");
                    }
                    Ok(reason.is_some())
                });
                if !emit(request.patch()) { return Err(CANCELLED.to_owned()); }
                requests.insert(id.to_owned(), (request, failed));
            }
            crate::forms::reconcile(self, session, pending, &mut |v| emit(v))
        };
        let mut cursor = None;
        let mut run = Value::Null;
        let mut delivered = false;
        let mut answer = String::new();
        let mut assistant = Value::Null;
        let started = Instant::now();
        while started.elapsed() < Duration::from_secs(3600) {
            let mut path = format!("/api/experimental/session/{session}/log?follow=false");
            if let Some(seq) = cursor {
                path.push_str(&format!("&after={seq}"))
            }
            let mut watermark = None;
            let mut stream = BufReader::new(self.request(&path, None)?);
            loop {
                let mut line = String::new();
                if stream
                    .by_ref()
                    .take(8 * 1024 * 1024)
                    .read_line(&mut line)
                    .map_err(|_| RECOVER)?
                    == 0
                {
                    break;
                }
                let Some(data) = line.strip_prefix("data:") else {
                    continue;
                };
                let event: Value = serde_json::from_str(data.trim()).map_err(|_| RECOVER)?;
                let kind = event["type"].as_str().ok_or(RECOVER)?;
                if kind == "log.synced" {
                    if event["aggregateID"] != session {
                        return Err(RECOVER.into());
                    }
                    watermark = event["seq"].as_u64();
                    continue;
                }
                let d = &event["data"];
                if d["sessionID"] != session {
                    return Err(RECOVER.into());
                }
                let seq = event["durable"]["seq"].as_u64().ok_or(RECOVER)?;
                if cursor.is_some_and(|prev| prev >= seq) {
                    continue;
                }
                cursor = Some(seq);
                match kind {
                    "session.execution.started" => run = event["id"].clone(),
                    "session.inbox.cancelled" if d["inboxID"] == message => {
                        return Err(CANCELLED.into())
                    }
                    "session.inbox.delivered" if d["inboxID"] == message => delivered = true,
                    "session.inbox.delivered" if delivered => {
                        if !emit(json!({"check_steer":d["inboxID"]})) { return Err(RECOVER.into()); }
                    }
                    "session.text.ended" if delivered => {
                        if assistant != d["assistantMessageID"] {
                            assistant = d["assistantMessageID"].clone();
                            answer.clear()
                        }
                        answer.push_str(d["text"].as_str().ok_or(RECOVER)?);
                    }
                    _ => {}
                }
                if !delivered {
                    continue;
                }
                if pending["status"] == "pending"
                    && matches!(
                        kind,
                        "session.execution.succeeded"
                            | "session.execution.failed"
                            | "session.execution.interrupted"
                    )
                {
                    reconcile(&mut pending, &mut emit)?;
                }
                if !emit(
                    json!({"native_cursor":seq,"native_run_id":run}),
                ) {
                    return Err(CANCELLED.into());
                }
                match kind {
                    "session.execution.succeeded" => return Ok(answer),
                    "session.execution.failed" => return Err("opencode_failed".into()),
                    "session.execution.interrupted" => return Err(CANCELLED.into()),
                    _ => {}
                }
            }
            if let Some(seq) = watermark.filter(|seq| cursor.is_none_or(|c| c < *seq) || !delivered)
            {
                if let Some((idle, text)) = self.snapshot(session, message, &mut emit)? {
                    reconcile(&mut pending, &mut emit)?;
                    if !emit(json!({"native_cursor":seq,"native_run_id":idle["id"]})) {
                        return Err(CANCELLED.into());
                    }
                    if !idle.is_null() {
                        return match idle["outcome"].as_str() {
                            Some("succeeded") => Ok(text),
                            Some("failed") => Err("opencode_failed".into()),
                            Some("interrupted") => Err(CANCELLED.into()),
                            _ => Err(RECOVER.into()),
                        };
                    }
                }
            } else if delivered {
                reconcile(&mut pending, &mut emit)?;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        Err(RECOVER.into())
    }
}

impl Api {
    // The desktop server can advance log.synced without storing bus payloads.
    // Read newest first, then walk forward from our exact user message to the
    // first idle marker. A later user in the same turn makes attribution unsafe.
    fn snapshot(&self, session: &str, message: &str, emit: &mut impl FnMut(Value) -> bool) -> Result<Option<(Value, String)>, String> {
        let mut path = format!("/api/session/{session}/message?order=desc&limit=200");
        let mut newer = Vec::new();
        for _ in 0..16 {
            let mut page: Value =
                serde_json::from_reader(self.request(&path, None)?.take(8 * 1024 * 1024))
                    .map_err(|_| RECOVER)?;
            for item in page["data"].as_array_mut().ok_or(RECOVER)? {
                if item["type"] == "user" && item["id"] == message {
                    let mut text = String::new();
                    for msg in newer.iter().rev() {
                        let msg: &Value = msg;
                        match msg["type"].as_str() {
                            Some("user") if emit(json!({"check_steer":msg["id"]})) => (),
                            Some("user" | "location-switched") => return Err(RECOVER.into()),
                            Some("assistant") => {
                                text = msg["content"]
                                    .as_array()
                                    .ok_or(RECOVER)?
                                    .iter()
                                    .filter(|v| v["type"] == "text")
                                    .filter_map(|v| v["text"].as_str())
                                    .collect();
                            }
                            Some("idle") => return Ok(Some((msg.clone(), text))),
                            _ => {}
                        }
                    }
                    return Ok(Some((Value::Null, text)));
                }
                newer.push(item.take());
            }
            let Some(next) = page["cursor"]["next"].as_str() else {
                return Ok(None);
            };
            let query = url::form_urlencoded::Serializer::new(String::new())
                .append_pair("cursor", next)
                .finish();
            path = format!("/api/session/{session}/message?{query}");
        }
        Err(RECOVER.into())
    }
}
