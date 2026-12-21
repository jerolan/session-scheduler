#[path = "../src/approvals.rs"]
mod approvals;
#[path = "../src/mode.rs"]
mod mode;
#[path = "../src/claude.rs"]
mod claude;

#[test]
fn missing_sdk_blocks_new_and_resumed_sessions() {
    let exe = std::env::current_exe().unwrap();
    std::env::set_var("SESSION_SCHEDULER_CLAUDE_COMMAND", &exe);
    assert!(!claude::configured());
    let id = uuid::Uuid::new_v4().to_string();
    for native in [None, Some(id.as_str())] {
        let reply = claude::run(exe.parent().unwrap(), native, "hello", &id,
            mode::RuntimeMode::Supervised, |_| panic!("dispatch without SDK"));
        assert_eq!(reply.unwrap_err(), "claude_unavailable");
    }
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
