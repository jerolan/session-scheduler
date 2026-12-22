use super::SignedFeed;
use rune_update::{
    config::UpdaterConfig, machine::View, service::UpdaterService, store::FileUpdateStore,
};
#[cfg(windows)]
use rune_update::windows::{WindowsOptions, WindowsPlatform as NativePlatform, supervisor::SupervisorConfig};
#[cfg(target_os = "macos")]
use rune_update::{
    macos::{MacPlatform as NativePlatform, MacUpdateConfig}, engine::UpdateEngine, hooks::DefaultHooks,
    platform::Platform,
};
#[cfg(windows)]
use std::path::{Path, PathBuf};
use std::{env, fs, sync::{Arc, OnceLock}, time::{Duration, SystemTime}};

pub const PROBE: &str = "--verify-update";
const VERSION: &str = env!("CARGO_PKG_VERSION");

pub struct DesktopUpdates {
    service: UpdaterService,
    refresh: Arc<super::RefreshStatus>,
    last_check: Option<SystemTime>,
    #[cfg(windows)]
    restart_id: String,
    platform: Arc<OnceLock<Arc<NativePlatform>>>,
}

#[cfg(windows)]
fn install_dir() -> Option<PathBuf> {
    Some(PathBuf::from(env::var_os("LOCALAPPDATA")?).join("Programs/SessionSchedulerConnections"))
}

#[cfg(windows)]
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

#[cfg(windows)]
pub fn run_helper() {
    rune_update::windows::run_if_asked_with(|| SupervisorConfig {
        on_post_publish_refresh: Some(Arc::new(refresh_version)),
        store: crate::local::profile().ok().map(|p| Arc::new(FileUpdateStore::new(p.join("updates.json"))) as _),
        ..Default::default()
    });
}

// Rune fixes relaunch_args at platform creation and reuses them on rollback.
// Scope the user's restart choice to this handoff, including the restored build.
#[cfg(windows)]
pub fn restart_requested() -> bool {
    let Some(id) = env::args_os().nth(2) else { return false };
    crate::local::profile().ok()
        .and_then(|root| fs::read_to_string(root.join("restart-update")).ok())
        .is_some_and(|saved| id == std::ffi::OsStr::new(&saved))
}

#[cfg(target_os = "macos")]
pub fn run_helper() {
    use rune_update::{apply::parse_macos_apply_argv, macos::{run_supervisor, SupervisorOptions}};
    let args: Vec<_> = env::args_os().skip(1).collect();
    if args.first().is_some_and(|a| a == "--stage-warm") { std::process::exit(0); }
    if args.first().is_some_and(|a| a == "--apply-update") {
        let Some(mut apply) = parse_macos_apply_argv(&args) else { std::process::exit(2) };
        // Rune forwards the old argv (including --login) to both N+1 and rollback.
        // Bind the explicit restart to this unique ready directory instead.
        let restart = fs::read(apply.updates.join("restart-update")).ok()
            .is_some_and(|id| id == apply.ready_dir.as_os_str().as_encoded_bytes());
        // NSWorkspace and rollback both lack an FD. Only the replacement matches
        // the signed target version. Keep "restart" in its old slot for rollback.
        apply.rest = vec![PROBE.into(), if restart { "restart" } else { "passive" }.into(),
            apply.version.clone().into(), apply.ready_dir.clone().into_os_string()];
        let options = SupervisorOptions {
            fallback_survival_window: SURVIVAL,
            ..Default::default()
        };
        std::process::exit(run_supervisor(&apply, &options, crate::local::profile().ok()));
    }
    #[cfg(all(debug_assertions, feature="update-fixture"))]
    if env::var_os("UPDATE_FIXTURE_FAIL_DIRECT").is_some() && env::var_os("RUNE_UPDATE_READY_FD").is_some() {
        // Fail before M so Rune exercises the survival-checked NSWorkspace fallback.
        std::process::exit(1);
    }
    rune::handoff::enter_if_not_yet();
    if workspace_probe() {
        // Rune checks only PID survival on this path. Fail closed if opening
        // the core hangs instead of reporting a healthy private snapshot.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(10));
            if !HEALTHY.load(std::sync::atomic::Ordering::Acquire) { std::process::exit(1); }
        });
    }
}

#[cfg(target_os = "macos")]
pub fn restart_requested() -> bool {
    env::args_os().nth(2).is_some_and(|arg| arg == "restart")
}

#[cfg(target_os = "macos")]
const SURVIVAL: Duration = Duration::from_secs(15);
#[cfg(target_os = "macos")]
static HEALTHY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

