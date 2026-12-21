use super::*;

#[derive(Clone, Copy)]
pub enum Source<'a> {
    Delegate,
    FollowUp(&'a Value), // authenticated grant
    Head(&'a Value),
}

impl Source<'_> {
    pub fn queued(self) -> bool { matches!(self, Self::Head(_)) }

    pub fn allowed(self, row: &Value) -> bool {
        let Self::Head(head) = self else { return true };
        waiting(row).first() == Some(head)
            && matches!(row["status"].as_str(), Some("completed" | "cancelled"))
            && access::authorize("follow_up", &head["args"], Some(&head["grant"])).is_ok()
    }
}

pub fn waiting(row: &Value) -> &[Value] {
    row["queue"].as_array().map(Vec::as_slice).unwrap_or_default()
}

// Called under admission and registry locks, before preparing a provider turn.
pub fn retry(row: &Value, args: &Value) -> Option<Value> {
    if let Some(key) = args["clientRequestId"].as_str() {
        if let Some(receipt) = row["receipts"].get(key) {
            return Some(result(receipt.clone(), false));
        }
    }
    None
}

pub fn enqueue(row: &mut Value, args: &Value, grant: &Value) -> Option<Value> {
    if row["status"] != "running" && row["status"] != "cancelling" && waiting(row).is_empty() {
        return None;
    }
    let receipt = json!({"delivery":"queued", "session_id":row["session_id"], "message_id":Uuid::new_v4()});
    if !row["queue"].is_array() { row["queue"] = json!([]); }
    row["queue"].as_array_mut().unwrap().push(json!({"args":args,"receipt":receipt,"grant":grant}));
    remember(row, args, &receipt);
    Some(result(receipt, false))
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
    let weak = Arc::downgrade(state);
    let sessions = state.sessions.clone();
    thread::spawn(move || {
        sessions.watch_queue();
        drop(sessions);
        drain(weak);
    });
}

fn drain(weak: std::sync::Weak<State>) {
    loop {
        let Some(state) = weak.upgrade() else { break };
        let heads: Vec<_> = state.sessions.lock().unwrap().values()
            .filter_map(|row| {
                let head = waiting(row).first()?;
                match row["status"].as_str()? {
                    "completed" | "cancelled" => Some((false, row["native_adapter"] == true, head.clone())),
                    "pending_confirmation" if row["native_adapter"] != true => Some((true, false, head.clone())),
                    _ => None,
                }
            })
            .collect();
        let mut retry = false;
        for (reconcile, native, head) in heads {
            let args = &head["args"];
            // Event persistence can publish while holding the pending-events lock.
            // Check revocation outside the session lock to avoid a lock cycle.
            if state.events.as_ref().is_some_and(|events| events.is_revoked(head["grant"].as_str()))
                || access::authorize("follow_up", args, Some(&head["grant"])).is_err()
            {
                retry = true;
                continue;
            }
            if reconcile {
                let outcome = state.reconcile_session(&json!({"session_id":args["session_id"]}));
                retry |= outcome["isError"] == true;
                continue;
            }
            let source = Source::Head(&head);
            let (_, job) = if native {
                state.native_turn(args, source)
            } else {
                state.follow_up(args, source)
            };
            if let Some(job) = job { launch(job); } else { retry = true; }
        }
        drop(state);
        thread::park_timeout(std::time::Duration::from_secs(if retry { 2 } else { 30 }));
    }
}
