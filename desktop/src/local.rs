use crate::snapshot::Snapshot;
use std::{
    env,
    fs::{self, File},
    net::TcpListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

pub struct Local {
    child: Child,
    snapshots: Reader,
    pending: Option<std::sync::mpsc::Receiver<SnapshotResult>>,
    next_read: Instant,
    _lock: File,
    pub transport: crate::transport::Transport,
}

type SnapshotResult = Result<Snapshot, &'static str>;

#[derive(Clone)]
struct Reader {
    endpoint: String,
    reader: String,
    http: ureq::Agent,
}

impl Drop for Local {
    fn drop(&mut self) {
        self.transport.stop();
        drop(self.child.stdin.take());
        let deadline = Instant::now() + Duration::from_secs(2);
        while Instant::now() < deadline {
            if !self.alive() {
                return;
            }
            std::thread::sleep(Duration::from_millis(30));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

pub(crate) fn profile() -> Result<PathBuf, &'static str> {
    if let Some(path) = env::var_os("SCHEDULER_DESKTOP_PROFILE") {
        return Ok(path.into());
    }
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support"));
    let profile = base.ok_or("Revisa el perfil de usuario.")?.join("Session Scheduler");
    #[cfg(windows)]
    let profile = profile.join("Connections");
    Ok(profile)
}

fn key() -> Result<String, &'static str> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| "Reinicia la aplicación para generar el acceso local.")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

#[cfg(windows)]
fn running_opencode(root: &std::path::Path, core: &mut Command) {
    use std::os::windows::process::CommandExt;
    if env::var_os("SCHEDULER_DESKTOP_V2_URL").is_some() || env::var_os("SCHEDULER_DESKTOP_V2_PASSWORD").is_some() { return; }
    let Some(policy) = fs::read(root.join("environment.json")).ok()
        .and_then(|data| serde_json::from_slice::<serde_json::Value>(&data).ok()) else { return };
    if policy["revoked"] == true || policy["connection"]["nativeOpenCode"] != true {return;}
    // An unavailable native service must not silently switch to the legacy CLI.
    core.env("SESSION_SCHEDULER_V2_URL", "");
    let Some(system) = env::var_os("SystemRoot") else { return };
    let Ok(output) = Command::new(PathBuf::from(system).join(r"System32\WindowsPowerShell\v1.0\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", include_str!("opencode.ps1")])
        .env_remove("PSModulePath")
        .creation_flags(0x08000000).stderr(Stdio::null()).output() else {return};
    if !output.status.success() {return;}
    let Ok(text) = std::str::from_utf8(&output.stdout) else {return};
    let mut lines = text.lines();
    if let (Some(url), Some(password), None) = (lines.next(), lines.next(), lines.next()) {
        core.env("SESSION_SCHEDULER_V2_URL",url).env("SESSION_SCHEDULER_V2_PASSWORD",password);
    }
}

impl Local {
    pub fn start() -> Result<Self, &'static str> {
        Self::launch(false)
    }

    #[cfg(any(windows, target_os = "macos"))]
    pub fn probe() -> Result<Self, &'static str> {
        Self::launch(true)
    }

    fn launch(probe: bool) -> Result<Self, &'static str> {
        let root = profile()?;
        let permissions = "Revisa los permisos de la carpeta de Session Scheduler.";
        fs::create_dir_all(&root).map_err(|_| permissions)?;
        let lock = File::options()
            .create(true)
            .truncate(false)
            .write(true)
            .open(root.join("desktop.lock"))
            .map_err(|_| permissions)?;
        lock.try_lock()
            .map_err(|_| "Session Scheduler ya está abierto. Vuelve a la primera ventana.")?;
        let binary = env::current_exe()
            .map_err(|_| "Reinstala Session Scheduler.")?
            .with_file_name(format!("session-scheduler{}", env::consts::EXE_SUFFIX));
        let reserve =
            || TcpListener::bind(("127.0.0.1", 0)).map_err(|_| "Revisa la conexión local.");
        let mcp = reserve()?;
        let read = reserve()?;
        let read_port = read.local_addr().map_err(|_| permissions)?.port();
        let guard = reserve()?;
        let guard_port = guard.local_addr().map_err(|_| permissions)?.port();
        let mcp_port = mcp.local_addr().map_err(|_| permissions)?.port();
        let mcp_key = key()?;
        let reader = key()?;
        let adapter = binary.with_file_name(if cfg!(windows) {
            "codex-acp.cmd"
        } else {
            "codex-acp"
        });
        let mut command = Command::new(binary);
        for name in env::vars_os().map(|(name, _)| name) {
            let upper = name.to_string_lossy().to_ascii_uppercase();
            if upper.starts_with("SESSION_SCHEDULER_") || upper == "SCHEDULER_DESKTOP_LOCAL_ACP" {
                command.env_remove(name);
            }
        }
        command
            .env("SESSION_SCHEDULER_HTTP_PORT", mcp_port.to_string())
            .env("SESSION_SCHEDULER_BEARER_TOKEN", &mcp_key)
            .env("SESSION_SCHEDULER_DELIVERY_PORT", guard_port.to_string())
            .env(
                "SESSION_SCHEDULER_CALLBACK_HOST",
                "connectors.api.openai.com",
            )
            .env("SESSION_SCHEDULER_LOCAL_READ_TOKEN", &reader)
            .env("SESSION_SCHEDULER_LOCAL_READ_PORT", read_port.to_string())
            .env("SESSION_SCHEDULER_ENVIRONMENT_FILE", root.join("environment.json"))
            .env("SESSION_SCHEDULER_STATE_DIR", root.join("state"))
            .env("SESSION_SCHEDULER_ACCOUNT", "desktop")
            .env("SESSION_SCHEDULER_DESKTOP_START", "1")
            .env("SESSION_SCHEDULER_PARENT_PIPE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if probe {
            // Leave the app_exiting pause in place until the next user launch.
            command.env_remove("SESSION_SCHEDULER_DESKTOP_START");
        }
        #[cfg(all(windows, debug_assertions, feature="update-fixture"))]
        command.env_remove("SESSION_SCHEDULER_CALLBACK_HOST").env_remove("SESSION_SCHEDULER_DELIVERY_PORT")
            .env("SESSION_SCHEDULER_CALLBACK_URL", env::var("FIXTURE_CALLBACK").unwrap())
            .env("SESSION_SCHEDULER_TEST_LOOPBACK_CALLBACK", "1");
        if adapter.is_file() {
            command.env("SESSION_SCHEDULER_ACP_COMMAND", &adapter);
        }
        for agent in [
            "ACP_COMMAND",
            "LOCAL_ACP",
            "OPENCODE_COMMAND",
            "V2_URL",
            "V2_PASSWORD",
            "CLAUDE_COMMAND",
            "CODEX_COMMAND",
        ] {
            if let Some(value) = env::var_os(format!("SCHEDULER_DESKTOP_{agent}")) {
                command.env(format!("SESSION_SCHEDULER_{agent}"), value);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            running_opencode(&root, &mut command);
            command.creation_flags(0x08000000);
        }
        drop((read, mcp, guard));
        let child = command.spawn().map_err(
            |_| "Comprueba que el ejecutable session-scheduler esté junto a la aplicación.",
        )?;
        let http = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .proxy(None)
                .max_redirects(0)
                .timeout_global(Some(Duration::from_secs(1)))
                .build(),
        );
        let transport = if probe { crate::Transport::offline } else { crate::Transport::new };
        let mut local = Self {
            child,
            pending: None,
            next_read: Instant::now(),
            snapshots: Reader {
                endpoint: format!("http://127.0.0.1:{read_port}"),
                reader,
                http,
            },
            _lock: lock,
            transport: transport(root, mcp_port, guard_port, mcp_key),
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while Instant::now() < deadline {
            if !local.alive() {
                return Err(permissions);
            }
            if local.list().is_ok() {
                return Ok(local);
            }
            std::thread::sleep(Duration::from_millis(80));
        }
        Err("El servicio local tardó demasiado. Revisa el acceso a loopback.")
    }

    // Establish the pause before closing the window. The local agent bounds this
    // first request to one second, and an idle core needs no polling loop.
    pub fn pause_for_exit(&self) -> Option<usize> {
        self.snapshots.quit_remaining()
    }

    // A missing response is not an idle core. Retry off the UI thread so Salir ya
    // and Windows session end remain available even when the reader stalls.
    pub fn drain(&self) -> std::sync::mpsc::Receiver<Option<usize>> {
        let reader = self.snapshots.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || loop {
            let remaining = reader.quit_remaining();
            if tx.send(remaining).is_err() || remaining == Some(0) { break; }
            std::thread::sleep(Duration::from_millis(250));
        });
        rx
    }

    pub fn exited(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(Some(_)))
    }

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn list(&mut self) -> Result<Snapshot, &'static str> {
        self.transport.refresh();
        // A manual refresh supersedes any older background result.
        self.pending = None;
        let result = self.snapshots.fetch();
        self.record(&result);
        result
    }

    fn record(&mut self, result: &SnapshotResult) {
        let now = Instant::now();
        self.next_read = now + Duration::from_secs(2);
        self.transport.health.snapshot(result.as_ref().ok(), now);
    }

    // Delivery changes independently of transport stdout. Keep one read in flight.
    pub fn poll_snapshot(&mut self) -> Option<SnapshotResult> {
        if self.pending.is_none() && (self.transport.snapshot_changed || Instant::now() >= self.next_read) {
            self.transport.snapshot_changed = false;
            let reader = self.snapshots.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            self.pending = Some(rx);
            std::thread::spawn(move || { let _ = tx.send(reader.fetch()); });
        }
        let result = match self.pending.as_ref()?.try_recv() {
            Ok(result) => result,
            Err(std::sync::mpsc::TryRecvError::Empty) => return None,
            Err(_) => Err("No se pudo consultar el servicio local."),
        };
        self.pending = None;
        if self.transport.snapshot_changed { return None; }
        self.record(&result);
        Some(result)
    }
}

impl Reader {
    fn quit_remaining(&self) -> Option<usize> {
        #[derive(serde::Deserialize)]
        struct Progress { remaining: usize }
        let mut response = self.http.post(format!("{}/quit", self.endpoint))
            .header("Authorization", format!("Bearer {}", self.reader))
            .send_empty().ok()?;
        serde_json::from_reader::<_, Progress>(response.body_mut().as_reader()).ok().map(|p| p.remaining)
    }

    fn fetch(&self) -> SnapshotResult {
        let mut response = self
            .http
            .get(format!("{}/sessions", self.endpoint))
            .header("Authorization", format!("Bearer {}", self.reader))
            .call()
            .map_err(|_| "El servicio dejó de responder. Vuelve a intentarlo.")?;
        serde_json::from_reader::<_, Snapshot>(response.body_mut().as_reader())
            .map_err(|_| "Revisa que ambos ejecutables tengan la misma versión.")
    }
}