#[cfg(target_os = "macos")]
fn workspace_probe() -> bool {
    env::var_os("RUNE_UPDATE_READY_FD").is_none()
        && env::args_os().nth(1).is_some_and(|arg| arg == PROBE)
        && env::args_os().nth(3).is_some_and(|arg| arg == VERSION)
}

#[cfg(target_os = "macos")]
pub fn healthy() {
    HEALTHY.store(true, std::sync::atomic::Ordering::Release);
    if workspace_probe() && !restart_requested() {
        // The supervisor removes the ready directory after committing the swap.
        let deadline = std::time::Instant::now() + SURVIVAL + Duration::from_secs(5);
        if let Some(dir) = env::args_os().nth(4) {
            while std::path::Path::new(&dir).exists() && std::time::Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

pub fn verifying() -> bool {
    #[cfg(windows)]
    { env::var_os("RUNE_READY_DIR").is_some() }
    #[cfg(target_os = "macos")]
    { env::var_os("RUNE_UPDATE_READY_FD").is_some() || workspace_probe() }
}

impl DesktopUpdates {
    pub fn start() -> Option<Self> {
        let key = env!("SCHEDULER_PUBLIC_KEY");
        if key.is_empty() { return None; }
        let mut bytes = [0; 32];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&key[2*i..2*i+2], 16).ok()?;
        }
        let exe = env::current_exe().ok()?;
        #[cfg(windows)]
        let root = install_dir()?;
        #[cfg(windows)]
        if exe != root.join("scheduler-desktop.exe") || !root.join("Uninstall.exe").is_file() { return None; }
        let profile = crate::local::profile().ok()?;
        let feed = SignedFeed::new(bytes);
        let refresh = feed.refresh.clone();
        let mut config = UpdaterConfig::new("Session Scheduler", VERSION)
            .with_trust(feed.trust.clone()).with_updates_dir(profile.join("updates"));
        #[cfg(windows)]
        { config.bundle_id = crate::tray::ID.into(); }
        #[cfg(target_os = "macos")]
        {
            config.bundle_id = "com.jerolan.session-scheduler".into();
            config.extra_warm_binaries = vec!["Contents/MacOS/node".into()];
        }
        config.initial_delay = Duration::ZERO;
        config.check_interval = Duration::from_secs(3600);
        config.install_on_quit = true;
        let store = Arc::new(FileUpdateStore::new(profile.join("updates.json")));
        let platform = Arc::new(OnceLock::new());
        let slot = platform.clone();
        let settings = config.clone();
        let worker_store = store.clone();
        #[cfg(windows)]
        let restart_id = uuid::Uuid::new_v4().to_string();
        #[cfg(windows)]
        let handoff = restart_id.clone();
        let service = UpdaterService::start(&config, Box::new(move || {
            #[cfg(windows)]
            let opts = WindowsOptions {
                preferred_targets: vec!["windows-x86_64".into()],
                relaunch_args: Some(vec![PROBE.into(), handoff.into()]), ..Default::default()
            };
            #[cfg(not(all(debug_assertions, feature="update-fixture")))]
            let transport = rune_update::transport::UreqTransport::new();
            #[cfg(all(debug_assertions, feature="update-fixture"))]
            let transport = fixture::LocalFeed;
            #[cfg(windows)]
            let native = NativePlatform::build(&exe, settings, Arc::new(feed), Arc::new(transport),
                Some(worker_store), None, opts)?;
            #[cfg(target_os = "macos")]
            let native = {
                let opts = MacUpdateConfig {
                    preferred_targets: vec!["macos-arm64".into()], require_gatekeeper: Some(false),
                    ..Default::default()
                };
                let engine = UpdateEngine::new(settings.clone(), Arc::new(feed), Arc::new(transport), worker_store);
                Arc::new(NativePlatform::with_engine(&exe, settings, opts, Arc::new(engine), Arc::new(DefaultHooks))?)
            };
            slot.set(native.clone()).ok()?;
            Some(native)
        }), Some(store), Some(refresh.clone()), None, None);
        Some(Self { service, platform, refresh, #[cfg(windows)] restart_id, last_check: None })
    }

    pub fn poll(&mut self) {
        #[cfg(all(debug_assertions, feature="update-fixture"))]
        fixture::check(&mut self.service);
        if self.service.poll() && matches!(self.service.snapshot().state,
            View::Ready(_) | View::Error(_) | View::UpToDate | View::Downloading(_)) {
            self.last_check = Some(SystemTime::now());
        }
    }

    pub fn status(&self) -> crate::connections::UpdateStatus {
        crate::connections::UpdateStatus {
            view: self.service.snapshot().state.clone(),
            checked: self.last_check,
            refresh_error: self.refresh.0.lock().unwrap().clone(),
            failure: self.service.failed_apply().cloned(),
        }
    }

    pub fn stop_checks(&mut self) {
        self.service.set_auto_check_enabled(false);
    }

    pub fn installable_version(&self) -> Option<&str> {
        if !self.service.installs_on_quit() { return None; }
        match &self.service.snapshot().state {
            View::Ready(version) => Some(version),
            _ => None,
        }
    }

    pub fn install_on_exit(&mut self, restart: bool) {
        self.poll();
        if !self.hand_off(restart) && restart {
            reopen_current();
        }
    }

    fn hand_off(&self, restart: bool) -> bool {
        let Some(version) = self.installable_version() else { return false };
        let Some(platform) = self.platform.get() else { return false };
        #[cfg(target_os = "macos")]
        use rune_update::macos::receipt;
        #[cfg(windows)]
        use rune_update::windows::receipt;
        let fail = |message: &str| {
            receipt::record_apply_failure(platform.updates_dir(), version, message);
            false
        };
        #[cfg(target_os = "macos")]
        {
            if restart {
                let args = match platform.build_handoff_args(true, std::process::id()) {
                    Ok(args) => args,
                    Err(error) => return fail(&error),
                };
                if let Err(error) = fs::write(args.updates.join("restart-update"), args.ready_dir.as_os_str().as_encoded_bytes()) {
                    return fail(&format!("Could not record restart request: {error}"));
                }
            }
            if let Err(error) = platform.install() { return fail(&error); }
        }
        #[cfg(windows)]
        {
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
        match platform.hand_off_child(true) {
            Ok(Some(_)) => {}
            Ok(None) => return false,
            Err(error) => return fail(&error),
        }
        }
        true
    }
}

pub fn reopen_current() {
    // Rune waits for the previous PID before claiming the instance. Start visibly
    // without carrying over --login, verification arguments or readiness handles.
    if let Err(error) = env::current_exe().and_then(|exe| std::process::Command::new(exe)
        .env("RUNE_RELAUNCH_AFTER", std::process::id().to_string())
        .env_remove("RUNE_READY_DIR").env_remove("RUNE_UPDATE_READY_FD")
        .spawn()) {
        eprintln!("Could not reopen Session Scheduler: {error}");
    }
}

#[cfg(all(debug_assertions, feature="update-fixture"))]
pub mod fixture {
    use rune_update::transport::{Transport, TransportError, HttpRequest, HttpResponse};
    use std::{fs, path::PathBuf};
    pub fn check(service: &mut super::UpdaterService) {
        if let Ok(profile) = crate::local::profile()
            && fs::remove_file(profile.join("check")).is_ok() {
            service.check();
        }
    }

    pub fn poll(changed: bool, status: &crate::connections::UpdateStatus, idle: bool) -> (bool, bool) {
        let Ok(profile) = crate::local::profile() else { return (false, false) };
        if changed {
            let _ = fs::write(profile.join("status"), format!("{:?} {:?}", status.view, status.refresh_error));
        }
        (idle && fs::remove_file(profile.join("restart")).is_ok(), idle && profile.join("quit").exists())
    }

    pub fn menu(items: &[rune::TrayItem]) {
        if let Ok(profile) = crate::local::profile() {
            let labels: Vec<_> = items.iter().filter_map(|item| match item {
                rune::TrayItem::Action { label, .. } => Some(label),
                _ => None,
            }).collect();
            let _ = fs::write(profile.join("menu.json"), serde_json::to_vec(&labels).unwrap());
        }
    }

    pub fn draining() {
        let _ = fs::write(crate::local::profile().unwrap().join("draining"), "");
    }

    pub struct LocalFeed;
    impl Transport for LocalFeed {
        fn get(&self, request: &HttpRequest) -> Result<HttpResponse, TransportError> {
            let name = match request.url.rsplit('/').next() {
                Some(name @ ("latest.json" | "windows-x86_64.tar.zst" | "macos-arm64.zip")) => name,
                _ => return Err(TransportError::Policy("Unexpected fixture URL".into())),
            };
            let path = PathBuf::from(std::env::var_os("UPDATE_FIXTURE").ok_or_else(|| TransportError::Policy("Missing fixture feed".into()))?).join(name);
            let file = fs::File::open(path).map_err(|e| TransportError::Io(e.to_string()))?;
            Ok(HttpResponse {status: 200, headers: vec![], body: Box::new(file)})
        }
    }
}
