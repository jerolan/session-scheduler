//! Native Codex app-server. A disconnected turn is never replayed.
use serde_json::{json, Value};
use std::{
    io::{BufRead, BufReader, Read, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
    time::{Duration, Instant},
};
const UNAVAILABLE: &str = "codex_unavailable";
const WRITER_ACTIVE: &str = "codex_writer_active";
const RECOVER: &str = "codex_recovery_required";
fn executable() -> Option<PathBuf> {
    std::env::var_os("SESSION_SCHEDULER_CODEX_COMMAND")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute() && p.is_file())
}
pub(crate) fn configured() -> bool {
    executable().is_some()
}
use std::{collections::BTreeMap, sync::{Arc, LazyLock, Mutex}};
type Writer = Arc<Mutex<std::process::ChildStdin>>;
struct Control {
    writer: Writer,
    thread: String,
    turn: String,
    pending: BTreeMap<String, mpsc::Sender<bool>>,
}
static ACTIVE: LazyLock<Mutex<BTreeMap<String, Control>>> = LazyLock::new(Mutex::default);
struct Lease<'a>(&'a str);
impl Drop for Lease<'_> {
    fn drop(&mut self) { ACTIVE.lock().unwrap().remove(self.0); }
}

pub(crate) fn interrupt(tid: &str) -> bool {
    let (writer, request) = {
        let active = ACTIVE.lock().unwrap();
        let Some(live) = active.get(tid) else { return false };
        (live.writer.clone(), json!({"id":5,"method":"turn/interrupt","params":{
            "threadId":live.thread,"turnId":live.turn}}))
    };
    let sent = writeln!(writer.lock().unwrap(), "{request}").is_ok();
    sent
}

// Only a matching acknowledgement on the original writer proves delivery.
pub(crate) fn steer(tid: &str, text: &Value) -> Result<(), &'static str> {
    let id = uuid::Uuid::new_v4().to_string();
    let (tx, rx) = mpsc::channel();
    let (writer, request) = {
        let mut active = ACTIVE.lock().unwrap();
        let live = active.get_mut(tid).ok_or("turn_not_ready")?;
        live.pending.insert(id.clone(), tx);
        (live.writer.clone(), json!({"id":id,"method":"turn/steer","params":{
            "threadId":live.thread,"expectedTurnId":live.turn,"input":[{"type":"text","text":text}]}}))
    };
    writeln!(writer.lock().unwrap(), "{request}").map_err(|_| "steer_unconfirmed")?;
    match rx.recv_timeout(Duration::from_secs(10)) {
        Ok(true) => Ok(()),
        Ok(false) => Err("steer_rejected"),
        Err(_) => Err("steer_unconfirmed"),
    }
}

