use super::*;

#[derive(Clone, Copy)]
pub enum Source<'a> {
    Delegate,
    FollowUp(&'a Value), // authenticated grant
    Head(&'a Value, &'a Value), // waiting item and authorized grant
}

pub fn dispatchable(row: &Value) -> bool {
    matches!(row["status"].as_str(), Some("completed" | "failed" | "cancelled" | "idle" | "unknown"))
}

impl Source<'_> {
    pub fn queued(self) -> bool { matches!(self, Self::Head(..)) }

    pub fn allowed(self, row: &Value) -> bool {
        let Self::Head(head, grant) = self else { return true };
        waiting(row).first() == Some(head)
            && row["queue_pause"].is_null()
            && dispatchable(row)
            && access::authorize("follow_up", &head["args"], Some(grant)).is_ok()
    }
}

// Keep access separate from a turn pause: restoring access must never
// dismiss a provider failure. Only a withdrawal permits changing grants.
fn withdrawn(row: &mut Value) {
    if let Some(items) = row["queue"].as_array_mut() {
        for item in items { item["withdrawn"] = json!(true); }
    }
}

pub fn confirmed(row: &mut Value, status: &str) {
    if !waiting(row).is_empty() && access::policy()["revoked"] == true {
        withdrawn(row);
    }
    if status == "failed" {
        row["queue_pause"] = json!("provider_failed");
    } else if row["queue_pause"] == "recovery_required" {
        row["queue_pause"] = Value::Null;
    }
}

pub fn waiting(row: &Value) -> &[Value] {
    row["queue"].as_array().map(Vec::as_slice).unwrap_or_default()
}

// Called under admission and registry locks, before preparing a provider turn.
pub fn retry(row: &Value, args: &Value) -> Option<Value> {
    if let Some(key) = args["clientRequestId"].as_str() {
        if let Some(receipt) = row["receipts"].get(key) {
            return Some(result(receipt.clone(), receipt["status"] == "steer_unconfirmed"));
        }
    }
    None
}

// A delegation receipt may precede the provider's start acknowledgement.
// Admission pins the turn; release the registry so its reader can publish it.
fn ready<'a>(state: &'a State, mut sessions: session_registry::SessionGuard<'a>, id: &str) -> session_registry::SessionGuard<'a> {
    use std::time::{Duration, Instant};
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        let row = &sessions[id];
        if row["status"] != "running" || row["native_adapter"] != true { break; }
        let tid = row["turn_id"].as_str().unwrap();
        let available = match row["agent"].as_str() {
            Some("codex") => row["native_run_id"].is_string(),
            Some("opencode") => row["native_cursor"].is_number(),
            Some("acp") => local::active(tid),
            Some("claude") => claude::active(tid),
            _ => false,
        };
        if available { break; }
        drop(sessions);
        thread::sleep(Duration::from_millis(15));
        sessions = state.sessions.lock().unwrap();
    }
    sessions
}

pub fn same_mode(row: &Value, args: &Value) -> bool {
    if row["agent"] == "opencode" { row["runtimeMode"] == json!(local::applied_mode(args)) }
    else { row["runtimeMode"] == args["runtimeMode"] }
}

pub fn steer_error(status: &str) -> Value { result(json!({"status":status}), true) }

