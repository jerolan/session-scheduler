fn main() {
    let path = "../packaging/update-public-key.hex";
    println!("cargo:rerun-if-changed={path}");
    if !matches!(std::env::var("CARGO_CFG_TARGET_OS").as_deref(), Ok("windows" | "macos")) { return; }
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    assert!(!release || std::env::var_os("CARGO_FEATURE_UPDATE_FIXTURE").is_none(), "Test feed forbidden in release builds");
    let text = std::fs::read_to_string(path).unwrap_or_default();
    let key = text.trim();
    if key.len() == 64 && key.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)) {
        println!("cargo:rustc-env=SCHEDULER_PUBLIC_KEY={key}");
    } else {
        assert!(!release, "Release requires a valid packaging/update-public-key.hex");
        println!("cargo:rustc-env=SCHEDULER_PUBLIC_KEY=");
    }
}
