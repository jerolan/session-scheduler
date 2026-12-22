#[cfg(test)]
mod tests;

use rune_update::{
    feed::{CheckCtx, Feed, FeedOutcome, GitHubReleasesFeed, StaticJsonFeed},
    model::{TargetOs, TargetArch, Checksum, DeliveryMode, PayloadFormat, UpdateError},
    trust::{SignatureMode, TargetSigningMeta, TrustPolicy, WindowsPublisherPolicy,
            target_signing_message, verify_signature_strict},
};

// Rune keeps Ready on a failed refresh and reports the failure only through UpdateHooks.
#[derive(Default)]
struct RefreshStatus(std::sync::Mutex<Option<String>>);

impl rune_update::hooks::UpdateHooks for RefreshStatus {
    fn on_log(&self, is_error: bool, message: &str) {
        eprintln!("updater: {message}");
        if is_error && message.starts_with("updater refresh failed, keeping staged update ") {
            *self.0.lock().unwrap() = Some(message.to_owned());
        }
    }
}

struct SignedFeed {
    refresh: std::sync::Arc<RefreshStatus>,
    github: GitHubReleasesFeed,
    trust: TrustPolicy,
}

impl SignedFeed {
    fn new(key: [u8; 32]) -> Self {
        Self {
            refresh: Default::default(),
            github: GitHubReleasesFeed::latest_download("jerolan", "session-scheduler"),
            trust: TrustPolicy {
                ed25519_public_keys: vec![key],
                signature_mode: SignatureMode::Required,
                mac_team: rune_update::MacTeamPolicy::Disabled,
                windows_publisher: WindowsPublisherPolicy::Disabled,
                enforce_monotonic_sequence: true,
                ..Default::default()
            },
        }
    }
}

fn sequence(version: &str) -> Result<u64, UpdateError> {
    let parts = version.split('.').map(str::parse::<u16>).collect::<Result<Vec<_>, _>>();
    match parts.as_deref() {
        Ok(&[major, minor, patch]) => Ok((u64::from(major) << 32) | (u64::from(minor) << 16) | u64::from(patch)),
        _ => Err(UpdateError::verification("Invalid stable version")),
    }
}

impl Feed for SignedFeed {
    fn id(&self) -> &str { self.github.id() }

    fn check(&self, ctx: &CheckCtx<'_>) -> Result<FeedOutcome, UpdateError> {
        let outcome = self.verified(ctx)?;
        self.refresh.0.lock().unwrap().take();
        Ok(outcome)
    }
}

impl SignedFeed {
    fn verified(&self, ctx: &CheckCtx<'_>) -> Result<FeedOutcome, UpdateError> {
        // Same path as GitHubMode::LatestDownload, retaining the body even for 304.
        let url = self.github.latest_download_url().expect("latest download feed");
        let raw = ctx.fetch_manifest_cached(&url, &[])?;
        let outcome = StaticJsonFeed::new(url)
            .with_expected_identity("session-scheduler", "desktop", "stable")
            .parse_body(&raw.body, ctx, raw.from_cache)?;
        let FeedOutcome::Available(candidate) = &outcome else { return Ok(outcome) };
        let payload = candidate.offer.payload.as_ref().ok_or_else(|| UpdateError::verification("Missing archive"))?;
        let (target, format) = match (ctx.platform.os, ctx.platform.arch) {
            (TargetOs::Windows, TargetArch::X86_64) => ("windows-x86_64", PayloadFormat::TarZst),
            (TargetOs::Macos, TargetArch::Aarch64) => ("macos-arm64", PayloadFormat::Zip),
            _ => return Err(UpdateError::verification("Unsupported desktop target")),
        };
        if candidate.target_key != target || candidate.offer.delivery != DeliveryMode::InAppRestart
            || payload.format != format || !matches!(payload.checksum, Checksum::Sha256(_))
            || !payload.deltas.is_empty() || candidate.fallback.is_some() {
            return Err(UpdateError::verification("Expected a single native desktop archive"));
        }
        let next = sequence(&candidate.offer.version)?;
        if next <= sequence(ctx.current_version)? || candidate.offer.sequence != Some(next) {
            return Err(UpdateError::verification("Invalid release sequence"));
        }
        let meta = TargetSigningMeta {
            app: &candidate.app, artifact: &candidate.artifact, channel: &candidate.channel, sequence: next,
            version: &candidate.offer.version, target_key: &candidate.target_key, size: payload.size, checksum: payload.checksum,
        };
        self.trust.verify_target(meta, payload.signature.as_deref(), None)?;
        let doc: serde_json::Value = serde_json::from_str(&raw.body)
            .map_err(|_| UpdateError::verification("Invalid release document"))?;
        let target = &doc["release"]["targets"][&candidate.target_key];
        if target["url"].as_str() != Some(&payload.url) {
            return Err(UpdateError::verification("Expected absolute archive URL"));
        }
        let signature = target["url_signature"].as_str()
            .ok_or_else(|| UpdateError::verification("Missing URL signature"))?;
        let mut message = b"session-scheduler-url-v1\0".to_vec();
        message.extend(target_signing_message(meta)?);
        message.extend(payload.url.as_bytes());
        verify_signature_strict(&self.trust.ed25519_public_keys, &message, signature)?;
        Ok(outcome)
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod runtime;
#[cfg(any(windows, target_os = "macos"))]
pub use runtime::*;
