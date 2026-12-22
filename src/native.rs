use super::*;

fn prompt_for<'a>(record: &'a Value, turn: &Value) -> Option<&'a str> {
    record["messages"]
        .as_array()?
        .iter()
        .find(|m| m["author"] == "Dot" && m["turn_id"] == *turn && m["kind"].is_null())?["text"]
        .as_str()
}

fn denied(reason: &str) -> (Value, Option<Launch>) {
    (result(json!({"status":reason}), true), None)
}

fn can_dispatch(row: &Value) -> bool {
    access::permits("follow_up", row)
        && resolve_workspace(row).is_some_and(|path| access::registered(&path))
}

impl State {
    pub(super) fn native_turn(&self, args: &Value, source: Source<'_>) -> (Value, Option<Launch>) {
        let gate = args["session_id"].as_str().map(|id| self.gate(format!("session:{id}")));
        let _session = gate.as_ref().map(|g| g.lock().unwrap());
        // Native request IDs are unique across sessions, including during preparation.
        let request = args["request_id"].as_str().map(|key| self.gate(format!("request:{key}")));
        let _request = request.as_ref().map(|g| g.lock().unwrap());
        self.admit_native(args, source, false)
    }

    fn admit_native(&self, args: &Value, source: Source<'_>, fallback: bool) -> (Value, Option<Launch>) {
        let follow = !matches!(source, Source::Delegate);
        let queued = source.queued();
        let Some(prompt) = args["prompt"].as_str().filter(|s| !s.trim().is_empty()) else {
            return denied("invalid_prompt");
        };
        let mut sessions = self.sessions.lock().unwrap();
        let previous = if follow {
            let Some(record) = args["session_id"].as_str().and_then(|id| sessions.get(id)) else {
                return denied("session_unavailable");
            };
            Some(record.clone())
        } else {
            None
        };
        let agent = previous.as_ref().unwrap_or(args)["agent"]
            .as_str()
            .unwrap_or("codex");
        let Some(provider) = Provider::parse(&json!(agent)).filter(|p| p.configured()) else {
            if agent == "claude" {
                return (result(json!({"status":"claude_unavailable",
                    "message":"Claude sessions require a configured Claude executable, Node.js and the packaged Claude Agent SDK."}), true), None);
            }
            return denied("adapter_unavailable");
        };
        let Some(workspace) = resolve_workspace(previous.as_ref().unwrap_or(args)) else {
            return denied("invalid_workspace");
        };
        if !access::registered(&workspace) {
            return denied("workspace_not_registered");
        }
        let request = args["request_id"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 128);
        if args.get("request_id").is_some() && request.is_none() {
            return denied("invalid_request");
        }
        if follow && !queued {
            let row = previous.as_ref().unwrap();
            if let Some(reply) = queue::retry(row, args) { return (reply, None); }
        }
        if let Some(key) = request {
            for record in sessions.values() {
                // Native request keys are global, including reservations still in the FIFO.
                if let Some(item) = queue::waiting(record).iter().find(|item| item["args"]["request_id"] == key) {
                    if item["args"] != *args { return denied("request_conflict"); }
                    if !queued { return (result(item["receipt"].clone(), false), None); }
                }
                if let Some(entry) = record["requests"].get(key) {
                    let original = if let Some(message) = entry.get("steer_message") {
                        record["messages"].as_array().and_then(|messages| messages.iter().find(|m| m["message_id"] == *message))
                            .and_then(|m| m["text"].as_str())
                    } else { prompt_for(record, &entry["turn_id"]) };
                    if record["workspace"] != json!(workspace)
                        || record["agent"] != agent
                        || original != Some(prompt)
                        || entry["follow"] != follow
                        || entry["model"] != args["options"]["model"]
                        || entry["runtimeMode"] != args["runtimeMode"]
                        || (follow && record["session_id"] != args["session_id"])
                    {
                        return denied("request_conflict");
                    }
                    if follow {
                        let reply = entry.get("receipt").cloned().unwrap_or_else(|| json!({
                            "delivery":"started", "message_id":entry["turn_id"], "turn_id":entry["turn_id"],
                            "session_id":record["session_id"], "runtimeMode":entry["appliedMode"]
                        }));
                        return (result(reply.clone(), reply["status"] == "steer_unconfirmed"), None);
                    }
                    return (
                        result(
                            json!({"session_id":record["session_id"],"turn_id":entry["turn_id"],"runtimeMode":entry["appliedMode"]}),
                            false,
                        ),
                        None,
                    );
                }
            }
        }
        let mut row = if let Some(old) = &previous {
            if old["native_adapter"] != true
                || old["archived"] == true
                || (old["restart_blocked"] == true && old["queue_pause"].is_null())
                || old["workspace"] != json!(workspace)
            {
                return denied("session_unavailable");
            }
            if let Source::FollowUp(grant) = source {
                let sessions_exiting = sessions.exiting();
                let record = sessions.get_mut(args["session_id"].as_str().unwrap()).unwrap();
                if sessions_exiting { return (queue::hold(record, args, grant), None); }
                if args["mode"] == "restart" {
                    return (queue::restart(self, sessions, args, grant), None);
                }
                if args["mode"] == "steer" || (!fallback && provider.capabilities().steer && record["status"] == "running"
                    && args["mode"] != "queue" && queue::same_mode(record, args)) {
                    match queue::steer(self, sessions, args, grant, None) {
                        Ok(reply) => return (reply, None),
                        Err("no_running_turn" | "turn_not_ready" | "steer_rejected") if args["mode"] != "steer" => {
                            // Re-read the turn after readiness or a definitive rejection.
                            return self.admit_native(args, source, true);
                        }
                        Err(status) => return (queue::steer_error(status), None),
                    }
                }
                if let Some(reply) = queue::enqueue(record, args, grant) { return (reply, None); }
            }
            if !queue::dispatchable(old)
                || !old["native_session_id"].is_string()
            {
                return denied("session_unavailable");
            }
            old.clone()
        } else {
            json!({"session_id":Uuid::new_v4(),"agent":agent,"workspace":workspace,"messages":[],"requests":{},"native_adapter":true,"archived":false,"capabilities":provider.capabilities()})
        };
        if sessions.exiting() { return denied("app_exiting"); }
        let applied = match provider {
            Provider::Opencode | Provider::Acp => json!(local::applied_mode(args)),
            _ => args["runtimeMode"].clone(),
        };
        row["runtimeMode"] = applied.clone();
        let local = if provider == Provider::Acp {
            drop(sessions);
            let ready = match local::Pending::prepare(&self.local_clients, &mut row, args, &workspace, follow) {
                Ok(ready) => ready,
                Err(code) => return denied(code),
            };
            sessions = self.sessions.lock().unwrap();
            if !access::registered(&workspace) || !access::permits(if follow { "follow_up" } else { "delegate" }, args) {
                return denied("access_denied");
            }
            if follow && sessions.get(row["session_id"].as_str().unwrap()) != previous.as_ref() {
                return denied("session_unavailable");
            }
            if !follow && sessions.values().any(|old| old["agent"] == agent && old["native_session_id"] == row["native_session_id"]) {
                return denied("acp_identity_conflict");
            }
            Some(ready)
        } else { None };
        if !follow && provider == Provider::Codex {
            row["codex_created"] = json!(true);
        }
        let id = row["session_id"].as_str().unwrap().to_owned();
        // Reject a busy or unowned thread before reserving a turn or recording
        // a prompt. Keep the session gate, but never block registry readers on IO.
        let prepared = if follow && agent == "codex" {
            let Some(head) = row["native_run_id"].as_str()
            else {
                return denied("attach_unavailable");
            };
            drop(sessions);
            let ready = codex::prepare(
                &workspace,
                row["native_session_id"].as_str(),
                &row["native_settings"],
                previous.as_ref().and_then(|old| serde_json::from_value(old["runtimeMode"].clone()).ok()),
                |observed| observed == head && can_dispatch(&row),
            );
            let ready = match ready {
                Ok(ready) => ready,
                Err(reason) => return denied(&reason),
            };
            sessions = self.sessions.lock().unwrap();
            if sessions.get(&id) != previous.as_ref() {
                return denied("session_unavailable");
            }
            Some(Box::new(ready))
        } else {
            None
        };
        if sessions.exiting() {
            if let Source::FollowUp(grant) = source {
                return (queue::hold(sessions.get_mut(&id).unwrap(), args, grant), None);
            }
            return denied("app_exiting");
        }
        if !source.allowed(&row) { return denied("access_denied"); }
        let receipt = queue::waiting(&row).first().map(|item| item["receipt"].clone());
        archive_unknown(&mut row);
        let tid = queue::reserve(&mut row, queued);
        if let Some(key) = request {
            row["requests"][key] = json!({"turn_id":tid,"follow":follow,"runtimeMode":args["runtimeMode"],"appliedMode":applied});
            if let Some(receipt) = receipt { row["requests"][key]["receipt"] = receipt; }
            if let Some(model) = args["options"].get("model") {
                row["requests"][key]["model"] = model.clone();
            }
        }
        for key in [
            "native_cursor",
            "native_message_id",
            "native_run_id",
            "question",
            "stop_reason",
        ] {
            row[key] = Value::Null;
        }
        if row["agent"] == "claude" {
            row["capabilities"]["continue"] = json!(true);
            row["capabilities"]["answer"] = json!(true);
        }
        if row["status"] == "failed" {
            row["unavailable_reason"] = Value::Null;
            row["capabilities"]["continue"] = json!(true);
        }
        row["turn_id"] = json!(tid);
        row["status"] = json!("running");
        row["restart_blocked"] = json!(false);
        row["result"] = json!("");
        row["messages"]
            .as_array_mut()
            .unwrap()
            .push(json!({"author":"Dot","text":prompt,"turn_id":tid}));
        let reply = if follow { queue::started(&mut row, args, queued) } else {
            result(json!({"session_id":id,"turn_id":tid,"runtimeMode":applied}), false)
        };
        sessions.insert(id.clone(), row);
        let job = Launch {
            action: Some(local.map(Action::Local).unwrap_or(Action::Native(prepared))),
            sessions: self.sessions.clone(),
            id: id.clone(),
            turn_id: tid.clone(),
            previous,
            events: self.events.clone(),
            cancel_writers: self.cancel_writers.clone(),
        };
        (
            reply,
            Some(job),
        )
    }
}

