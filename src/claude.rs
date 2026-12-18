//! Claude Code print mode. An explicit session UUID is persisted before submission.
//! No interactive permission channel or structured question replies in this mode.
use serde_json::{json, Value};
use std::{
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use uuid::Uuid;

const UNAVAILABLE: &str = "claude_unavailable";
const RECOVER: &str = "claude_recovery_required";

fn executable() -> Option<PathBuf> {
    let path = PathBuf::from(std::env::var_os("SESSION_SCHEDULER_CLAUDE_COMMAND")?);
    #[cfg(windows)]
    if !path.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if path.metadata().ok()?.permissions().mode() & 0o111 == 0 {
            return None;
        }
    }
    (path.is_absolute() && path.is_file()).then_some(path)
}

pub(crate) fn configured() -> bool {
    executable().is_some()
}

pub(crate) fn run(
    workspace: &Path,
    native: Option<&str>,
    prompt: &str,
    turn_id: &str,
    mut emit: impl FnMut(Value) -> bool,
) -> Result<String, String> {
    let exe = executable().ok_or(UNAVAILABLE)?;
    let id = native.unwrap_or(turn_id);
    if Uuid::parse_str(id).map(|u| u.to_string()).as_deref() != Ok(id) {
        return Err(UNAVAILABLE.into());
    }
    let mut cmd = Command::new(exe);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    }
    for (key, _) in std::env::vars_os() {
        let name = key.to_string_lossy().to_ascii_uppercase();
        if name.starts_with("SESSION_SCHEDULER_") || name.starts_with("SCHEDULER_DESKTOP_") {
            cmd.env_remove(key);
        }
    }
    cmd.current_dir(workspace)
        .args([
            "-p",
            "--output-format",
            "json",
            "--tools",
            "",
            "--strict-mcp-config",
            "--disallowedTools",
            "mcp__*",
            "--disable-slash-commands",
        ])
        .args([
            if native.is_some() {
                "--resume"
            } else {
                "--session-id"
            },
            id,
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if !emit(json!({"native_session_id":id})) {
        return Err("claude_cancelled".into());
    }
    let mut child = cmd.spawn().map_err(|_| UNAVAILABLE)?;
    if child
        .stdin
        .take()
        .unwrap()
        .write_all(prompt.as_bytes())
        .is_err()
    {
        let _ = child.kill();
        let _ = child.wait();
        return Err(RECOVER.into());
    }
    let out = child.wait_with_output().map_err(|_| RECOVER)?;
    let result: Value = serde_json::from_slice(&out.stdout).map_err(|_| RECOVER)?;
    if result["type"] == "result" && result["session_id"] == id && result["is_error"] == true {
        return Err("claude_failed".into());
    }
    if !out.status.success()
        || result["type"] != "result"
        || result["session_id"] != id
        || result["subtype"] != "success"
        || result["is_error"] != false
    {
        return Err(RECOVER.into());
    }
    if result["permission_denials"]
        .as_array()
        .is_some_and(|denials| denials.iter().any(|d| d["tool_name"] == "AskUserQuestion"))
    {
        return Err("claude_question_unavailable".into());
    }
    Ok(result["result"].as_str().ok_or(RECOVER)?.to_owned())
}
