use super::*;
use rune_update::{feed::ManifestCache, model::*, packaging::manifest::*, transport::*};

struct Reply(u16, String);
impl Transport for Reply {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        assert!(request.url.ends_with("/jerolan/session-scheduler/releases/latest/download/latest.json"));
        Ok(HttpResponse { status: self.0, headers: vec![], body: Box::new(std::io::Cursor::new(self.1.clone())) })
    }
}

struct Fixture {
    key: Ed25519Keypair,
    feed: SignedFeed,
    cache: ManifestCache,
    mac: bool,
}

impl Fixture {
    fn new() -> Self {
        let key = generate_keypair().unwrap();
        Self { mac: false, feed: SignedFeed::new(key.public_key), key, cache: ManifestCache::new() }
    }

    fn target(&self) -> &'static str {
        if self.mac { "macos-arm64" } else { "windows-x86_64" }
    }

    fn signed(&self, sequence: u64) -> serde_json::Value {
        let key = &self.key;
        let url = if self.mac { "https://github.com/jerolan/session-scheduler/releases/download/v1.0.1/macos-arm64.zip" } else { "https://github.com/jerolan/session-scheduler/releases/download/v1.0.1/windows-x86_64.tar.zst" };
        let checksum = sha256_checksum(b"archive");
        let body = build_and_sign_manifest(&ManifestBuildInput {
            app: "session-scheduler".into(), artifact: "desktop".into(), channel: "stable".into(),
            version: "1.0.1".into(), sequence, rollout_percent: 100, required: false, notes: None,
            targets: vec![TargetArtifactInput {target_key: self.target().into(), size: 7, checksum, patches: vec![], url: url.into()}],
        }, Some(key.secret_key())).unwrap();
        let mut doc: serde_json::Value = serde_json::from_str(&body).unwrap();
        let mut msg = b"session-scheduler-url-v1\0".to_vec();
        msg.extend(target_signing_message(TargetSigningMeta {app:"session-scheduler", artifact:"desktop", channel:"stable", version:"1.0.1", sequence, target_key:self.target(), size:7, checksum}).unwrap());
        msg.extend(url.as_bytes());
        doc["release"]["targets"][self.target()]["url_signature"] = rune_update::trust::sign_message(key.secret_key(), &msg).into();
        doc
    }

    fn check(&self, reply: Reply) -> Result<FeedOutcome, UpdateError> {
        self.feed.check(&CheckCtx {
            transport: &reply, current_version: "1.0.0", installed_sha256: None,
            platform: if self.mac { TargetPlatform { os: TargetOs::Macos, arch: TargetArch::Aarch64, install: InstallKind::MacosApp } } else { TargetPlatform { os: TargetOs::Windows, arch: TargetArch::X86_64, install: InstallKind::WindowsBundle } },
            build_channel: BuildChannel::Stable, feed_channel: "stable", rollout_bucket: 0,
            preferred_targets: &[self.target()], cache: Some(&self.cache),
        })
    }
}

#[test]
fn verifies_url_on_fresh_and_cached_manifests() {
    let fixture = Fixture::new();
    let good = fixture.signed(4294967297);
    let mut missing = good.clone();
    missing["release"]["targets"]["windows-x86_64"].as_object_mut().unwrap().remove("url_signature");
    let mut changed = good.clone();
    changed["release"]["targets"]["windows-x86_64"]["url"] = "https://example.org/b.tar.zst".into();
    for bad in [missing, changed] {
        assert!(matches!(fixture.check(Reply(200, good.to_string())).unwrap(), FeedOutcome::Available(_)));
        assert!(matches!(fixture.check(Reply(304, String::new())).unwrap(), FeedOutcome::Available(_)));
        assert!(fixture.check(Reply(200, bad.to_string())).is_err());
        assert!(fixture.check(Reply(304, String::new())).is_err());
    }
}

#[test]
fn rejects_inconsistent_sequences_and_modified_target_metadata() {
    let fixture = Fixture::new();
    let check = |doc: serde_json::Value| fixture.check(Reply(200, doc.to_string()));
    for bad in [4294967295, 4294967296, 4294967298] {
        assert!(check(fixture.signed(bad)).unwrap_err().to_string().contains("sequence"));
    }
    let good = fixture.signed(4294967297);
    for (field, value) in [("signature", serde_json::json!("invalid")), ("size", serde_json::json!(9)),
        ("sha256", serde_json::json!("00".repeat(32)))] {
        let mut bad = good.clone();
        bad["release"]["targets"]["windows-x86_64"][field] = value;
        assert!(check(bad).is_err(), "{field}");
    }
    assert!(matches!(check(good).unwrap(), FeedOutcome::Available(_)));
}

#[test]
fn apple_silicon_requires_both_signatures_on_the_zip() {
    let fixture = Fixture { mac: true, ..Fixture::new() };
    let good = fixture.signed(4294967297);
    let check = |doc: &serde_json::Value| fixture.check(Reply(200, doc.to_string()));
    assert!(matches!(check(&good).unwrap(), FeedOutcome::Available(_)));
    for field in ["signature", "url_signature", "sha256", "size", "url"] {
        let mut bad = good.clone();
        bad["release"]["targets"][fixture.target()][field] = "invalid".into();
        assert!(check(&bad).is_err(), "{field}");
    }
    assert!(check(&fixture.signed(4294967296)).is_err());
}