// Only this session stays locked while the provider responds; the registry must remain
// available to the turn reader. Persist uncertainty before crossing the wire.
pub fn steer(state: &State, sessions: session_registry::SessionGuard<'_>, args: &Value, grant: &Value, index: Option<usize>) -> Result<Value, &'static str> {
    let id = args["session_id"].as_str().unwrap();
    let mut sessions = ready(state, sessions, id);
    if sessions.exiting() {
        if index.is_some() { return Err("app_exiting"); }
        return Ok(hold(sessions.get_mut(id).unwrap(), args, grant));
    }
    let row = sessions.get_mut(id).unwrap();
    if row["native_adapter"] != true || !Provider::parse(&row["agent"]).is_some_and(|p| p.capabilities().steer) { return Err("steer_unsupported"); }
    if row["status"] != "running" { return Err("no_running_turn"); }
    if !same_mode(row, args) { return Err("steer_runtime_mode_mismatch"); }
    if state.session_workspace(row).is_err()
        || access::authorize("follow_up", args, Some(grant)).is_err() { return Err("access_denied"); }
    let tid = row["turn_id"].clone();
    let opencode = row["agent"] == "opencode";
    let session = row["native_session_id"].clone();
    if !row["native_run_id"].is_string() && !(opencode && row["native_cursor"].is_number()) { return Err("turn_not_ready"); }
    let item = index.map(|i| row["queue"].as_array_mut().unwrap().remove(i));
    let message = item.as_ref().map(|m| m["receipt"]["message_id"].clone()).unwrap_or_else(|| json!(Uuid::new_v4()));
    let uncertain = json!({"status":"steer_unconfirmed","message_id":message,"turn_id":tid});
    if item.is_none() { remember(row, args, &uncertain); }
    if let Some(key) = args["request_id"].as_str() {
        let original = item.as_ref().map(|m| &m["receipt"]).unwrap_or(&uncertain);
        row["requests"][key] = json!({"follow":true,"turn_id":tid,"runtimeMode":args["runtimeMode"],
            "steer_message":message,"receipt":original});
    }
    let inbox = format!("msg_{}", message.as_str().unwrap());
    let mut entry = json!({"author":"Dot","kind":"steer","text":args["prompt"],"turn_id":tid,"message_id":message});
    if item.is_some() { entry["promotion"] = uncertain.clone(); }
    if opencode { entry["inbox_id"] = json!(inbox); }
    entry["status"] = json!("unconfirmed");
    row["messages"].as_array_mut().unwrap().push(entry);
    drop(sessions);
    let outcome = if opencode {
        v2::steer(session.as_str().unwrap(), &inbox, &args["prompt"])
    } else {
        codex::steer(tid.as_str().unwrap(), &args["prompt"])
    };
    let mut sessions = state.sessions.lock().unwrap();
    let row = sessions.get_mut(id).unwrap();
    if row["turn_id"] != tid || !row["messages"].as_array().is_some_and(|messages| messages.iter()
        .any(|m| m["message_id"] == message && m["turn_id"] == tid && m["status"] == "unconfirmed")) {
        return Ok(result(uncertain, true));
    }
    if let Err(status) = outcome {
        if status == "steer_unconfirmed" { return Ok(result(uncertain, true)); }
        row["messages"].as_array_mut().unwrap().retain(|m| m["message_id"] != message);
        if let Some(key) = args["request_id"].as_str() { row["requests"].as_object_mut().unwrap().remove(key); }
        if let (Some(i), Some(item)) = (index, item) {
            row["queue"].as_array_mut().unwrap().insert(i, item);
            state.sessions.wake_queue();
        } else if let Some(key) = args["clientRequestId"].as_str() {
            row["receipts"].as_object_mut().unwrap().remove(key);
        }
        return Err(status);
    }
    let receipt = json!({"delivery":"steered","session_id":id,"message_id":message,"turn_id":tid});
    if let Some(entry) = row["messages"].as_array_mut().unwrap().iter_mut().find(|m| m["message_id"] == message) {
        entry["status"] = json!("steered");
        if index.is_some() { entry["promotion"] = receipt.clone(); }
    }
    if index.is_none() {
        remember(row, args, &receipt);
        if let Some(key) = args["request_id"].as_str() { row["requests"][key]["receipt"] = receipt.clone(); }
    }
    Ok(result(receipt, false))
}

// Reserve the next dispatch before requesting cancellation. The normal worker
// waits for durable publication of A and rechecks the grant before starting B.
pub fn restart(state: &State, sessions: session_registry::SessionGuard<'_>, args: &Value, grant: &Value) -> Value {
    let id = args["session_id"].as_str().unwrap();
    let mut sessions = ready(state, sessions, id);
    if sessions.exiting() { return hold(sessions.get_mut(id).unwrap(), args, grant); }
    let row = sessions.get_mut(id).unwrap();
    if row["status"] != "running" { return result(json!({"status":"no_running_turn"}), true); }
    if !row["queue_pause"].is_null() || access::authorize("follow_up", args, Some(grant)).is_err() {
        return result(json!({"status":"restart_blocked"}), true);
    }
    let tid = row["turn_id"].as_str().unwrap().to_owned();
    let adapter = (row["native_adapter"] == true).then(|| row["agent"].clone());
    let session = row["native_session_id"].clone();
    row["status"] = json!("cancelling");
    let next = Uuid::new_v4();
    let receipt = json!({"delivery":"restarted","session_id":row["session_id"],"message_id":next,"turn_id":next});
    if !row["queue"].is_array() { row["queue"] = json!([]); }
    row["queue"].as_array_mut().unwrap().insert(0, json!({"args":args,"receipt":receipt,"grant":grant}));
    remember(row, args, &receipt);
    drop(sessions);
    let sent = match adapter.as_ref().and_then(Value::as_str) {
        Some("codex") => codex::interrupt(&tid),
        Some("claude") => claude::interrupt(&tid),
        Some("acp") => local::interrupt(&tid, &session),
        Some("opencode") => session.as_str().is_some_and(v2::interrupt),
        Some(_) => false,
        None => state.cancel_writers.lock().unwrap().get(id).cloned().is_some_and(|slot| {
            schedule_cancel(slot, state.sessions.clone(), id.to_owned(), tid.clone());
            true
        }),
    };
    if !sent {
        // Admission still excludes a competing reservation or queue edit.
        let mut sessions = state.sessions.lock().unwrap();
        let row = sessions.get_mut(id).unwrap();
        if row["turn_id"] != tid || waiting(row).first().is_none_or(|item| item["receipt"] != receipt) {
            return result(json!({"status":"restart_blocked"}), true);
        }
        if row["status"] == "cancelling" { row["status"] = json!("running"); }
        row["queue"].as_array_mut().unwrap().remove(0);
        if let Some(key) = args["clientRequestId"].as_str() { row["receipts"].as_object_mut().unwrap().remove(key); }
        state.sessions.wake_queue();
        return result(json!({"status":"turn_not_ready"}), true);
    }
    result(receipt, false)
}

pub fn enqueue(row: &mut Value, args: &Value, grant: &Value) -> Option<Value> {
    if args["mode"] == "steer" { return Some(result(json!({"status":"steer_unsupported"}), true)); }
    if row["status"] != "running" && row["status"] != "cancelling" && waiting(row).is_empty() && row["queue_pause"].is_null() {
        return None;
    }
    Some(hold(row, args, grant))
}

pub fn hold(row: &mut Value, args: &Value, grant: &Value) -> Value {
    let receipt = json!({"delivery":"queued", "session_id":row["session_id"], "message_id":Uuid::new_v4()});
    if !row["queue"].is_array() { row["queue"] = json!([]); }
    row["queue"].as_array_mut().unwrap().push(json!({"args":args,"receipt":receipt,"grant":grant}));
    remember(row, args, &receipt);
    result(receipt, false)
}

fn remember(row: &mut Value, args: &Value, receipt: &Value) {
    if let Some(key) = args["clientRequestId"].as_str() {
        row["receipts"][key] = receipt.clone();
    }
}

pub fn started(row: &mut Value, args: &Value, queued: bool) -> Value {
    let receipt = json!({"delivery":"started", "session_id":row["session_id"],
        "message_id":row["turn_id"], "turn_id":row["turn_id"], "runtimeMode":row["runtimeMode"]});
    if !queued { remember(row, args, &receipt); }
    result(receipt, false)
}

// Remove the head in the same registry transaction that reserves its turn.
pub fn reserve(row: &mut Value, queued: bool) -> String {
    if queued {
        let item = row["queue"].as_array_mut().unwrap().remove(0);
        item["receipt"]["message_id"].as_str().unwrap().to_owned()
    } else {
        Uuid::new_v4().to_string()
    }
}

pub fn start(state: &Arc<State>) {
    refresh_access(state);
    let weak = Arc::downgrade(state);
    let sessions = state.sessions.clone();
    thread::spawn(move || {
        sessions.watch_queue();
        drop(sessions);
        drain(weak);
    });
}

fn refresh_access(state: &State) {
    if !access::managed() { return; }
    let policy = access::policy();
    if policy["revoked"] != true { return; }
    let mut rows = state.sessions.lock().unwrap();
    let held: Vec<_> = rows.iter().filter(|(_, row)| waiting(row).iter().any(|item| item["withdrawn"] != true))
        .map(|(id, _)| id.clone()).collect();
    for id in held { withdrawn(rows.get_mut(&id).unwrap()); }
}

fn drain(weak: std::sync::Weak<State>) {
    loop {
        let Some(state) = weak.upgrade() else { break };
        refresh_access(&state);
        let records = state.sessions.lock().unwrap();
        if records.exiting() { return; }
        let heads: Vec<_> = records.values()
            .filter_map(|row| {
                let head = waiting(row).first()?;
                if !row["queue_pause"].is_null() && !(row["queue_pause"] == "recovery_required" && row["status"] == "pending_confirmation") { return None; }
                match row["status"].as_str()? {
                    _ if dispatchable(row) => Some((false, row["native_adapter"] == true, head.clone())),
                    "pending_confirmation" => Some((true, row["native_adapter"] == true, head.clone())),
                    _ => None,
                }
            })
            .collect();
        drop(records);
        let mut retry = false;
        for (reconcile, native, head) in heads {
            let args = &head["args"];
            // Event persistence can publish while holding the pending-events lock.
            // Check revocation outside the session lock to avoid a lock cycle.
            let retired = state.events.as_ref().is_some_and(|events| events.is_revoked(head["grant"].as_str()));
            let policy;
            let grant = if access::managed() && (head["withdrawn"] == true || retired) {
                policy = access::policy();
                &policy["grant"]
            } else {
                &head["grant"]
            };
            if state.events.as_ref().is_some_and(|events| events.is_revoked(grant.as_str()))
                || access::authorize("follow_up", args, Some(grant)).is_err()
            {
                retry = true;
                continue;
            }
            if reconcile {
                let session = json!({"session_id":args["session_id"]});
                let outcome = if native { state.observe_native(&session) } else { state.reconcile_session(&session) };
                retry |= outcome["isError"] == true;
                continue;
            }
            let source = Source::Head(&head, grant);
            let (_, job) = if native {
                state.native_turn(args, source)
            } else {
                state.follow_up(args, source)
            };
            if let Some(job) = job { launch(job); } else { retry = true; }
        }
        drop(state);
        thread::park_timeout(std::time::Duration::from_secs(if retry || access::managed() { 2 } else { 30 }));
    }
}

pub fn tool() -> Value {
    json!({"name":"queue","description":"list: dispatch order, page by offset and limit. With message_id: read full text and any promotion outcome, edit with text, cancel, promote_to_steer on a compatible running turn, or reorder before before_message_id (omit or null for end). resume: continue a paused queue.",
        "inputSchema":{"type":"object","required":["session_id","action"],"additionalProperties":false,
            "properties":{
                "session_id":{"type":"string"},
                "action":{"type":"string","enum":["list","read","edit","cancel","reorder","promote_to_steer","resume"]},
                "message_id":{"type":"string"},
                "text":{"type":"string","minLength":1},
                "before_message_id":{"type":["string","null"]},
                "offset":{"type":"integer","minimum":0,"default":0},
                "limit":{"type":"integer","minimum":1,"maximum":100,"default":20}
            }}})
}

pub fn manage(state: &State, args: &Value, grant: &Value) -> Value {
    let Some(id) = args["session_id"].as_str() else { return result(json!("Session required"), true) };
    let gate = (!matches!(args["action"].as_str(), Some("list" | "read")))
        .then(|| state.gate(format!("session:{id}")));
    let _session = gate.as_ref().map(|g| g.lock().unwrap());
    let mut sessions = state.sessions.lock().unwrap();
    let Some(row) = sessions.get(id) else { return result(json!("Session not found"), true) };
    let items = waiting(row);
    if args["action"] == "list" {
        let (Some(offset), Some(limit @ 1..=100)) = (
            args.get("offset").map_or(Some(0), Value::as_u64),
            args.get("limit").map_or(Some(20), Value::as_u64),
        ) else { return result(json!({"status":"invalid_page"}), true) };
        let start = offset.min(items.len() as u64) as usize;
        let messages: Vec<_> = items[start..].iter().take(limit as usize).map(|item| json!({
            "message_id":item["receipt"]["message_id"],
            "preview":item["args"]["prompt"].as_str().unwrap_or_default().chars().take(120).collect::<String>()
        })).collect();
        let next = start + messages.len();
        return result(json!({"messages":messages,"next_offset":(next < items.len()).then_some(next)}), false);
    }
    if sessions.exiting() && matches!(args["action"].as_str(), Some("resume" | "promote_to_steer")) {
        return result(json!({"status":"app_exiting"}), true);
    }
    if args["action"] == "resume" {
        if !matches!(row["queue_pause"].as_str(), Some("provider_failed" | "recovery_required")) { return result(json!({"resumed":false}), false); }
        if row["native_adapter"] == true && (row["status"] == "pending_confirmation"
            || !row["native_session_id"].is_string() || (row["agent"] == "acp"
                && (row["restart_blocked"] == true || row["capabilities"]["continue"] == false)))
        {
            return result(json!({"status":"session_unavailable"}), true);
        }
        if let Some(head) = items.first() {
            if let Err(status) = access::authorize("follow_up", &head["args"], Some(grant)) {
                return result(json!({"status":status}), true);
            }
        }
        let row = sessions.get_mut(id).unwrap();
        // The native adapter still has to verify ownership before reservation.
        // A restart awaiting confirmation or a lost live-only lease stays blocked.
        if row["queue_pause"] == "recovery_required" && row["status"] == "unknown"
            && row["native_adapter"] == true && row["agent"] != "acp"
        {
            row["restart_blocked"] = json!(false);
        }
        row["queue_pause"] = Value::Null;
        state.sessions.wake_queue();
        return result(json!({"resumed":true}), false);
    }
    let locate = |key: &Value| items.iter().position(|item| item["receipt"]["message_id"] == *key);
    let message = &args["message_id"];
    if args["action"] == "read" {
        if let Some(entry) = row["messages"].as_array().and_then(|entries| entries.iter()
            .find(|m| m["message_id"] == *message && m["promotion"].is_object())) {
            return result(json!({"session_id":id,"message_id":message,"text":entry["text"],"promotion":entry["promotion"]}), false);
        }
    }
    let Some(index) = locate(message) else { return result(json!({"status":"message_not_queued","message_id":message}), true) };
    let item = &items[index];
    if args["action"] == "read" {
        return result(json!({"message_id":message,"text":item["args"]["prompt"]}), false);
    }
    if item["receipt"]["delivery"] == "restarted" {
        return result(json!({"status":"restart_reserved"}), true);
    }
    // A caller cannot replace the prompt of a more privileged turn.
    if let Err(status) = access::authorize("follow_up", &item["args"], Some(grant)) {
        return result(json!({"status":status}), true);
    }
    match args["action"].as_str() {
        Some("promote_to_steer") => {
            let prompt = item["args"].clone();
            return steer(state, sessions, &prompt, grant, Some(index)).unwrap_or_else(steer_error);
        }
        Some("reorder") => {
            let before = &args["before_message_id"];
            let target = if before.is_null() {
                items.len()
            } else if let Some(position) = locate(before) {
                if items[position]["receipt"]["delivery"] == "restarted" {
                    return result(json!({"status":"restart_reserved"}), true);
                }
                position
            } else {
                return result(json!({"status":"message_not_queued","message_id":before}), true);
            };
            let queue = sessions.get_mut(id).unwrap()["queue"].as_array_mut().unwrap();
            let moved = queue.remove(index);
            queue.insert(target - usize::from(index < target), moved);
        }
        Some("cancel") => {
            sessions.get_mut(id).unwrap()["queue"].as_array_mut().unwrap().remove(index);
        }
        Some("edit") => {
            let Some(text) = args["text"].as_str().filter(|s| !s.trim().is_empty()) else {
                return result(json!({"status":"text_required"}), true);
            };
            if row["agent"] == "acp" && text.len() > local_acp::MAX_PROMPT {
                return result(json!({"status":"unsupported_option"}), true);
            }
            sessions.get_mut(id).unwrap()["queue"][index]["args"]["prompt"] = json!(text);
        }
        _ => return result(json!({"status":"invalid_queue_action"}), true),
    }
    state.sessions.wake_queue();
    result(json!({"message_id":message}), false)
}
