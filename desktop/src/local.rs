use serde::Deserialize;
use std::{
    env,
    fs::{self, File},
    net::TcpListener,
    path::PathBuf,
    process::{Child, Command, Stdio},
    time::{Duration, Instant},
};

#[derive(Deserialize)]
pub struct Session {
    pub session_id: String,
    pub agent: String,
    pub workspace: String,
    pub status: String,
    pub archived: bool,
    pub stop_reason: Option<String>,
}

#[derive(Deserialize)]
struct Snapshot {
    sessions: Vec<Session>,
    delivery: Option<String>,
}

pub struct Local {
    child: Child,
    endpoint: String,
    reader: String,
    http: ureq::Agent,
    _lock: File,
    pub transport: crate::transport::Transport,
    pub delivery: Option<String>,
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

fn profile() -> Result<PathBuf, &'static str> {
    if let Some(path) = env::var_os("SCHEDULER_DESKTOP_PROFILE") {
        return Ok(path.into());
    }
    #[cfg(windows)]
    let base = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    #[cfg(not(windows))]
    let base = env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support"));
    Ok(base
        .ok_or("Revisa el perfil de usuario.")?
        .join("Session Scheduler"))
}

fn key() -> Result<String, &'static str> {
    let mut bytes = [0; 32];
    getrandom::fill(&mut bytes)
        .map_err(|_| "Reinicia la aplicación para generar el acceso local.")?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

impl Local {
    pub fn start() -> Result<Self, &'static str> {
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
            if name
                .to_string_lossy()
                .to_ascii_uppercase()
                .starts_with("SESSION_SCHEDULER_")
            {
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
            .env("SESSION_SCHEDULER_STATE_DIR", root.join("state"))
            .env("SESSION_SCHEDULER_ACCOUNT", "desktop")
            .env("SESSION_SCHEDULER_PARENT_PIPE", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        if adapter.is_file() {
            command.env("SESSION_SCHEDULER_ACP_COMMAND", &adapter);
        }
        for agent in ["ACP_COMMAND", "OPENCODE_COMMAND"] {
            if let Some(path) = env::var_os(format!("SCHEDULER_DESKTOP_{agent}")) {
                command.env(format!("SESSION_SCHEDULER_{agent}"), path);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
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
        let mut local = Self {
            child,
            endpoint: format!("http://127.0.0.1:{read_port}/sessions"),
            reader,
            http,
            _lock: lock,
            transport: crate::transport::Transport::new(root, mcp_port, guard_port, mcp_key),
            delivery: None,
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

    pub fn alive(&mut self) -> bool {
        matches!(self.child.try_wait(), Ok(None))
    }

    pub fn list(&mut self) -> Result<Vec<Session>, &'static str> {
        self.transport.refresh();
        let mut response = self
            .http
            .get(&self.endpoint)
            .header("Authorization", format!("Bearer {}", self.reader))
            .call()
            .map_err(|_| "El servicio dejó de responder. Vuelve a intentarlo.")?;
        serde_json::from_reader::<_, Snapshot>(response.body_mut().as_reader())
            .map(|snapshot| {
                self.delivery = snapshot.delivery;
                snapshot.sessions
            })
            .map_err(|_| "Revisa que ambos ejecutables tengan la misma versión.")
    }
}
