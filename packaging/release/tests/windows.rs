use rune_update::{
    feed::{CheckCtx, FeedOutcome, StaticJsonFeed},
    model::{BuildChannel, InstallKind, TargetArch, TargetOs, TargetPlatform},
    packaging::manifest::{generate_keypair, sha256_checksum},
    tar_zst::{unpack_file, Policy},
    transport::{HttpRequest, HttpResponse, Transport, TransportError},
    trust::{SignatureMode, TargetSigningMeta, TrustPolicy, target_signing_message, verify_signature_strict},
};
use serde_json::{Value, json};
use std::{fs, process::Command};

struct Offline;
impl Transport for Offline {
    fn get(&self, _: &HttpRequest) -> Result<HttpResponse, TransportError> {
        panic!("unexpected network request")
    }
}

#[test]
fn windows_release_round_trip() {
    let dir = std::env::temp_dir().join(format!("release-{}", std::process::id()));
    let stage = dir.join("package");
    let extracted = dir.join("installed");
    fs::create_dir(&dir).unwrap();
    let files = ["scheduler-desktop.exe", "session-scheduler.exe", "node.exe", "codex-acp.cmd",
                 "transport/index.js", "adapter/node_modules/.bin/tool.cmd", "claude/ask.mjs"];
    for name in files {
        fs::create_dir_all(stage.join(name).parent().unwrap()).unwrap();
        fs::write(stage.join(name), name).unwrap();
    }
    let key = generate_keypair().unwrap();
    let seed = key.secret_key_base64();
    let sign = || Command::new(env!("CARGO_BIN_EXE_scheduler-release"))
        .current_dir(&dir).args(["owner/repo", "1.2.3", "12"])
        .env("RUNE_SIGNING_SEED", seed.as_str())
        .env("RUNE_PUBLIC_KEY", key.public_key_hex()).output().unwrap();
    assert!(!sign().status.success());
    assert!(!dir.join("latest.json").exists());
    fs::write(dir.join("macos-arm64.zip"), b"mac archive").unwrap();
    let output = sign();
    for stream in [&output.stdout, &output.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(seed.as_str()));
    }
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let archive = dir.join("windows-x86_64.tar.zst");
    fs::create_dir(&extracted).unwrap();
    unpack_file(&archive, &extracted, Policy { portable_names: true, symlinks: false, ..Default::default() }).unwrap();
    for name in files {
        assert_eq!(fs::read(extracted.join(name)).unwrap(), name.as_bytes());
    }
    let body = fs::read_to_string(dir.join("latest.json")).unwrap();
    assert!(!body.contains(seed.as_str()));
    let doc: Value = serde_json::from_str(&body).unwrap();
    let mac = &doc["release"]["targets"]["macos-arm64"];
    assert_eq!(mac["size"], 11);
    assert_eq!(mac["sha256"], sha256_checksum(b"mac archive").to_hex());
    assert_eq!(mac["url"], "https://github.com/owner/repo/releases/download/v1.2.3/macos-arm64.zip");
    let target = &doc["release"]["targets"]["windows-x86_64"];
    let bytes = fs::read(archive).unwrap();
    assert_eq!(target["size"], bytes.len());
    assert_eq!(target["sha256"], sha256_checksum(&bytes).to_hex());
    assert_eq!(target["url"], "https://github.com/owner/repo/releases/download/v1.2.3/windows-x86_64.tar.zst");
    let verify = |doc: &Value, preferred_targets: &[&str]| {
        let feed = StaticJsonFeed::new("https://github.com/owner/repo/releases/latest/download/latest.json")
            .with_expected_identity("session-scheduler", "desktop", "stable");
        let ctx = CheckCtx {
            transport: &Offline, current_version: "1.0.0", installed_sha256: None,
            platform: if preferred_targets.is_empty() {
                TargetPlatform { os: TargetOs::Windows, arch: TargetArch::X86_64, install: InstallKind::WindowsBundle }
            } else {
                TargetPlatform { os: TargetOs::Macos, arch: TargetArch::Aarch64, install: InstallKind::MacosApp }
            },
            build_channel: BuildChannel::Stable, feed_channel: "stable", rollout_bucket: 0,
            preferred_targets, cache: None,
        };
        let FeedOutcome::Available(c) = feed.parse_body(&doc.to_string(), &ctx, false).unwrap() else { panic!() };
        assert_eq!(c.target_key, preferred_targets.first().copied().unwrap_or("windows-x86_64"));
        let p = c.offer.payload.as_ref().unwrap();
        assert_eq!(c.offer.version, "1.2.3");
        assert_eq!(c.offer.sequence, Some(12));
        let meta = TargetSigningMeta {
            app: &c.app, artifact: &c.artifact, channel: &c.channel, sequence: c.offer.sequence.unwrap(),
            version: &c.offer.version, target_key: &c.target_key, size: p.size, checksum: p.checksum,
        };
        let policy = TrustPolicy { ed25519_public_keys: vec![key.public_key], signature_mode: SignatureMode::Required,
                                   enforce_monotonic_sequence: true, ..Default::default() };
        let standard = policy.verify_target(meta, p.signature.as_deref(), None).is_ok();
        let mut message = b"session-scheduler-url-v1\0".to_vec();
        message.extend(target_signing_message(meta).unwrap());
        message.extend(p.url.as_bytes());
        let signature = doc["release"]["targets"][&c.target_key]["url_signature"].as_str().unwrap_or("");
        (standard, verify_signature_strict(&[key.public_key], &message, signature).is_ok())
    };
    assert_eq!(verify(&doc, &[]), (true, true));
    assert_eq!(verify(&doc, &["macos-arm64"]), (true, true));
    for (field, replacement) in [("size", json!(1)), ("sha256", json!("00".repeat(32))),
                                  ("url", json!("https://example.org/other.tar.zst"))] {
        let mut changed = doc.clone();
        changed["release"]["targets"]["windows-x86_64"][field] = replacement;
        assert_eq!(verify(&changed, &[]), (field == "url", false), "{field}");
    }
    let check = || Command::new(env!("CARGO_BIN_EXE_scheduler-release"))
        .current_dir(&dir).args(["--check", "installed"]).output().unwrap().status.success();
    assert!(check());
    fs::write(extracted.join("node.exe"), b"changed").unwrap();
    assert!(!check());
    fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_mismatched_seed_is_rejected_without_echoing_it() {
    let key = generate_keypair().unwrap();
    let seed = key.secret_key_base64();
    let result = Command::new(env!("CARGO_BIN_EXE_scheduler-release"))
        .args(["owner/repo", "1.2.3", "12"])
        .env("RUNE_SIGNING_SEED", seed.as_str())
        .env("RUNE_PUBLIC_KEY", generate_keypair().unwrap().public_key_hex())
        .output().unwrap();
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("does not match"));
    for stream in [&result.stdout, &result.stderr] {
        assert!(!String::from_utf8_lossy(stream).contains(seed.as_str()));
    }
}
