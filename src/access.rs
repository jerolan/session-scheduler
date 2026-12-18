// One local policy per desktop connection. Never accept grants from MCP arguments.
use super::*;
use std::sync::LazyLock;
static WORKSPACES: LazyLock<Mutex<BTreeMap<String, PathBuf>>> = LazyLock::new(Mutex::default);
pub fn scoped() -> bool {
    env::var_os("SESSION_SCHEDULER_ACCESS_FILE").is_some()
}
pub fn policy() -> Value {
    env::var_os("SESSION_SCHEDULER_ACCESS_FILE")
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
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
        "list_sessions" => true,
        "inspect_session" => session(),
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
pub fn snapshot() -> Value {
    let p = policy();
    let mut harnesses = Vec::new();
    for (name, keys) in [
        ("opencode", &["V2_URL", "OPENCODE_COMMAND"][..]),
        ("codex", &["CODEX_COMMAND", "ACP_COMMAND"][..]),
        ("claude", &["CLAUDE_COMMAND"][..]),
    ] {
        if keys
            .iter()
            .any(|key| env::var_os(format!("SESSION_SCHEDULER_{key}")).is_some())
        {
            harnesses.push(name);
        }
    }
    json!({"start":p["start"]==true,"continue":p["continue"]==true,"answer":p["answer"]==true,"revoked":p["revoked"]==true,"harnesses":harnesses})
}
