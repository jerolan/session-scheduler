//! Only a live adapter can answer. Dropping the owning request invalidates
//! the callback even if a notification is still in flight.
use serde_json::{json, Value};
use std::{collections::BTreeMap, sync::{LazyLock, Mutex}};
use uuid::Uuid;

type Reply = Box<dyn FnOnce(&str, Option<&str>) -> Result<bool, &'static str> + Send>;
struct Pending {
    session: String,
    details: Value,
    reply: Reply,
}
static LIVE: LazyLock<Mutex<BTreeMap<String, Pending>>> = LazyLock::new(Default::default);

pub struct Request(String);
impl Drop for Request {
    fn drop(&mut self) {
        LIVE.lock().unwrap().remove(&self.0);
    }
}
impl Request {
    pub fn open(action: Value, decisions: Vec<&str>, reply: impl FnOnce(&str, Option<&str>) -> Result<bool, &'static str> + Send + 'static) -> Self {
        let id = Uuid::new_v4().to_string();
        let details = json!({"request_id":id,"action":action,"decisions":decisions});
        LIVE.lock().unwrap().insert(id.clone(), Pending { session: String::new(), details, reply: Box::new(reply) });
        Self(id)
    }
    pub fn id(&self) -> &str { &self.0 }
    pub fn patch(&self) -> Value { json!({"approval":self.0}) }
}

pub fn bind(id: &str, session: &str, turn: &str) {
    if let Some(p) = LIVE.lock().unwrap().get_mut(id) {
        p.session = session.to_owned();
        p.details["turn_id"] = json!(turn);
    }
}

pub fn waiting(row: &Value) -> bool {
    LIVE.lock().unwrap().values().any(|p| row["session_id"] == p.session && row["turn_id"] == p.details["turn_id"])
}

pub fn list(session: &Value, turn: &Value) -> Value {
    let approvals: Vec<_> = LIVE.lock().unwrap().values()
        .filter(|p| *session == p.session && p.details["turn_id"] == *turn).map(|p| p.details.clone()).collect();
    json!({"approvals": approvals})
}

pub fn respond(turn: &Value, args: &Value) -> Result<Value, &'static str> {
    let stale = "approval_not_pending";
    let id = args["request_id"].as_str().ok_or(stale)?;
    let decision = args["decision"].as_str().ok_or("invalid_decision")?;
    let reason = match args.get("reason") {
        None => None,
        Some(Value::String(s)) if decision == "reject" => Some(s.as_str()),
        _ => return Err("invalid_reason"),
    };
    let reply = {
        let mut live = LIVE.lock().unwrap();
        let p = live.get(id).ok_or(stale)?;
        if args["session_id"] != p.session || !turn.is_string() || args["turn_id"] != *turn || p.details["turn_id"] != *turn { return Err(stale); }
        if !p.details["decisions"].as_array().unwrap().contains(&args["decision"]) {
            return Err("unsupported_decision");
        }
        live.remove(id).unwrap().reply
    };
    let delivered = reply(decision, reason)?;
    Ok(json!({"status":"resolved","reasonDelivered":delivered}))
}
