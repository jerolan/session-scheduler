use super::*;
use std::sync::LazyLock;

use crate::mode::RuntimeMode;

#[derive(Clone, Copy, Deserialize, Serialize)]
pub enum Ceiling {
    #[serde(rename = "read-only")]
    ReadOnly,
    #[serde(untagged)]
    Mode(RuntimeMode),
}

pub fn managed() -> bool {
    env::var_os("SESSION_SCHEDULER_ENVIRONMENT_FILE").is_some()
}

static LOCAL: LazyLock<Ceiling> = LazyLock::new(|| {
    env::var("SESSION_SCHEDULER_RUNTIME_MODE_CEILING").ok()
        .and_then(|v| serde_json::from_value(json!(v)).ok())
        .unwrap_or(Ceiling::ReadOnly)
});

pub fn policy() -> Value {
    let Some(path) = env::var_os("SESSION_SCHEDULER_ENVIRONMENT_FILE") else {
        return json!({"runtimeModeCeiling":*LOCAL});
    };
    let path = PathBuf::from(path);
    read_policy(&path).unwrap_or(Value::Null)
}

// Missing or malformed policy denies requests but cannot retire subscriptions.
fn read_policy(path: &Path) -> Option<Value> {
    let route: Value = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
    if route["revoked"] == true { return Some(json!({"revoked":true})); }
    let config = &route["connection"];
    let secure_idle = config["mode"] == "secure" && config["idleExpiry"] == true;
    let policy = if secure_idle || matches!(config["mode"].as_str(), Some("open" | "https")) {
        let data = std::fs::read(path.with_file_name("oauth-grant.json")).ok()?;
        let grant: Value = serde_json::from_slice(&data).ok()?;
        if grant["revoked"] == true { return Some(json!({"revoked":true})); }
        if !grant["generation"].is_string() || !grant["grant"].is_string() { return None; }
        if grant["generation"] != config["generation"] {
            config["generation"].as_str()?;
            return Some(json!({"revoked":true}));
        }
        if (secure_idle || !grant["expiresAt"].is_null())
            && grant["expiresAt"].as_i64()? <= chrono::Utc::now().timestamp() {
            return Some(json!({"revoked":true}));
        }
        grant
    } else { route };
    if policy.get("revoked").is_some_and(|r| r != false) { return None; }
    serde_json::from_value::<Ceiling>(policy["runtimeModeCeiling"].clone()).ok()?;
    Some(policy)
}

pub fn authorize(name: &str, args: &Value, caller: Option<&Value>) -> Result<(), &'static str> {
    let policy = policy();
    if let Some(id) = caller {
        if policy["grant"].is_string() && policy["grant"] != *id { return Err("access_denied"); }
    }
    let ceiling: Ceiling = serde_json::from_value(policy["runtimeModeCeiling"].clone())
        .map_err(|_| "access_denied")?;
    if matches!(name, "list_approvals" | "list_workspaces" | "list_sessions" | "inspect_session" | "list_providers" | "confirm_event") {
        return Ok(());
    }
    if matches!(name, "register_workspace" | "remove_workspace") && !matches!(ceiling, Ceiling::Mode(RuntimeMode::FullAccess)) {
        return Err("full_access_required");
    }
    let Ceiling::Mode(maximum) = ceiling else { return Err("read_only"); };
    if matches!(name, "delegate" | "follow_up") {
        let requested = args.get("runtimeMode").ok_or("runtime_mode_required")?;
        let mode: RuntimeMode = serde_json::from_value(requested.clone()).map_err(|_| "invalid_runtime_mode")?;
        if mode > maximum { return Err("runtime_mode_exceeds_ceiling"); }
    }
    Ok(())
}

pub fn permits(name: &str, args: &Value) -> bool {
    authorize(name, args, None).is_ok()
}

pub fn active() -> bool {
    policy()["runtimeModeCeiling"].is_string()
}

pub fn snapshot() -> Value {
    let p = policy();
    let harnesses: Vec<_> = ["opencode", "codex", "claude", "acp"]
        .into_iter()
        .filter(|name| Provider::parse(&json!(name)).is_some_and(Provider::configured))
        .collect();
    let expires = p["expiresAt"].as_i64().and_then(|at| chrono::DateTime::from_timestamp(at, 0))
        .map(|at| at.format("%Y-%m-%d %H:%M UTC").to_string());
    json!({"expiresAt":expires,"runtimeModeCeiling":p["runtimeModeCeiling"],"revoked":p["revoked"]==true,"harnesses":harnesses})
}

pub fn registered(path: &Path) -> bool {
    path.is_absolute() && path.is_dir() && registry().iter().any(|entry| {
        // Rust returns verbatim paths on Windows, including for ordinary drive paths.
        entry.path == path || (cfg!(windows) && entry.path.is_absolute()
            && entry.path.canonicalize().is_ok_and(|p| p == path))
    })
}

#[path = "workspaces.rs"]
mod workspaces;

pub fn registry() -> Vec<workspaces::Workspace> {
    env::var_os("SESSION_SCHEDULER_STATE_DIR")
        .and_then(|dir| workspaces::read(Path::new(&dir)).ok()).unwrap_or_default()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    path: PathBuf,
    name: Option<String>,
}

pub fn change_workspace(tool: &str, args: &Value) -> Value {
    let Ok(Registration { path, name }) = serde_json::from_value(args.clone()) else {
        return result(json!({"status":"invalid_workspace"}), true);
    };
    let remove = tool == "remove_workspace";
    if !path.is_absolute() || (remove && name.is_some()) {
        return result(json!({"status":"invalid_workspace"}), true);
    }
    // A missing directory can still be removed using its listed path.
    let path = if remove {
        path
    } else if let Some(folder) = path.canonicalize().ok().filter(|p| p.is_dir()) {
        folder
    } else {
        return result(json!({"status":"invalid_workspace"}), true);
    };
    let saved = env::var_os("SESSION_SCHEDULER_STATE_DIR").and_then(|dir| {
        workspaces::update(Path::new(&dir), |entries| {
            let index = entries.iter().position(|w| w.path == path);
            if remove { return index.map(|i| entries.remove(i)); }
            if let Some(i) = index { return Some(entries[i].clone()); }
            let name = name.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| {
                path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
            });
            let entry = workspaces::Workspace { name, path };
            entries.push(entry.clone());
            Some(entry)
        }).ok()
    });
    match saved {
        Some(Some(entry)) => result(json!(entry), false),
        Some(None) => result(json!({"status":"workspace_not_registered"}), true),
        None => result(json!({"status":"workspace_registry_unavailable"}), true),
    }
}
