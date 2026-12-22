use super::*;
use rune_update::{feed::ManifestCache, model::*, packaging::manifest::*, transport::*};

struct Reply(u16, String);
impl Transport for Reply {
    fn get(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
        assert!(request.url.ends_with("/jerolan/session-scheduler/releases/latest/download/latest.json"));
        Ok(HttpResponse { status: self.0, headers: vec![], body: Box::new(std::io::Cursor::new(self.1.clone())) })
    }
}

#[test]
fn verifies_url_on_fresh_and_cached_manifests() {
    let key = generate_keypair().unwrap();
    let feed = SignedFeed::new(key.public_key);
    let cache = ManifestCache::new();
    let check = |reply: Reply| feed.check(&CheckCtx {
        transport: &reply, current_version: "1.0.0", installed_sha256: None,
        platform: TargetPlatform { os: TargetOs::Windows, arch: TargetArch::X86_64, install: InstallKind::WindowsBundle },
        build_channel: BuildChannel::Stable, feed_channel: "stable", rollout_bucket: 0,
        preferred_targets: &[], cache: Some(&cache),
    });
    let url = "https://github.com/a.tar.zst";
    let checksum = sha256_checksum(b"test");
    let sequence = 4294967297;
    let body = build_and_sign_manifest(&ManifestBuildInput {
        app: "session-scheduler".into(), artifact: "desktop".into(), channel: "stable".into(),
        version: "1.0.1".into(), sequence, rollout_percent: 100, required: false, notes: None,
        targets: vec![TargetArtifactInput {target_key: "windows-x86_64".into(), size: 4, checksum, patches: vec![], url: url.into()}],
    }, Some(key.secret_key())).unwrap();
    assert!(check(Reply(200, body.clone())).is_err());
    assert!(check(Reply(304, String::new())).is_err());
    let mut doc: serde_json::Value = serde_json::from_str(&body).unwrap();
    let mut msg = b"session-scheduler-url-v1\0".to_vec();
    msg.extend(target_signing_message(TargetSigningMeta {app:"session-scheduler", artifact:"desktop", channel:"stable", version:"1.0.1", sequence, target_key:"windows-x86_64", size:4, checksum}).unwrap());
    msg.extend(url.as_bytes());
    doc["release"]["targets"]["windows-x86_64"]["url_signature"] = rune_update::trust::sign_message(key.secret_key(), &msg).into();
    assert!(matches!(check(Reply(200, doc.to_string())).unwrap(), FeedOutcome::Available(_)));
    assert!(matches!(check(Reply(304, String::new())).unwrap(), FeedOutcome::Available(_)));
    assert!(check(Reply(200, doc.to_string().replace(url, "https://example.org/b.tar.zst"))).is_err());
    assert!(check(Reply(304, String::new())).is_err());
}