struct Server {
    child: Child,
    writer: std::sync::Arc<std::sync::Mutex<std::process::ChildStdin>>,
    input: Receiver<Value>,
}
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Server {
    fn open(workspace: &Path) -> Result<Self, String> {
        let mut command = Command::new(executable().ok_or(UNAVAILABLE)?);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        for (key, _) in std::env::vars_os() {
            let name = key.to_string_lossy().to_ascii_uppercase();
            if name.starts_with("SESSION_SCHEDULER_")
                || name.starts_with("SCHEDULER_DESKTOP_")
                || name.starts_with("CONTROL_PLANE_")
                || name == "OPENAI_ADMIN_KEY"
            {
                command.env_remove(key);
            }
        }
        let mut child = command
            .arg("app-server")
            .current_dir(workspace)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| UNAVAILABLE)?;
        let mut stream = BufReader::new(child.stdout.take().unwrap());
        let (tx, input) = mpsc::sync_channel(16);
        std::thread::spawn(move || loop {
            let mut line = String::new();
            if (&mut stream)
                .take(16 * 1024 * 1024)
                .read_line(&mut line)
                .is_err()
                || !line.ends_with('\n')
            {
                break;
            }
            let Ok(msg) = serde_json::from_str(&line) else {
                break;
            };
            if tx.send(msg).is_err() {
                break;
            }
        });
        let writer = std::sync::Arc::new(std::sync::Mutex::new(child.stdin.take().unwrap()));
        let mut server = Self { child, input, writer };
        server.call(
            1,
            "initialize",
            json!({"clientInfo":{"name":"session-scheduler","version":env!("CARGO_PKG_VERSION")}}),
        )?;
        server.send(json!({"method":"initialized","params":{}}))?;
        Ok(server)
    }
    fn send(&mut self, msg: Value) -> Result<(), String> {
        writeln!(self.writer.lock().unwrap(), "{msg}").map_err(|_| RECOVER.into())
    }
    fn next(&self, deadline: Instant) -> Result<Value, String> {
        let msg = self
            .input
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .map_err(|_| RECOVER)?;
        // Never turn a native approval or input request into a synthetic response.
        if msg["method"].is_string() && !msg["id"].is_null() {
            return Err(if msg["method"] == "item/tool/requestUserInput" {
                "codex_question_unavailable"
            } else {
                RECOVER
            }
            .into());
        }
        Ok(msg)
    }
    fn call(&mut self, id: u32, method: &str, params: Value) -> Result<Value, String> {
        self.send(json!({"id":id,"method":method,"params":params}))?;
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let mut msg = self.next(deadline)?;
            if msg["id"] == id {
                // Codex 0.171.0 maps writer_lock WouldBlock to InvalidRequest.
                // Match only the requested thread. Never return native error text.
                if method == "thread/resume"
                    && msg.get("result").is_none()
                    && msg["error"]["code"] == -32600
                    && params["threadId"].as_str().is_some_and(|thread| {
                        msg["error"]["message"]
                            == format!("thread {thread} already has an active writer")
                    })
                {
                    return Err(WRITER_ACTIVE.into());
                }
                return if msg["result"].is_object() {
                    Ok(msg["result"].take())
                } else {
                    Err(UNAVAILABLE.into())
                };
            }
        }
    }
    fn follow(&self, tid: &str, thread: &str, turn: &str, mut emit: impl FnMut(Value) -> bool) -> Result<String, String> {
        let deadline = Instant::now() + Duration::from_secs(3600);
        let mut answer = None;
        let mut changes = std::collections::BTreeMap::new();
        let mut pending = std::collections::BTreeMap::new();
        loop {
            let event = self.input.recv_timeout(deadline.saturating_duration_since(Instant::now())).map_err(|_| RECOVER)?;
            if event["method"].is_null() {
                if let Some(id) = event["id"].as_str() {
                    if let Some(reply) = ACTIVE.lock().unwrap().get_mut(tid).and_then(|c| c.pending.remove(id)) {
                        let _ = reply.send(event["result"]["turnId"] == turn);
                    }
                }
                continue;
            }
            let p = &event["params"];
            if p["threadId"] != thread {
                continue;
            }
            if event["method"].is_string() && !event["id"].is_null() {
                if p["turnId"] != turn { return Err(RECOVER.into()); }
                let mut action = p.clone();
                let mut decisions = vec!["once","reject"];
                let permissions = event["method"] == "item/permissions/requestApproval";
                match event["method"].as_str() {
                    Some("item/tool/requestUserInput") => return Err("codex_question_unavailable".into()),
                    Some("item/commandExecution/requestApproval") => {
                        if let Some(offered) = p["availableDecisions"].as_array() {
                            decisions = [("accept","once"), ("decline","reject"), ("acceptForSession","always")]
                                .into_iter()
                                .filter_map(|(native, choice)| offered.iter().any(|v| v == native).then_some(choice))
                                .collect();
                            if decisions.is_empty() { return Err(RECOVER.into()); }
                        } else {
                            decisions.push("always");
                        }
                    }
                    Some("item/fileChange/requestApproval") => {
                        action["kind"] = json!("fileChange");
                        if let Some(files) = changes.get(&p["itemId"].to_string()) {
                            action["changes"] = Value::clone(files);
                        }
                        decisions.push("always");
                    }
                    Some("item/permissions/requestApproval") if p["permissions"].is_object() => {
                        action["kind"] = json!("permissions");
                        decisions.push("always");
                    }
                    _ => return Err(RECOVER.into()),
                }
                let writer = self.writer.clone();
                let id = event["id"].clone();
                let key = id.to_string();
                let requested = p["permissions"].clone();
                let request = crate::approvals::Request::open(action, decisions, move |choice, _| {
                    let decision = match choice { "once" => "accept", "always" => "acceptForSession", _ => "decline" };
                    let result = if permissions {
                        let grants = if choice == "reject" { json!({}) } else { requested };
                        let scope = if choice == "always" { "session" } else { "turn" };
                        json!({"permissions":grants,"scope":scope})
                    } else { json!({"decision":decision}) };
                    let reply = json!({"id":id,"result":result});
                    writeln!(writer.lock().unwrap(), "{reply}").map_err(|_| "approval_delivery_failed")?;
                    Ok(false)
                });
                if !emit(request.patch()) { return Err(RECOVER.into()); }
                pending.insert(key, request);
                continue;
            }
            match event["method"].as_str() {
                Some("item/started") if p["turnId"] == turn && p["item"]["type"] == "fileChange" => {
                    changes.insert(p["item"]["id"].to_string(), p["item"]["changes"].clone());
                }
                Some("serverRequest/resolved") => { pending.remove(&p["requestId"].to_string()); }
                Some("item/completed")
                    if p["turnId"] == turn
                        && p["item"]["type"] == "agentMessage"
                        && p["item"]["phase"] != "commentary" =>
                {
                    answer = p["item"]["text"].as_str().map(str::to_owned);
                }
                Some("turn/completed") if p["turn"]["id"] == turn => {
                    return match p["turn"]["status"].as_str() {
                        Some("completed") => answer.ok_or_else(|| UNAVAILABLE.into()),
                        Some("interrupted") => Err("codex_cancelled".into()),
                        Some("failed") => Err("codex_failed".into()),
                        _ => Err(RECOVER.into()),
                    }
                }
                _ => {}
            }
        }
    }
}
pub(crate) fn settings(reply: &Value) -> Result<Value, String> {
    if !reply["model"].is_string()
        || !reply["modelProvider"].is_string()
        || !reply["sandbox"]["type"].is_string()
        || reply["approvalPolicy"].is_null()
    {
        return Err(UNAVAILABLE.into());
    }
    let mut snapshot = json!({});
    for key in [
        "model",
        "modelProvider",
        "sandbox",
        "approvalPolicy",
        "approvalsReviewer",
        "reasoningEffort",
        "serviceTier",
        "disabledPluginIds",
        "activePermissionProfile",
    ] {
        snapshot[key] = reply[key].clone();
    }
    Ok(snapshot)
}
// Only a validated, still-open app-server can dispatch the continuation.
pub(crate) struct Ready {
    server: Server,
    thread: String,
    snapshot: Value,
}

