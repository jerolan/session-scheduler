fn main() {
    let args: Vec<_> = std::env::args().skip(1).collect();
    assert_eq!(
        &args[..11],
        [
            "-p",
            "--output-format",
            "json",
            "--tools",
            "Read,Glob,Grep,Edit,Write,Bash",
            "--permission-mode",
            "default",
            "--strict-mcp-config",
            "--disallowedTools",
            "mcp__*",
            "--disable-slash-commands"
        ]
    );
    assert_eq!(args.len(), 13);
    let prompt = std::io::read_to_string(std::io::stdin()).unwrap();
    let id = &args[12];
    let result = match prompt.as_str() {
        "--help\n¿Hola?" => {
            assert_eq!(args[11], "--session-id");
            std::fs::write("session", id).unwrap();
            "hello"
        }
        "again" => {
            assert_eq!(args[11], "--resume");
            assert_eq!(std::fs::read_to_string("session").unwrap(), *id);
            "continued"
        }
        "ask" => {
            println!(
                r#"{{"type":"result","subtype":"success","is_error":false,"session_id":"{id}","result":"","permission_denials":[{{"tool_name":"AskUserQuestion","tool_input":{{"questions":[{{"question":"Choose?"}}]}}}}]}}"#
            );
            return;
        }
        "signed out" => {
            println!(r#"{{"type":"result","subtype":"success","is_error":true,"session_id":"{id}"}}"#);
            std::process::exit(1);
        }
        "wrong session" => {
            println!(
                r#"{{"type":"result","subtype":"success","is_error":false,"session_id":"other","result":"private"}}"#
            );
            return;
        }
        _ => panic!(),
    };
    println!(
        r#"{{"type":"result","subtype":"success","is_error":false,"session_id":"{id}","result":"{result}"}}"#
    );
}
