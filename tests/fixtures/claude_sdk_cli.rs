// Test executable only. Preserve the SDK's native stdio and argument boundaries.
use std::{env, process::Command};

fn main() {
    let script = env::current_exe().unwrap().with_file_name("claude_sdk.mjs");
    let status = Command::new(env::var_os("FIXTURE_NODE").unwrap())
        .arg(script)
        .args(env::args_os().skip(1))
        .status()
        .unwrap();
    std::process::exit(status.code().unwrap_or(1));
}