pub(crate) fn prepare(
    workspace: &Path,
    native: Option<&str>,
    expected: &Value,
    previous_mode: Option<crate::mode::RuntimeMode>,
    authorized: impl Fn(&str) -> bool,
) -> Result<Ready, String> {
    let mut server = Server::open(workspace)?;
    let cwd = workspace.to_str().ok_or(UNAVAILABLE)?;
    #[cfg(windows)]
    let cwd = cwd.strip_prefix(r"\\?\").unwrap_or(cwd);
    let reply = match native {
        Some(id) => server.resume(workspace, id, authorized)?.0,
        None => server.call(2, "thread/start", json!({"cwd":cwd}))?,
    };
    check_workspace(workspace, &reply["cwd"])?;
    check_workspace(workspace, &reply["thread"]["cwd"])?;
    let thread = reply["thread"]["id"]
        .as_str()
        .ok_or(UNAVAILABLE)?
        .to_owned();
    let snapshot = settings(&reply)?;
    if native.is_some() && expected != &snapshot {
        // Some app-server versions restore the last turn's overrides. Others
        // retain the configured sandbox/profile and restore just the reviewer.
        let mode = previous_mode.ok_or("codex_settings_changed")?;
        let policy = turn_policy(mode);
        let mut restored = expected.clone();
        restored["approvalPolicy"] = policy["approvalPolicy"].clone();
        restored["approvalsReviewer"] = policy["approvalsReviewer"].clone();
        if restored != snapshot {
            restored["sandbox"] = policy["sandboxPolicy"].clone();
            restored["activePermissionProfile"] = Value::Null;
            if restored != snapshot {
                return Err("codex_settings_changed".into());
            }
        }
    }
    Ok(Ready {
        server,
        thread,
        snapshot: if native.is_some() { expected.clone() } else { snapshot },
    })
}

fn turn_policy(mode: crate::mode::RuntimeMode) -> Value {
    use crate::mode::RuntimeMode::*;
    let workspace = json!({"type":"workspaceWrite","writableRoots":[],"networkAccess":false,
                           "excludeSlashTmp":false,"excludeTmpdirEnvVar":false});
    let (sandbox, approval, reviewer) = match mode {
        Supervised => (json!({"type":"readOnly","networkAccess":false}), "untrusted", "user"),
        AutoAcceptEdits => (workspace, "on-request", "user"),
        Auto => (workspace, "on-request", "auto_review"),
        FullAccess => (json!({"type":"dangerFullAccess"}), "never", "user"),
    };
    json!({"sandboxPolicy":sandbox,"approvalPolicy":approval,"approvalsReviewer":reviewer})
}

impl Ready {
    pub(crate) fn send(
        mut self,
        tid: &str,
        prompt: &str,
        mode: crate::mode::RuntimeMode,
        mut emit: impl FnMut(Value) -> bool,
    ) -> Result<String, String> {
        let thread = &self.thread;
        let snapshot = &self.snapshot;
        if !emit(json!({"native_session_id":thread,"native_settings":snapshot})) {
            return Err("codex_cancelled".into());
        }
        let mut params = turn_policy(mode);
        params["threadId"] = json!(thread);
        params["input"] = json!([{"type":"text","text":prompt}]);
        let started = self.server.call(4, "turn/start", params)?;
        let turn = started["turn"]["id"].as_str().ok_or(RECOVER)?;
        ACTIVE.lock().unwrap().insert(tid.into(), Control {
            writer:self.server.writer.clone(), thread:thread.clone(), turn:turn.into(), pending:BTreeMap::new(),
        });
        let _lease = Lease(tid);
        if !emit(json!({"native_run_id":turn})) {
            return Err(RECOVER.into());
        }
        self.server.follow(tid, thread, turn, emit)
    }
}

fn check_workspace(workspace: &Path, cwd: &Value) -> Result<(), String> {
    let path = Path::new(cwd.as_str().ok_or(UNAVAILABLE)?);
    if !path.is_absolute()
        || path.canonicalize().map_err(|_| UNAVAILABLE)?
            != workspace.canonicalize().map_err(|_| UNAVAILABLE)?
    {
        return Err(UNAVAILABLE.into());
    }
    Ok(())
}

// A cold reader can project an in-progress turn as interrupted. Terminal
// labels alone are not durable evidence of completion or authority to resume.
fn check_thread<'a>(workspace: &Path, id: &str, thread: &'a Value) -> Result<&'a str, String> {
    check_workspace(workspace, &thread["cwd"])?;
    if thread["id"] != id
        || thread["ephemeral"] != false
        || !matches!(
            thread["status"]["type"].as_str(),
            Some("idle" | "notLoaded")
        )
    {
        return Err(UNAVAILABLE.into());
    }
    let turns = thread["turns"].as_array().ok_or(UNAVAILABLE)?;
    let mut seen = std::collections::HashSet::new();
    for turn in turns {
        let tid = turn["id"].as_str().ok_or(UNAVAILABLE)?;
        let closed = turn["completedAt"].as_u64().ok_or(UNAVAILABLE)?;
        if tid.trim().is_empty()
            || !seen.insert(tid)
            || closed == 0
            || (!turn["startedAt"].is_null()
                && !turn["startedAt"].as_u64().is_some_and(|t| t <= closed))
            || !matches!(
                turn["status"].as_str(),
                Some("completed" | "interrupted" | "failed")
            )
            || turn["itemsView"] != "full"
            || !turn["items"].is_array()
        {
            return Err(UNAVAILABLE.into());
        }
    }
    turns
        .last()
        .and_then(|t| t["id"].as_str())
        .ok_or_else(|| UNAVAILABLE.into())
}

