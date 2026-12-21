//! ACP continuity is a lease on our own stdio child. A persisted provider ID,
//! even with loadSession support, is not evidence of exclusive ownership.
use super::*;
use local_acp::Client;
use std::sync::{LazyLock, mpsc::SyncSender};
static ACTIVE: LazyLock<Mutex<BTreeMap<String, (SyncSender<Value>, bool)>>> = LazyLock::new(Mutex::default);

pub(crate) fn active(tid: &str) -> bool {
    ACTIVE.lock().unwrap().contains_key(tid)
}

pub fn interrupt(tid: &str, session: &Value) -> bool {
    let mut active = ACTIVE.lock().unwrap();
    let Some((tx, sent)) = active.get_mut(tid) else { return false };
    *sent = tx.try_send(json!({
        "jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}
    })).is_ok();
    *sent
}
use crate::mode::RuntimeMode;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    executable: PathBuf,
    #[serde(default)]
    args: Vec<String>,
}

pub fn command() -> Option<Command> {
    let mut cmd: Command = serde_json::from_str(&env::var("SESSION_SCHEDULER_LOCAL_ACP").ok()?).ok()?;
    if !cmd.executable.is_absolute() || cmd.args.iter().any(|s| s.contains('\0')) {
        return None;
    }
    cmd.executable = cmd.executable.canonicalize().ok()?;
    #[cfg(windows)]
    if !cmd.executable.extension()?.eq_ignore_ascii_case("exe") { return None; }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if cmd.executable.metadata().ok()?.permissions().mode() & 0o111 == 0 { return None; }
    }
    cmd.executable.is_file().then_some(cmd)
}

type Lease = Arc<Mutex<Client>>;
pub type Pool = Arc<Mutex<BTreeMap<String, (Lease, local_acp::Stop)>>>;

pub fn version(pool: &Pool) -> Option<String> {
    let clients = pool.lock().unwrap();
    let mut versions = BTreeSet::new();
    for (client, _) in clients.values() {
        if let Ok(lease) = client.try_lock() {
            if let Some(v) = lease.info()["version"].as_str() { versions.insert(v.to_owned()); }
        }
    }
    if versions.len() == 1 { versions.pop_first() } else { None }
}

pub fn shutdown(pool: &Pool) {
    for (_, (_, stop)) in std::mem::take(&mut *pool.lock().unwrap()) {
        stop.terminate();
    }
}

// Both MCP and Rune project the same observation. Never block a read behind
// an active prompt or assume that the last saved model is still in effect.
pub fn refresh(pool: &Pool, row: &mut Value) {
    if row["agent"] != "acp" || row["status"] != "completed" { return; }
    let Some(id) = row["session_id"].as_str().map(str::to_owned) else { return; };
    let mut clients = pool.lock().unwrap();
    if let Some((client, _)) = clients.get(&id) {
        let Ok(mut lease) = client.try_lock() else { return; };
        if lease.alive() {
            describe(row, &lease.info(), true);
            return;
        }
    }
    clients.remove(&id);
    row["capabilities"]["continue"] = json!(false);
    row["capabilities"]["change_model"] = json!(false);
    row["options_source"] = json!("last_observed");
}

pub fn applied_mode(args: &Value) -> RuntimeMode {
    let requested = serde_json::from_value(args["runtimeMode"].clone()).expect("authorized runtime mode");
    if requested == RuntimeMode::Auto { RuntimeMode::Supervised } else { requested }
}

pub struct Pending {
    client: Lease,
    pool: Pool,
    prompt: String,
    model: Option<String>,
    mode: RuntimeMode,
    workspace: PathBuf,
}

fn describe(row: &mut Value, info: &Value, live: bool) {
    let mut caps = Provider::Acp.capabilities();
    caps.follow = live;
    caps.change_model = live && info["can_set_model"] == true;
    row["capabilities"] = json!(caps);
    row["options_source"] = json!(if live { "negotiated" } else { "last_observed" });
    row["protocol_version"] = info["protocol_version"].clone();
    row["version"] = info["version"].clone();
    row["models"] = info["models"].clone();
    row["effective_options"] = json!({"model":info["model"],"effort":null,"mode":null});
}

