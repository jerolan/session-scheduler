#[path = "../src/approvals.rs"]
mod approvals;
#[path = "../src/mode.rs"]
mod mode;
#[allow(dead_code)] // Reply handling is exercised through MCP in forms.py.
#[path = "../src/forms.rs"]
mod forms;
#[path = "../src/v2.rs"]
mod v2;

use serde_json::{json, Value};
use std::time::Duration;
use tiny_http::{Response, Server};

#[test]
fn follows_only_the_submitted_message_and_replays_without_resending() {
    for endpoint in [
        "http://example.org",
        "http://127.0.0.1@host.invalid",
        "http://127.0.0.1/a",
    ] {
        std::env::set_var("SESSION_SCHEDULER_V2_URL", endpoint);
        std::env::set_var("SESSION_SCHEDULER_V2_PASSWORD", "fixture");
        assert!(!v2::configured());
    }
    let server = Server::http("127.0.0.1:0").unwrap();
    std::env::set_var(
        "SESSION_SCHEDULER_V2_URL",
        format!("http://{}", server.server_addr()),
    );
    std::env::set_var("SESSION_SCHEDULER_V2_PASSWORD", "fixture");
    let workspace = std::env::current_dir().unwrap();
    let dir = workspace.clone();
    let worker = std::thread::spawn(move || {
        let mut session = Value::Null;
        let mut message = Value::Null;
        for stage in 0..7 {
            let mut r = server
                .recv_timeout(Duration::from_secs(4))
                .unwrap()
                .unwrap();
            assert!(r.headers().iter().any(|h| h.field.equiv("Authorization")
                && h.value.as_str() == "Basic b3BlbmNvZGU6Zml4dHVyZQ=="));
            let mut body = String::new();
            r.as_reader().read_to_string(&mut body).unwrap();
            let result = match stage {
                0 => {
                    assert_eq!(r.url(), "/api/session");
                    session = serde_json::from_str(&body).unwrap();
                    assert_eq!(session["location"]["directory"], json!(dir));
                    json!({"data":session}).to_string()
                }
                1 => {
                    assert_eq!(
                        r.url(),
                        format!("/api/session/{}/prompt", session["id"].as_str().unwrap())
                    );
                    let input: Value = serde_json::from_str(&body).unwrap();
                    assert_eq!(input["text"], "hello");
                    message = input["id"].clone();
                    json!({"data":{"id":message,"sessionID":session["id"],"type":"user"}})
                        .to_string()
                }
                3 | 5 | 6 => {
                    assert_eq!(r.method().as_str(), "GET");
                    assert_eq!(
                        r.url(),
                        format!("/api/session/{}", session["id"].as_str().unwrap())
                    );
                    json!({"data":session}).to_string()
                }
                _ => {
                    assert!(r.url().contains("/log"));
                    ["execution.succeeded","execution.started","inbox.delivered","text.ended","execution.succeeded"].into_iter().enumerate().map(|(seq,kind)|{
                        let data=json!({"type":format!("session.{kind}"),"id":format!("evt_{seq}"),"durable":{"seq":seq,"aggregateID":session["id"]},"data":{"sessionID":session["id"],"inboxID":message,"text":"world","assistantMessageID":"msg_reply"}});
                        format!("event: message\ndata: {data}\n\n")
                    }).collect()
                }
            };
            r.respond(Response::from_string(result)).unwrap();
        }
    });
    let turn = "ac849920-c4f0-4698-833b-97e346dd1b89";
    let mut patches = vec![];
    assert!(v2::configured());
    assert_eq!(
        v2::run(&workspace, None, "hello", turn, mode::RuntimeMode::Supervised, || true, |patch| {
            patches.push(patch);
            true
        })
        .unwrap(),
        "world"
    );
    let native = patches[0]["native_session_id"].as_str().unwrap();
    assert_eq!(patches.last().unwrap()["native_cursor"], 4);
    assert_eq!(patches.last().unwrap()["native_run_id"], "evt_1");
    assert_eq!(
        v2::resume(&workspace, native, turn, &Value::Null, |_| true).unwrap(),
        "world"
    );
    assert_eq!(
        v2::run(&workspace, Some(native), "must not send", turn, mode::RuntimeMode::Supervised, || true, |_| false).unwrap_err(),
        "opencode_cancelled"
    );
    assert!(v2::run(
        &workspace.join("other"),
        Some(native),
        "must not send",
        turn,
        mode::RuntimeMode::Supervised, || true,
        |_| panic!("unexpected dispatch")
    )
    .is_err());
    worker.join().unwrap();
}
