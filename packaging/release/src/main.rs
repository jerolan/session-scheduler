use base64::{Engine, engine::general_purpose::STANDARD};
use rune_update::{
    packaging::manifest::{Ed25519Keypair, ManifestBuildInput, TargetArtifactInput, build_and_sign_manifest, sha256_reader},
    tar_zst::{PackOptions, pack_dir},
    trust::{TargetSigningMeta, sign_message, target_signing_message},
    zeroize::Zeroizing,
};
use std::{env, fs, path::Path};

fn signing_key() -> Result<Ed25519Keypair, &'static str> {
    let encoded = Zeroizing::new(env::var("RUNE_SIGNING_SEED").map_err(|_| "Missing signing seed")?);
    let mut seed = Zeroizing::new([0u8; 32]);
    if STANDARD.decode_slice(encoded.trim(), &mut *seed) != Ok(32) {
        return Err("Invalid signing seed");
    }
    let key = Ed25519Keypair::from_secret(seed);
    if env::var("RUNE_PUBLIC_KEY").as_deref() != Ok(key.public_key_hex().as_str()) {
        return Err("Signing key does not match release public key");
    }
    Ok(key)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = env::args().skip(1).collect();
    if let [flag, path] = args.as_slice() && flag == "--check" {
        return check_archive(Path::new(path));
    }
    let [repo, version, sequence] = args.as_slice() else {
        return Err("Expected owner/repo version sequence in target/".into());
    };
    let key = signing_key()?;
    let archive = Path::new("windows-x86_64.tar.zst");
    pack_dir(Path::new("package"), archive, &PackOptions {
        symlinks: false, zstd_level: 3, ..Default::default()
    })?;
    let mut targets = Vec::new();
    for (target, file) in [("windows-x86_64", "windows-x86_64.tar.zst"), ("macos-arm64", "macos-arm64.zip")] {
        let (size, checksum) = sha256_reader(&mut fs::File::open(file)?)?;
        if size == 0 { return Err(format!("Empty archive: {file}").into()); }
        targets.push(TargetArtifactInput {
            target_key: target.into(), size, checksum, patches: vec![],
            url: format!("https://github.com/{repo}/releases/download/v{version}/{file}"),
        });
    }
    let input = ManifestBuildInput {
        app: "session-scheduler".into(), artifact: "desktop".into(), channel: "stable".into(),
        version: version.clone(), sequence: sequence.parse()?, rollout_percent: 100, required: false, notes: None,
        targets,
    };
    let body = build_and_sign_manifest(&input, Some(key.secret_key()))?;
    // Rune v1 omits the URL. Bind it separately without changing Rune's wire signature.
    let mut doc: serde_json::Value = serde_json::from_str(&body)?;
    for target in &input.targets {
        let mut message = b"session-scheduler-url-v1\0".to_vec();
        message.extend(target_signing_message(TargetSigningMeta {
            app: &input.app, artifact: &input.artifact, channel: &input.channel,
            sequence: input.sequence, version: &input.version, target_key: &target.target_key,
            size: target.size, checksum: target.checksum,
        })?);
        message.extend(target.url.as_bytes());
        doc["release"]["targets"][&target.target_key]["url_signature"] = sign_message(key.secret_key(), &message).into();
    }
    fs::write("latest.json", serde_json::to_vec_pretty(&doc)?)?;
    Ok(())
}

fn check_archive(installed: &Path) -> Result<(), Box<dyn std::error::Error>> {
    use rune_update::tar_zst::{unpack_file, Policy};
    let unpacked = Path::new("unpacked");
    fs::create_dir(unpacked)?;
    unpack_file(Path::new("windows-x86_64.tar.zst"), unpacked, Policy {
        portable_names: true, symlinks: false, ..Default::default()
    })?;
    let result = compare(installed, unpacked);
    fs::remove_dir_all(unpacked)?;
    result
}

fn compare(stage: &Path, unpacked: &Path) -> Result<(), Box<dyn std::error::Error>> {
    if fs::read_dir(stage)?.count() != fs::read_dir(unpacked)?.count() {
        return Err(format!("Entry count differs at {}", stage.display()).into());
    }
    for entry in fs::read_dir(stage)? {
        let entry = entry?;
        let other = unpacked.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            compare(&entry.path(), &other)?;
        } else if sha256_reader(&mut fs::File::open(entry.path())?)? != sha256_reader(&mut fs::File::open(other)?)? {
            return Err(format!("Archive mismatch: {}", entry.path().display()).into());
        }
    }
    Ok(())
}
