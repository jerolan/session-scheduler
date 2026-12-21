#![cfg(unix)]
#[path = "../src/mode.rs"]
mod mode;
#[path = "../src/codex.rs"]
mod codex;
#[path = "../src/approvals.rs"]
mod approvals;
use serde_json::json;

fn run(
    workspace: &std::path::Path,
    native: Option<&str>,
    prompt: &str,
    expected: &serde_json::Value,
    emit: impl FnMut(serde_json::Value) -> bool,
) -> Result<String, String> {
    codex::prepare(workspace, native, expected, None, |head| head == "finished")?.send(&uuid::Uuid::new_v4().to_string(), prompt, mode::RuntimeMode::Supervised, emit)
}

fn fixture() -> std::path::PathBuf {
    static INIT: std::sync::Once = std::sync::Once::new();
    let workspace = std::env::current_dir().unwrap();
    INIT.call_once(|| {
        std::env::set_var(
            "SESSION_SCHEDULER_CODEX_COMMAND",
            workspace.join("tests/codex_fixture.py"),
        )
    });
    workspace
}

#[test]
fn codex_retains_the_native_thread_and_filters_events_by_turn() {
    let workspace = fixture();
    assert!(codex::configured());
    let mut patches = vec![];
    let answer = run(&workspace, None, "hello", &json!(null), |p| {
        patches.push(p);
        true
    })
    .unwrap();
    assert_eq!(answer, "world");
    assert_eq!(patches[0]["native_session_id"], "native-thread");
    assert_eq!(patches.last().unwrap()["native_run_id"], "native-turn");
}

#[test]
fn attach_reads_history_and_refuses_policy_drift_before_dispatch() {
    let workspace = fixture();
    let (messages, settings, head) =
        codex::inspect(&workspace, "native-thread", |head| head == "finished").unwrap();
    assert_eq!(head, "finished");
    assert_eq!(
        messages,
        vec![
            json!({"author":"User","text":"before"}),
            json!({"author":"Agent","text":"after"})
        ]
    );
    assert_eq!(
        run(
            &workspace,
            Some("native-thread"),
            "hello",
            &settings,
            |_| true
        )
        .unwrap(),
        "world"
    );
    for (field, value) in [
        ("sandbox", json!({"type":"dangerFullAccess"})),
        ("model", json!("other")),
        ("approvalPolicy", json!("never")),
    ] {
        let mut saved = settings.clone();
        saved[field] = value;
        assert_eq!(
            run(
                &workspace,
                Some("native-thread"),
                "hello",
                &saved,
                |_| panic!("unexpected dispatch")
            )
            .unwrap_err(),
            "codex_settings_changed"
        );
    }
    for id in ["wrong-workspace", "active", "wrong-thread"] {
        assert!(codex::inspect(&workspace, id, |_| true).is_err());
    }
}

#[test]
fn unsupported_requests_are_never_answered_as_prompts() {
    let workspace = fixture();
    for (prompt, reason) in [
        ("question", "codex_question_unavailable"),
        ("disconnect", "codex_recovery_required"),
    ] {
        assert_eq!(
            run(&workspace, None, prompt, &json!(null), |_| true).unwrap_err(),
            reason
        );
    }
}

#[test]
fn recovery_reads_only_the_recorded_turn() {
    let workspace = fixture();
    assert_eq!(
        codex::recover(&workspace, "native-thread", "finished").unwrap(),
        "after"
    );
    assert!(codex::recover(&workspace, "native-thread", "missing").is_err());
}