pub(super) fn execute(
    sessions: Sessions,
    events: Option<Arc<events::Events>>,
    id: String,
    tid: String,
    recover: bool,
    prepared: Option<Box<codex::Ready>>,
) {
    let Some(row) = sessions.lock().unwrap().get(&id).cloned() else {
        return;
    };
    let workspace = Path::new(row["workspace"].as_str().unwrap());
    let native = row["native_session_id"].as_str();
    let prompt = prompt_for(&row, &row["turn_id"]).unwrap_or_default();
    let emit = |patch: Value| {
        if let Some(inbox) = patch.get("check_steer") {
            return sessions.lock().unwrap().get(&id).is_some_and(|r| r["messages"].as_array().is_some_and(|messages|
                messages.iter().any(|m| m["turn_id"] == tid && m["kind"] == "steer" && m["inbox_id"] == *inbox)));
        }
        if let Some(request) = patch["approval"].as_str() {
            approvals::bind(request, &id, &tid);
            return events.as_ref().is_none_or(|e| e.queue_approval(&id, &tid, request).is_ok());
        }
        if let Some(q) = patch.get("question") {
            let _gate = FORM_GATE.lock().unwrap();
            return question_update(&sessions, events.as_deref(), &id, &tid, q);
        }
        let mut records = sessions.lock().unwrap();
        let Some(r) = records.get_mut(&id) else {
            return false;
        };
        if r["turn_id"] != tid {
            return false;
        }
        for key in [
            "native_settings",
            "native_session_id",
            "native_run_id",
            "native_cursor",
            "native_message_id",
        ] {
            if let Some(v) = patch.get(key) {
                r[key] = v.clone()
            }
        }
        drop(records);
        // Every adapter persists the session ID immediately before sending the prompt.
        recover || patch.get("native_session_id").is_none() || can_dispatch(&row)
    };
    let mode = serde_json::from_value(row["runtimeMode"].clone()).unwrap_or(mode::RuntimeMode::Supervised);
    let mut outcome = match row["agent"].as_str() {
        Some("opencode") if recover => native
            .ok_or_else(|| "opencode_recovery_required".to_owned())
            .and_then(|n| v2::resume(workspace, n, &tid, &row["question"], emit)),
        Some("codex") if recover => Err("codex_recovery_required".into()),
        _ if !recover && !can_dispatch(&row) => Err("access_denied".into()),
        Some("codex") if !recover => {
            let ready = match (native, prepared) {
                (None, None) => codex::prepare(workspace, None, &Value::Null, None, |_| false),
                (Some(_), Some(ready)) if can_dispatch(&row) => Ok(*ready),
                _ => Err("codex_unavailable".into()),
            };
            ready.and_then(|ready| ready.send(&tid, prompt, mode, emit))
        }
        Some("claude") if !recover => claude::run(workspace, native, prompt, &tid, mode, emit),
        Some("opencode") => v2::run(workspace, native, prompt, &tid, mode, || can_dispatch(&row), emit),
        _ => Err("adapter_unavailable".into()),
    };
    // A lost acknowledgement can follow an accepted prompt. Only observe the
    // preassigned native message, never submit the prompt again.
    for delay in [250, 750, 1500] {
        if !matches!(
            outcome.as_ref().err().map(String::as_str),
            Some("opencode_recovery_required" | "codex_recovery_required")
        ) {
            break;
        }
        thread::sleep(std::time::Duration::from_millis(delay));
        let Some(current) = sessions.lock().unwrap().get(&id).cloned() else {
            return;
        };
        let Some(session) = current["native_session_id"].as_str() else {
            break;
        };
        if current["agent"] == "codex" && current["turn_id"] == tid && access::active() {
            let Some(run) = current["native_run_id"].as_str() else {
                break;
            };
            outcome = codex::recover(workspace, session, run);
            continue;
        }
        if current["turn_id"] != tid
            || current["native_message_id"] != format!("msg_{tid}")
            || !access::active()
        {
            break;
        }
        outcome = v2::resume(workspace, session, &tid, &current["question"], emit);
    }
    let (status, reason) =
        match outcome {
            Ok(text) => {
                update(&sessions, &id, |r| {
                    r["restart_blocked"] = json!(false);
                    r["result"] = json!(text);
                    if r["messages"].as_array().unwrap().iter().any(|m| {
                        m["turn_id"] == tid && m["author"] == "Agent" && m["kind"].is_null()
                    }) {
                        return;
                    }
                    r["messages"]
                        .as_array_mut()
                        .unwrap()
                        .push(json!({"author":"Agent","text":text,"turn_id":tid}));
                });
                ("completed", "end_turn")
            }
            Err(e) if e.ends_with("recovery_required") => {
                update(&sessions, &id, |r| {
                    if r["agent"] == "claude" {
                        claude::expire(r);
                    }
                    r["status"] = json!("recovering");
                    r["restart_blocked"] = json!(true)
                });
                return require_recovery(&sessions, events.as_deref(), &id, &tid);
            }
            Err(e) if e.ends_with("cancelled") => ("cancelled", "cancelled"),
            Err(error) => {
                update(&sessions, &id, |r| {
                    r["restart_blocked"] = json!(false);
                    r["unavailable_reason"] = json!(error);
                    r["capabilities"]["continue"] = json!(false)
                });
                ("failed", "failed")
            }
        };
    finish_turn(
        &sessions,
        events.as_deref(),
        &id,
        &tid,
        status,
        Some(reason),
        reason,
    )
}

