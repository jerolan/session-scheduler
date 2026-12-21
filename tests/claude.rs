#[path = "../src/approvals.rs"]
mod approvals;
#[path = "../src/mode.rs"]
mod mode;
#[path = "../src/claude.rs"]
mod claude;

use std::{env, fs, process::Command};
use uuid::Uuid;

#[test]
fn starts_and_resumes_only_the_named_native_session() {
    let dir = env::temp_dir().join(Uuid::new_v4().to_string());
    fs::create_dir(&dir).unwrap();
    let exe = dir.join(format!("claude{}", env::consts::EXE_SUFFIX));
    assert!(Command::new("rustc")
        .args(["tests/fixtures/claude.rs", "-o"])
        .arg(&exe)
        .status()
        .unwrap()
        .success());
    env::set_var("SESSION_SCHEDULER_CLAUDE_COMMAND", &exe);
    assert!(claude::configured());
    assert!(!claude::interactive());
    let id = Uuid::new_v4().to_string();
    let mut native = String::new();
    let reply = claude::run(&dir, None, "--help\n¿Hola?", &id, mode::RuntimeMode::Supervised, |v| {
        native = v["native_session_id"].as_str().unwrap().to_owned();
        true
    })
    .unwrap();
    assert_eq!(reply, "hello");
    assert_eq!(native, id);
    assert_eq!(
        claude::run(
            &dir,
            Some(&native),
            "again",
            &Uuid::new_v4().to_string(), mode::RuntimeMode::Supervised,
            |_| true
        )
        .unwrap(),
        "continued"
    );
    assert_eq!(
        claude::run(
            &dir,
            Some(&native),
            "ask",
            &Uuid::new_v4().to_string(), mode::RuntimeMode::Supervised,
            |_| true
        )
        .unwrap_err(),
        "claude_question_unavailable"
    );
    assert_eq!(
        claude::run(
            &dir,
            Some(&native),
            "signed out",
            &Uuid::new_v4().to_string(), mode::RuntimeMode::Supervised,
            |_| true
        )
        .unwrap_err(),
        "claude_failed"
    );
    for prompt in ["wrong session", "process failure"] {
        assert_eq!(
            claude::run(
                &dir,
                Some(&native),
                prompt,
                &Uuid::new_v4().to_string(), mode::RuntimeMode::Supervised,
                |_| true
            )
            .unwrap_err(),
            "claude_recovery_required"
        );
    }
    assert_eq!(
        claude::run(
            &dir,
            Some(&native),
            "again",
            &Uuid::new_v4().to_string(), mode::RuntimeMode::Supervised,
            |_| false
        )
        .unwrap_err(),
        "claude_cancelled"
    );
    env::set_var("SESSION_SCHEDULER_CLAUDE_COMMAND", "claude");
    assert!(!claude::configured());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_saved_question_cannot_resume_an_expired_callback() {
    use serde_json::json;
    let mut row = json!({"turn_id":"lost","question":{"status":"pending","id":"toolu_lost","questions":[{"key":"Color?","options":[{"label":"Blue"}]}]}});
    claude::expire(&mut row);
    assert_eq!(row["question"]["status"], "unavailable");
    assert_eq!(row["capabilities"]["answer"], false);
    assert!(!claude::submit(&row, &json!({"Color?":"Blue"})));
}