impl Pending {
    pub fn prepare(pool: &Pool, row: &mut Value, args: &Value, workspace: &Path, follow: bool) -> Result<Self, &'static str> {
        let id = row["session_id"].as_str().unwrap();
        let client = if follow {
            pool.lock().unwrap().get(id).map(|(c,_)| c.clone()).ok_or("acp_ownership_unverified")?
        } else {
            let cmd = command().ok_or("adapter_unavailable")?;
            Arc::new(Mutex::new(Client::open(&cmd.executable, &cmd.args, workspace)?))
        };
        let info = {
            let mut lease = client.try_lock().map_err(|_| "acp_busy")?;
            if !lease.alive() { return Err("acp_ownership_unverified"); }
            lease.info()
        };
        if follow && row["native_session_id"] != info["session_id"] {
            return Err("acp_ownership_unverified");
        }
        let model = args["options"]["model"].as_str().map(str::to_owned);
        if let Some(value) = &model {
            if info["can_set_model"] != true || !info["models"].as_array().is_some_and(|ids| ids.iter().any(|v| v == value)) {
                return Err("unsupported_option");
            }
        }
        row["native_session_id"] = info["session_id"].clone();
        describe(row, &info, true);
        Ok(Self { client, pool:pool.clone(), prompt:args["prompt"].as_str().unwrap().to_owned(), model, mode:applied_mode(args), workspace:workspace.to_owned() })
    }

    pub fn register(&self, id: &str) {
        let stop = self.client.lock().unwrap().stop_handle();
        self.pool.lock().unwrap().insert(id.to_owned(), (self.client.clone(), stop));
    }

    pub fn execute(self, job: &Launch) {
        let id = &job.id;
        let tid = &job.turn_id;
        let mut client = self.client.lock().unwrap();
        let allowed = || {
            access::registered(&self.workspace)
                && access::permits("delegate", &json!({"runtimeMode":self.mode}))
        };
        let mut sent = false;
        let outcome = (|| {
            if !allowed() { return Err("access_denied"); }
            if let Some(model) = self.model.as_deref() {
                client.set_model(model)?;
                if client.info()["model"] != model { return Err("acp_model_unconfirmed"); }
                update(&job.sessions,id,|row| describe(row,&client.info(),true));
            }
            if !allowed() { return Err("access_denied"); }
            let writer = client.permission_writer()?;
            let mut approvals = Permissions::new(job.events.as_deref(), id, tid);
            client.prompt(&self.prompt, &mut sent, || {
                ACTIVE.lock().unwrap().insert(tid.to_string(), (writer.clone(),false));
                || ACTIVE.lock().unwrap().get(tid).is_some_and(|(_, sent)| *sent)
            }, |frame| {
                let writer = writer.clone();
                approvals.handle(self.mode, &self.workspace, frame, move |reply| writer.try_send(reply).is_ok())
            })
        })();
        ACTIVE.lock().unwrap().remove(tid.as_str());
        let cancelled = outcome == Err(local_acp::CANCELLED);
        let live = (cancelled || outcome.is_ok()) && client.alive();
        let info = client.info();
        drop(client);
        if !live {
            self.pool.lock().unwrap().remove(id);
        }
        update(&job.sessions, id, |row| {
            describe(row, &info, live);
            row["permission_pending"] = json!(false);
            match &outcome {
                Ok(text) => {
                    row["result"] = json!(text);
                    row["messages"].as_array_mut().unwrap().push(json!({"author":"Agent","text":text,"turn_id":tid}));
                }
                Err(_) if cancelled => (),
                Err(code) => {
                    row["unavailable_reason"] = json!(code);
                    row["restart_blocked"] = json!(true);
                    if sent { row["status"] = json!("recovering"); }
                }
            }
        });
        if cancelled {
            finish_turn(&job.sessions, job.events.as_deref(), id, tid, "cancelled", Some("cancelled"), "cancelled");
        } else if outcome.is_err() && sent {
            require_recovery(&job.sessions, job.events.as_deref(), id, tid);
        } else {
            let (status, reason) = if outcome.is_ok() { ("completed","end_turn") } else { ("failed","failed") };
            finish_turn(&job.sessions, job.events.as_deref(), id, tid, status, Some(reason), reason);
        }
    }
}