impl Server {
    // thread/read includes archived threads and has no archived flag. Require
    // positive, ID-scoped evidence before attaching. Never change archive state.
    fn check_resume_index(&mut self, id: &str, cwd: &Value) -> Result<(), String> {
        const UNKNOWN: &str = "codex_index_unverified";
        for (request, archived) in [(5, false), (6, true)] {
            let page = self.call(request, "thread/list", json!({
                "includedThreadIds":[id], "cwd":cwd, "archived":archived,
                "useStateDbOnly":true, "currentAccountOnly":true,
                "modelProviders":[], "sourceKinds":["cli","vscode","exec","appServer","unknown"]
            })).map_err(|_| UNKNOWN)?;
            if !page["nextCursor"].is_null() {
                return Err(UNKNOWN.into());
            }
            match page["data"].as_array().ok_or(UNKNOWN)?.as_slice() {
                [] if !archived => continue,
                [entry] if entry["id"] == id && entry["cwd"] == *cwd => {
                    return if archived {
                        Err("codex_thread_archived".into())
                    } else {
                        Ok(())
                    };
                }
                _ => return Err(UNKNOWN.into()),
            }
        }
        Err(UNKNOWN.into())
    }

    fn resume(
        &mut self,
        workspace: &Path,
        id: &str,
        authorized: impl Fn(&str) -> bool,
    ) -> Result<(Value, Value), String> {
        let read = self
            .call(2, "thread/read", json!({"threadId":id,"includeTurns":true}))
            .map_err(|_| "codex_read_failed")?;
        let before = &read["thread"];
        let head = check_thread(workspace, id, before).map_err(|_| "codex_read_invalid")?;
        if !before["model"].is_string() || !before["modelProvider"].is_string() {
            return Err("codex_settings_unavailable".into());
        }
        if !authorized(head) {
            return Err("access_denied".into());
        }
        self.check_resume_index(id, &before["cwd"])?;
        if !authorized(head) {
            return Err("access_denied".into());
        }
        let reply = self
            .call(3, "thread/resume", json!({"threadId":id}))
            .map_err(|reason| match reason.as_str() {
                WRITER_ACTIVE => WRITER_ACTIVE,
                _ => "codex_resume_failed",
            })?;
        let after = &reply["thread"];
        let resumed = check_thread(workspace, id, after).map_err(|_| "codex_resume_invalid")?;
        if after["status"]["type"] != "idle" {
            return Err("codex_not_idle".into());
        }
        if resumed != head || after["turns"] != before["turns"] {
            return Err("codex_history_changed".into());
        }
        if !authorized(head) {
            return Err("access_denied".into());
        }
        check_workspace(workspace, &reply["cwd"]).map_err(|_| "codex_workspace_changed")?;
        if before["model"] != reply["model"] || before["modelProvider"] != reply["modelProvider"] {
            return Err("codex_settings_changed".into());
        }
        Ok((reply, read))
    }
}

