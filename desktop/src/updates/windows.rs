use super::SignedFeed;
use rune_update::{
    config::UpdaterConfig, machine::View, service::UpdaterService, store::FileUpdateStore,
    windows::{WindowsOptions, WindowsPlatform, supervisor::SupervisorConfig},
};
use std::{env, fs, path::{Path, PathBuf}, sync::{Arc, OnceLock}, time::{Duration, SystemTime}};

pub const PROBE: &str = "--verify-update";
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct WindowsUpdates {
    pub service: UpdaterService,
    last_check: Option<SystemTime>,
    restart_id: String,
    platform: Arc<OnceLock<Arc<WindowsPlatform>>>,
}

fn install_dir() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Programs/SessionSchedulerConnections"))
}

fn refresh_version(root: &Path) -> Result<bool, String> {
    use std::os::windows::process::CommandExt;
    if install_dir().as_deref() != Some(root) { return Ok(false); }
    let reg = PathBuf::from(env::var_os("SystemRoot").ok_or("Missing SystemRoot")?).join("System32/reg.exe");
    let status = std::process::Command::new(reg).creation_flags(0x08000000)
        .args(["add", r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\SessionSchedulerConnections",
               "/v", "DisplayVersion", "/t", "REG_SZ", "/d", VERSION, "/f"])
        .status().map_err(|e| e.to_string())?;
    Ok(status.success())
}

pub fn run_helper() {
    rune_update::windows::run_if_asked_with(|| SupervisorConfig {
        on_post_publish_refresh: Some(Arc::new(refresh_version)),
        store: crate::local::profile().ok().map(|p| Arc::new(FileUpdateStore::new(p.join("updates.json"))) as _),
        ..Default::default()
    });
}

// Rune fixes relaunch_args at platform creation and reuses them on rollback.
// Scope the user's restart choice to this handoff, including the restored build.
pub fn restart_requested() -> bool {
    let Some(id) = env::args_os().nth(2) else { return false };
    crate::local::profile().ok()
        .and_then(|root| fs::read_to_string(root.join("restart-update")).ok())
        .is_some_and(|saved| id == std::ffi::OsStr::new(&saved))
}

impl WindowsUpdates {
    pub fn start() -> Option<Self> {
        let key = env!("SCHEDULER_PUBLIC_KEY");
        if key.is_empty() { return None; }
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&key[2*i..2*i+2], 16).ok()?;
        }
        let exe = env::current_exe().ok()?;
        let root = install_dir()?;
        if exe != root.join("scheduler-desktop.exe") || !root.join("Uninstall.exe").is_file() { return None; }
        let profile = crate::local::profile().ok()?;
        let feed = SignedFeed::new(bytes);
        let mut config = UpdaterConfig::new("Session Scheduler", VERSION)
            .with_trust(feed.trust.clone()).with_updates_dir(profile.join("updates"));
        config.bundle_id = crate::tray::ID.into();
        config.initial_delay = Duration::ZERO;
        config.check_interval = Duration::from_secs(3600);
        config.install_on_quit = true;
        let store = Arc::new(FileUpdateStore::new(profile.join("updates.json")));
        let platform = Arc::new(OnceLock::new());
        let slot = platform.clone();
        let settings = config.clone();
        let worker_store = store.clone();
        let restart_id = uuid::Uuid::new_v4().to_string();
        let handoff = restart_id.clone();
        let service = UpdaterService::start(&config, Box::new(move || {
            let opts = WindowsOptions {
                preferred_targets: vec!["windows-x86_64".into()],
                relaunch_args: Some(vec![PROBE.into(), handoff.into()]), ..Default::default()
            };
            #[cfg(not(all(debug_assertions, feature="update-fixture")))]
            let transport = rune_update::transport::UreqTransport::new();
            #[cfg(all(debug_assertions, feature="update-fixture"))]
            let transport = fixture::LocalFeed;
            let windows = WindowsPlatform::build(&exe, settings, Arc::new(feed), Arc::new(transport),
                Some(worker_store), None, opts)?;
            slot.set(windows.clone()).ok()?;
            Some(windows)
        }), Some(store), None, None, None);
        Some(Self { service, platform, restart_id, last_check: None })
    }

    pub fn poll(&mut self) {
        if self.service.poll() && matches!(self.service.snapshot().state,
            View::Ready(_) | View::Error(_) | View::UpToDate | View::Downloading(_)) {
            self.last_check = Some(SystemTime::now());
        }
    }

    pub fn status(&self) -> crate::connections::UpdateStatus {
        crate::connections::UpdateStatus {
            view: self.service.snapshot().state.clone(),
            checked: self.last_check,
            failure: self.service.failed_apply().cloned(),
        }
    }

    pub fn install_on_exit(&mut self, restart: bool) {
        self.poll();
        if !self.service.installs_on_quit() { return; }
        let Some(platform) = self.platform.get() else { return };
        let View::Ready(version) = &self.service.snapshot().state else { return };
        let fail = |message: &str| rune_update::windows::receipt::record_apply_failure(
            platform.updates_dir(), version, message);
        let Some(stage) = platform.staged_dir() else {
            return fail("Missing staged update");
        };
        // NSIS creates this per install. The signed archive never contains it.
        if let Err(error) = fs::copy(platform.root().join("Uninstall.exe"), stage.join("Uninstall.exe")) {
            return fail(&format!("Could not preserve Uninstall.exe: {error}"));
        }
        if restart {
            let Ok(profile) = crate::local::profile() else { return fail("Missing profile") };
            if let Err(error) = fs::write(profile.join("restart-update"), &self.restart_id) {
                return fail(&format!("Could not record restart request: {error}"));
            }
        }
        // Both paths need the supervisor's readiness check and rollback.
        if let Err(error) = platform.hand_off_child(true) {
            fail(&error);
        }
    }
}

#[cfg(all(debug_assertions, feature="update-fixture"))]
pub mod fixture {
    use rune_update::transport::{Transport, TransportError, HttpRequest, HttpResponse};
    use std::{fs, path::PathBuf};
    pub struct LocalFeed;
    impl Transport for LocalFeed {
        fn get(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let name = match request.url.rsplit('/').next() {
                Some(name @ ("latest.json" | "windows-x86_64.tar.zst")) => name,
                _ => return Err(TransportError::Policy("Unexpected fixture URL".into())),
            };
            let path = PathBuf::from(std::env::var_os("UPDATE_FIXTURE").unwrap()).join(name);
            let file = fs::File::open(path).map_err(|e| TransportError::Io(e.to_string()))?;
            Ok(HttpResponse {status: 200, headers: vec![], body: Box::new(file)})
        }
    }
}
