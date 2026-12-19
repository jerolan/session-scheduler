// One local policy per desktop connection. Never accept grants from MCP arguments.
use super::*;
use std::sync::LazyLock;
static WORKSPACES: LazyLock<Mutex<BTreeMap<String, PathBuf>>> = LazyLock::new(Mutex::default);
pub fn scoped() -> bool {
    env::var_os("SESSION_SCHEDULER_ACCESS_FILE").is_some()
}
pub fn policy() -> Value {
    let Some(path) = env::var_os("SESSION_SCHEDULER_ACCESS_FILE") else {
        return json!({"revoked":true});
    };
    let contents = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            let paths = env::var_os("SESSION_SCHEDULER_WORKSPACES").unwrap_or_default();
            let workspaces: Vec<_> = env::split_paths(&paths)
                .filter(|p| p.is_absolute())
                .filter_map(|p| p.into_os_string().into_string().ok())
                .collect();
            return json!({"workspaces":workspaces});
        }
        Err(_) => return json!({"revoked":true}),
    };
    serde_json::from_slice::<Value>(&contents)
        .ok()
        .filter(|p| p.is_object() && p.get("revoked").is_none_or(|v| v == false))
        .unwrap_or_else(|| json!({"revoked":true}))
}
pub fn index(record: &Value) {
    if let (Some(id), Some(path)) = (record["session_id"].as_str(), record["workspace"].as_str()) {
        WORKSPACES.lock().unwrap().insert(id.into(), path.into());
    }
}
pub fn allows_workspace(policy: &Value, path: &Path) -> bool {
    policy["workspaces"].as_array().is_some_and(|paths| {
        paths
            .iter()
            .filter_map(Value::as_str)
            .map(Path::new)
            .any(|p| {
                p.is_absolute()
                    && p.canonicalize()
                        .is_ok_and(|canonical| canonical == path && canonical.is_dir())
            })
    })
}
pub fn allows_session(id: &str) -> bool {
    !scoped()
        || WORKSPACES
            .lock()
            .unwrap()
            .get(id)
            .is_some_and(|p| allows_workspace(&policy(), p))
}
pub fn permits(name: &str, args: &Value) -> bool {
    if !scoped() {
        return true;
    }
    let grant = policy();
    if grant["revoked"] == true {
        return false;
    }
    let session = || args["session_id"].as_str().is_some_and(allows_session);
    match name {
        "list_sessions" | "list_providers" => true,
        "confirm_event" | "inspect_session" => session(),
        "import_session" if args["agent"] == "codex" => {
            args["native_session_id"].as_str().is_some_and(|id| {
                resolve_workspace(args).is_some_and(|path| handoff_in(&grant, id, &path).is_some())
            })
        }
        "delegate" | "import_session" => {
            grant["start"] == true
                && resolve_workspace(args).is_some_and(|p| allows_workspace(&grant, &p))
        }
        "follow_up" | "reconcile_session" | "reconnect_session" => {
            grant["continue"] == true && session()
        }
        "answer_question" => grant["answer"] == true && session(),
        "archive_session" => grant["archive"] == true && session(),
        "cancel_turn" => grant["cancel"] == true && session(),
        _ => false,
    }
}
// Only the local operator can attest release by the previous owner. MCP
// input and a generic workspace grant cannot supply this evidence.
#[derive(Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CodexHandoff {
    workspace: PathBuf,
    pub turn_id: String,
    pub settings: Value,
    continue_session_id: Option<String>,
}

fn handoff_in(grant: &Value, thread: &str, workspace: &Path) -> Option<CodexHandoff> {
    let release: CodexHandoff =
        serde_json::from_value(grant["codex_handoffs"][thread].clone()).ok()?;
    if grant["revoked"] == true
        || !allows_workspace(grant, workspace)
        || !release.workspace.is_absolute()
        || release.workspace.canonicalize().ok()? != workspace
        || release.turn_id.trim().is_empty()
        // Reject old, partial or unrecognized baselines before opening Codex.
        || codex::settings(&release.settings).ok()? != release.settings
    {
        return None;
    }
    Some(release)
}

pub fn codex_handoff(thread: &str, workspace: &Path) -> Option<CodexHandoff> {
    handoff_in(&policy(), thread, workspace)
}

// Only a trusted registry row can bind the second, local grant to a session.
// Never interpret thread IDs or settings supplied with follow_up as authority.
pub fn released_session(row: &Value) -> bool {
    if row["native_adapter"] != true || row["agent"] != "codex" || row["codex_created"] == true {
        return false;
    }
    let (Some(id), Some(thread), Some(workspace)) = (
        row["session_id"].as_str(),
        row["native_session_id"].as_str(),
        row["workspace"].as_str(),
    ) else {
        return false;
    };
    codex_handoff(thread, Path::new(workspace)).is_some_and(|release| {
        release.continue_session_id.as_deref() == Some(id)
            && row["codex_handoff"] == release.turn_id
            && release.settings == row["native_settings"]
    })
}

pub fn snapshot() -> Value {
    let p = policy();
    let harnesses: Vec<_> = ["opencode", "codex", "claude", "acp"]
        .into_iter()
        .filter(|name| Provider::parse(&json!(name)).is_some_and(Provider::configured))
        .collect();
    json!({"start":p["start"]==true,"continue":p["continue"]==true,"answer":p["answer"]==true,"revoked":p["revoked"]==true,"harnesses":harnesses})
}