// Serialize the native reply with form reconciliation. Never hold the registry
// while making an HTTP request or while acquiring the durable event queue.
static FORM_GATE: Mutex<()> = Mutex::new(());

fn question_update(
    sessions: &Sessions,
    events: Option<&events::Events>,
    id: &str,
    tid: &str,
    q: &Value,
) -> bool {
    let Some(request) = q["id"].as_str() else {
        return false;
    };
    let resolved = q["status"] != "pending";
    {
        let mut rows = sessions.lock().unwrap();
        let Some(row) = rows.get_mut(id) else {
            return false;
        };
        if row["turn_id"] != tid {
            return false;
        }
        let previous = &row["question"];
        if previous["id"] == request && previous["status"] != "pending" {
            return true;
        }
        let (kind, author, text) = if resolved {
            (
                "question.resolved",
                q["answered_by"]
                    .as_str()
                    .unwrap_or(if row["agent"] == "claude" {
                        "Agent"
                    } else {
                        "OpenCode"
                    }),
                if q["answer"].is_object() {
                    q["answer"].to_string()
                } else {
                    q["status"].as_str().unwrap_or_default().to_owned()
                },
            )
        } else {
            (
                "question",
                "Agent",
                q["questions"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|field| field["question"].as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            )
        };
        let messages = row["messages"].as_array_mut().unwrap();
        if !messages
            .iter()
            .any(|m| m["kind"] == kind && m["request_id"] == request && m["turn_id"] == tid)
        {
            messages.push(
                json!({"turn_id":tid,"request_id":request,"kind":kind,"author":author,"text":text}),
            );
        }
        row["question"] = q.clone();
        row["question_event_pending"] = json!(true);
    }
    flush_question(sessions, events, id, tid, request, resolved)
}

fn flush_question(
    sessions: &Sessions,
    events: Option<&events::Events>,
    id: &str,
    tid: &str,
    request: &str,
    resolved: bool,
) -> bool {
    if events.is_some_and(|e| e.queue_question(id, tid, request, resolved).is_err()) {
        return false;
    }
    update(sessions, id, |row| {
        row.as_object_mut()
            .unwrap()
            .remove("question_event_pending");
    });
    true
}

impl State {
    pub(super) fn answer_question(&self, args: &Value) -> Value {
        let _gate = FORM_GATE.lock().unwrap();
        let id = args["session_id"].as_str().unwrap_or_default();
        let Some(row) = self.sessions.lock().unwrap().get(id).cloned() else {
            return result(json!("Session not found"), true);
        };
        if !matches!(row["agent"].as_str(), Some("opencode" | "claude"))
            || row["native_adapter"] != true
            || !access::permits("answer_question", args)
            || row["question"]["id"] != args["request_id"]
            || !args["request_id"].is_string()
            || !args["answer"].is_object()
            || args.get("turn_id").is_some_and(|t| t != &row["turn_id"])
        {
            return result(json!({"status":"question_unavailable"}), true);
        }
        if row["question"]["status"] != "pending" {
            return result(json!({"status":"already_resolved"}), true);
        }
        let tid = row["turn_id"].as_str().unwrap_or_default();
        if row["agent"] == "claude" {
            if args["turn_id"] == row["turn_id"]
                && row["status"] == "running"
                && claude::submit(&row, &args["answer"])
            {
                return result(
                    json!({"status":"submitted","request_id":args["request_id"]}),
                    false,
                );
            }
            return result(json!({"status":"answer_not_accepted"}), true);
        }
        match forms::answer(&row, args) {
            Ok(q) if question_update(&self.sessions, self.events.as_deref(), id, tid, &q) => {
                result(q, false)
            }
            _ => result(json!({"status":"answer_not_confirmed"}), true),
        }
    }
}

// The local quit endpoint can already be serving requests during restore.
fn begin_restore(sessions: &Sessions, id: &str) -> bool {
    let mut rows = sessions.lock().unwrap();
    if rows.exiting() { return false; }
    let Some(row) = rows.get_mut(id) else { return false; };
    row["status"] = json!("recovering");
    true
}

pub(super) fn restore(state: &State) {
    // Only resume observation of an identified native turn. Never replay a prompt.
    let rows: Vec<_> = state
        .sessions
        .lock()
        .unwrap()
        .values()
        .filter(|r| {
            r["native_adapter"] == true
                && (matches!(r["agent"].as_str(), Some("opencode" | "codex")) || !queue::waiting(r).is_empty())
                && (r["question_event_pending"] == true
                    || matches!(
                        r["status"].as_str(),
                        Some("pending_confirmation" | "unknown")
                    ))
        })
        .cloned()
        .collect();
    for row in rows {
        let (Some(id), Some(tid)) = (row["session_id"].as_str(), row["turn_id"].as_str()) else {
            continue;
        };
        if row["status"] == "pending_confirmation" && !queue::waiting(&row).is_empty()
            && (!recoverable(&row, tid) || !row["native_session_id"].is_string())
        {
            if !begin_restore(&state.sessions, id) { return; }
            require_recovery(&state.sessions, state.events.as_deref(), id, tid);
            continue;
        }
        if !access::active() {
            continue;
        }
        if row["question_event_pending"] == true {
            let Some(request) = row["question"]["id"].as_str() else {
                continue;
            };
            if !flush_question(
                &state.sessions,
                state.events.as_deref(),
                id,
                tid,
                request,
                row["question"]["status"] != "pending",
            ) {
                continue;
            }
        }
        if state.session_workspace(&row).is_err() || !recoverable(&row, tid)
            || !matches!(
                row["status"].as_str(),
                Some("pending_confirmation" | "unknown")
            )
            || !row["native_session_id"].is_string()
        {
            continue;
        }
        let (id, tid) = (id.to_owned(), tid.to_owned());
        let sessions = state.sessions.clone();
        let events = state.events.clone();
        if !begin_restore(&sessions, &id) { return; }
        thread::spawn(move || execute(sessions, events, id, tid, true, None));
    }
}

fn recoverable(row: &Value, tid: &str) -> bool {
    match row["agent"].as_str() {
        Some("codex") => codex::configured() && row["native_run_id"].is_string(),
        Some("opencode") => v2::configured() && row["native_message_id"] == format!("msg_{tid}"),
        _ => false,
    }
}
impl State {
    pub(super) fn observe_native(&self, args: &Value) -> Value {
        let id = args["session_id"].as_str().unwrap_or_default();
        let _admission = self.admission.lock().unwrap();
        let mut rows = self.sessions.lock().unwrap();
        if rows.exiting() { return result(json!({"status":"app_exiting"}), true); }
        let Some(row) = rows.get_mut(id) else {
            return result(json!("Session not found"), true);
        };
        let tid = row["turn_id"].as_str().unwrap_or_default().to_owned();
        if !matches!(
            row["status"].as_str(),
            Some("unknown" | "pending_confirmation")
        ) || !recoverable(row, &tid)
            || args.get("turn_id").is_some_and(|v| v != &tid)
            || self.session_workspace(row).is_err()
        {
            return result(json!({"status":"recovery_unavailable"}), true);
        }
        row["status"] = json!("recovering");
        let (sessions, events, id) = (self.sessions.clone(), self.events.clone(), id.to_owned());
        let reply = result(
            json!({"session_id":id,"turn_id":tid,"status":"recovering"}),
            false,
        );
        thread::spawn(move || execute(sessions, events, id, tid, true, None));
        reply
    }
}