// The prompt owns its outstanding replies, including when the agent ends
// the turn or disconnects before Dot answers.
pub struct Permissions<'a> {
    events: Option<&'a events::Events>,
    session: &'a str,
    turn: &'a str,
    requests: Vec<approvals::Request>,
}

impl<'a> Permissions<'a> {
    pub fn new(events: Option<&'a events::Events>, session: &'a str, turn: &'a str) -> Self {
        Self { events, session, turn, requests: Vec::new() }
    }

    pub fn handle(&mut self, mode: RuntimeMode, workspace: &Path, frame: &Value,
                  send: impl FnOnce(Value) -> bool + Send + 'static) -> Option<Value> {
        let params = &frame["params"];
        if let Some(outcome) = permission(mode, workspace, params) { return Some(outcome); }
        let mut options = BTreeMap::new();
        if let Some(list) = params["options"].as_array() {
            for option in list {
                let choice = match option["kind"].as_str() {
                    Some("allow_once") => "once",
                    Some("allow_always") => "always",
                    Some("reject_once") => "reject",
                    _ => continue,
                };
                if let Some(id) = option["optionId"].as_str().filter(|s| !s.is_empty()) {
                    options.insert(choice, id.to_owned());
                }
            }
        }
        let mut choices: Vec<_> = options.keys().copied().collect();
        if !options.contains_key("reject") { choices.push("reject"); }
        let id = frame["id"].clone();
        let request = approvals::Request::open(params["toolCall"].clone(), choices, move |decision, _| {
            let outcome = match options.get(decision) {
                Some(option) => json!({"outcome":"selected","optionId":option}),
                None => json!({"outcome":"cancelled"}),
            };
            if !send(json!({"jsonrpc":"2.0","id":id,"result":{"outcome":outcome}})) {
                return Err("approval_delivery_failed");
            }
            Ok(false)
        });
        let key = request.id();
        approvals::bind(key, self.session, self.turn);
        if self.events.is_some_and(|e| e.queue_approval(self.session,self.turn,key).is_err()) {
            return Some(json!({"outcome":"cancelled"}));
        }
        self.requests.push(request);
        None
    }
}

// Only Full access may automatically choose a persistent grant.
fn permission(mode: RuntimeMode, workspace: &Path, params: &Value) -> Option<Value> {
    let tool = &params["toolCall"];
    let kind = tool["kind"].as_str();
    let allow = mode == RuntimeMode::FullAccess || matches!(kind, Some("read" | "search" | "think"))
        || (mode == RuntimeMode::AutoAcceptEdits && kind == Some("edit") && workspace_edit(workspace, tool));
    if allow {
        for kind in ["allow_once", "allow_always"] {
            if let Some(option) = params["options"].as_array().and_then(|options| options.iter().find(|o|
                o["kind"] == kind && o["optionId"].as_str().is_some_and(|id| !id.is_empty()))) {
                if kind == "allow_always" && mode != RuntimeMode::FullAccess { return None; }
                return Some(json!({"outcome":"selected","optionId":option["optionId"]}));
            }
        }
    } else if kind.is_some() || tool["toolCallId"].is_string() || tool["title"].is_string() {
        return None;
    }
    Some(json!({"outcome":"cancelled"}))
}

fn workspace_edit(workspace: &Path, tool: &Value) -> bool {
    let mut paths = Vec::new();
    for field in ["locations", "content"] {
        if tool[field].is_null() { continue; }
        let Some(entries) = tool[field].as_array() else { return false; };
        for entry in entries {
            if field == "content" && (entry["type"] != "diff" || !entry["changes"].is_null()) { return false; }
            paths.push(&entry["path"]);
        }
    }
    for key in ["path", "filePath", "file_path"] {
        if let Some(value) = tool["rawInput"].get(key) { paths.push(value); }
    }
    !paths.is_empty() && paths.iter().all(|value| {
        let Some(name) = value.as_str().filter(|s| !s.is_empty()) else { return false; };
        let path = workspace.join(name);
        let resolved = match path.symlink_metadata() {
            Ok(_) => path.canonicalize(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && path.file_name().is_some() => {
                let Some(parent) = path.parent() else { return false; };
                parent.canonicalize()
            }
            Err(_) => return false,
        };
        resolved.is_ok_and(|p| p.starts_with(workspace))
    })
}