pub(crate) fn inspect(
    workspace: &Path,
    native: &str,
    authorized: impl Fn(&str) -> bool,
) -> Result<(Vec<Value>, Value, String), String> {
    let (reply, read) = Server::open(workspace)
        .map_err(|_| "codex_start_failed")?
        .resume(workspace, native, authorized)?;
    let mut messages = vec![];
    for turn in read["thread"]["turns"].as_array().ok_or(UNAVAILABLE)? {
        for item in turn["items"].as_array().ok_or(UNAVAILABLE)? {
            match item["type"].as_str() {
                Some("userMessage") => {
                    let text = item["content"]
                        .as_array()
                        .ok_or(UNAVAILABLE)?
                        .iter()
                        .filter(|v| v["type"] == "text")
                        .filter_map(|v| v["text"].as_str())
                        .collect::<Vec<_>>()
                        .join("\n");
                    if !text.is_empty() {
                        messages.push(json!({"author":"User","text":text}));
                    }
                }
                Some("agentMessage") if item["text"].is_string() => {
                    messages.push(json!({"author":"Agent","text":item["text"]}))
                }
                _ => {}
            }
        }
    }
    Ok((
        messages,
        settings(&reply).map_err(|_| "codex_settings_unavailable")?,
        check_thread(workspace, native, &read["thread"])?.to_owned(),
    ))
}

pub(crate) fn recover(workspace: &Path, id: &str, turn: &str) -> Result<String, String> {
    let read = Server::open(workspace)
        .and_then(|mut server| {
            server.call(2, "thread/read", json!({"threadId":id,"includeTurns":true}))
        })
        .map_err(|_| RECOVER)?;
    let thread = &read["thread"];
    check_thread(workspace, id, thread).map_err(|_| RECOVER)?;
    let record = thread["turns"]
        .as_array()
        .ok_or(RECOVER)?
        .iter()
        .find(|item| item["id"] == turn)
        .ok_or(RECOVER)?;
    match record["status"].as_str() {
        Some("completed") => record["items"]
            .as_array()
            .ok_or(RECOVER)?
            .iter()
            .rev()
            .find(|item| item["type"] == "agentMessage" && item["phase"] != "commentary")
            .and_then(|item| item["text"].as_str())
            .map(str::to_owned)
            .ok_or_else(|| RECOVER.into()),
        Some("failed") => Err("codex_failed".into()),
        Some("interrupted") => Err("codex_cancelled".into()),
        _ => Err(RECOVER.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secondary_reader_requires_a_durable_close_before_resumption() {
        let cwd = std::env::current_dir().unwrap();
        let mut thread = json!({
            "id":"existing", "cwd":cwd, "ephemeral":false, "status":{"type":"notLoaded"},
            "turns":[
                {"id":"previous","status":"completed","startedAt":1,"completedAt":2,"itemsView":"full","items":[]},
                {"id":"latest","status":"interrupted","startedAt":3,"completedAt":null,"itemsView":"full","items":[]}
            ]
        });
        assert!(check_thread(&cwd, "existing", &thread).is_err());
        thread["status"]["type"] = json!("idle");
        assert!(check_thread(&cwd, "existing", &thread).is_err());
        thread["turns"][1]["completedAt"] = json!(4);
        assert_eq!(check_thread(&cwd, "existing", &thread).unwrap(), "latest");
        thread["status"]["type"] = json!("active");
        assert!(check_thread(&cwd, "existing", &thread).is_err());
    }
}
