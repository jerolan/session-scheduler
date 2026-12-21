//! ACP continuity is a lease on our own stdio child. A persisted provider ID,
//! even with loadSession support, is not evidence of exclusive ownership.
use super::*;
use local_acp::Client;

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

pub struct Pending {
    client: Lease,
    pool: Pool,
    prompt: String,
    model: Option<String>,
    mode: Value,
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
        Ok(Self { client, pool:pool.clone(), prompt:args["prompt"].as_str().unwrap().to_owned(), model, mode:args["runtimeMode"].clone(), workspace:workspace.to_owned() })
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
            client.prompt(&self.prompt, &mut sent)
        })();
        let live = outcome.is_ok() && client.alive();
        let info = client.info();
        drop(client);
        if !live {
            self.pool.lock().unwrap().remove(id);
        }
        update(&job.sessions, id, |row| {
            describe(row, &info, live);
            match &outcome {
                Ok(text) => {
                    row["result"] = json!(text);
                    row["messages"].as_array_mut().unwrap().push(json!({"author":"Agent","text":text,"turn_id":tid}));
                }
                Err(code) => {
                    row["unavailable_reason"] = json!(code);
                    row["restart_blocked"] = json!(true);
                    if sent { row["status"] = json!("recovering"); }
                }
            }
        });
        if outcome.is_err() && sent {
            require_recovery(&job.sessions, job.events.as_deref(), id, tid);
        } else {
            let (status, reason) = if outcome.is_ok() { ("completed","end_turn") } else { ("failed","failed") };
            finish_turn(&job.sessions, job.events.as_deref(), id, tid, status, Some(reason), reason);
        }
    }
}
