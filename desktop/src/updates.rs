#[cfg(test)]
mod tests;

use rune_update::{
    feed::{CheckCtx, Feed, FeedOutcome, GitHubReleasesFeed, StaticJsonFeed},
    model::{TargetOs, TargetArch, Checksum, DeliveryMode, PayloadFormat, UpdateError},
    trust::{SignatureMode, TargetSigningMeta, TrustPolicy, WindowsPublisherPolicy,
            target_signing_message, verify_signature_strict},
};

struct SignedFeed {
    github: GitHubReleasesFeed,
    trust: TrustPolicy,
}

impl SignedFeed {
    fn new(key: [u8; 32]) -> Self {
        Self {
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
        // Same path as GitHubMode::LatestDownload, retaining the body even for 304.
        let url = self.github.latest_download_url().expect("latest download feed");
        let raw = ctx.fetch_manifest_cached(&url, &[])?;
        let outcome = StaticJsonFeed::new(url)
            .with_expected_identity("session-scheduler", "desktop", "stable")
            .parse_body(&raw.body, ctx, raw.from_cache)?;
        let FeedOutcome::Available(c) = &outcome else { return Ok(outcome) };
        let p = c.offer.payload.as_ref().ok_or_else(|| UpdateError::verification("Missing archive"))?;
        let (target, format) = match (ctx.platform.os, ctx.platform.arch) {
            (TargetOs::Windows, TargetArch::X86_64) => ("windows-x86_64", PayloadFormat::TarZst),
            (TargetOs::Macos, TargetArch::Aarch64) => ("macos-arm64", PayloadFormat::Zip),
            _ => return Err(UpdateError::verification("Unsupported desktop target")),
        };
        if c.target_key != target || c.offer.delivery != DeliveryMode::InAppRestart
            || p.format != format || !matches!(p.checksum, Checksum::Sha256(_))
            || !p.deltas.is_empty() || c.fallback.is_some() {
            return Err(UpdateError::verification("Expected a single native desktop archive"));
        }
        let next = sequence(&c.offer.version)?;
        if next <= sequence(ctx.current_version)? || c.offer.sequence != Some(next) {
            return Err(UpdateError::verification("Invalid release sequence"));
        }
        let meta = TargetSigningMeta {
            app: &c.app, artifact: &c.artifact, channel: &c.channel, sequence: next,
            version: &c.offer.version, target_key: &c.target_key, size: p.size, checksum: p.checksum,
        };
        self.trust.verify_target(meta, p.signature.as_deref(), None)?;
        let doc: serde_json::Value = serde_json::from_str(&raw.body)
            .map_err(|_| UpdateError::verification("Invalid release document"))?;
        let target = &doc["release"]["targets"][&c.target_key];
        if target["url"].as_str() != Some(&p.url) {
            return Err(UpdateError::verification("Expected absolute archive URL"));
        }
        let signature = target["url_signature"].as_str()
            .ok_or_else(|| UpdateError::verification("Missing URL signature"))?;
        let mut message = b"session-scheduler-url-v1\0".to_vec();
        message.extend(target_signing_message(meta)?);
        message.extend(p.url.as_bytes());
        verify_signature_strict(&self.trust.ed25519_public_keys, &message, signature)?;
        Ok(outcome)
    }
}

#[cfg(any(windows, target_os = "macos"))]
mod runtime;
#[cfg(any(windows, target_os = "macos"))]
pub use runtime::*;
