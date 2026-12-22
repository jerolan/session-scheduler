use serde_json::{Value,json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

use scheduler_desktop::workspaces;
use workspaces::Workspace;

pub struct Transport {
    pub health: crate::health::Health,
    pub mode: &'static str,
    pub notice: Option<&'static str>,
    pub tunnel: &'static str,
    pub access: &'static str,
    pub subscription: &'static str,
    pub resource: Option<String>,
    pub workspaces: Vec<Workspace>,
    pub phase:String,
    pub route_failed: bool,
    pub consent:Option<String>,
    pub verified:bool,
    pub snapshot_changed:bool,
    pub authorized:bool,
    pub grant_revoked:bool,
    pub destination:Option<String>,
    managed:bool,
    directory: PathBuf,
    port: u16,
    guard: u16,
    key: String,
    process: Option<Child>,
    events: Option<Receiver<String>>,
    connection: Option<Value>,
    retry_seconds: u64,
    restart_at: Option<Instant>,
    probe_at: Option<Instant>,
    cleanup_retry: Instant,
    cleanup_deadline: Instant,
}

impl Transport {
    pub fn new(directory: PathBuf, port: u16, guard: u16, key: String) -> Self {
        let mut transport = Self::offline(directory, port, guard, key);
        if let Some(policy)=fs::read(transport.directory.join("environment.json")).ok()
            .and_then(|b|serde_json::from_slice::<Value>(&b).ok()) {
            transport.restore(&policy);
        }
        transport
    }

    pub fn offline(directory: PathBuf, port: u16, guard: u16, key: String) -> Self {
        Self {
            health: Default::default(),
            workspaces: workspaces::read(&directory.join("state")).unwrap_or_default(),
            phase:"local".into(),
            route_failed: false,
            consent:None,verified:false,snapshot_changed:false,grant_revoked:false,authorized:false,destination:None,managed:false,
            directory,
            port,
            guard,
            key,
            mode: "",
            notice: None,
            tunnel: "Pendiente de configuración",
            access: "Pendiente",
            subscription: "Pendiente",
            resource: None,
            process: None,
            events: None,
            connection: None,
            retry_seconds: 1,
            restart_at: None,
            probe_at: None,
            cleanup_retry: Instant::now(),
            cleanup_deadline: Instant::now(),
        }
    }

    fn apply_registry(&mut self, saved: std::io::Result<(Vec<Workspace>, workspaces::Change)>) -> Result<(), &'static str> {
        let (entries, change) = saved.map_err(|error| match error.kind() {
            std::io::ErrorKind::InvalidInput => "Indica un nombre y la ruta absoluta de una carpeta existente.",
            _ => "No se pudo guardar el registro de workspaces.",
        })?;
        self.workspaces = entries;
        match change {
            workspaces::Change::Existing(_) => Err("La carpeta ya está registrada."),
            workspaces::Change::Missing => Err("El workspace ya no está registrado."),
            _ => Ok(()),
        }
    }

    pub fn add_workspace(&mut self, name: &str, folder: &str) -> Result<(), &'static str> {
        let name = name.trim();
        if name.is_empty() { return Err("Indica un nombre y la ruta absoluta de una carpeta existente."); }
        self.apply_registry(workspaces::register(&self.directory.join("state"), std::path::Path::new(folder.trim()), Some(name.to_owned())))
    }

    pub fn remove_workspace(&mut self, path: &std::path::Path) -> Result<(), &'static str> {
        self.apply_registry(workspaces::remove(&self.directory.join("state"), path))
    }

    fn save_policy(&self, policy: &Value) -> std::io::Result<()> {
        let file = self.directory.join("environment.json");
        let tmp = self.directory.join("environment.json.new");
        fs::write(&tmp, serde_json::to_vec(policy)?)?;
        fs::rename(tmp, file)
    }

    pub fn publish(&mut self, input: Value) {
        if !self.mode.is_empty() { return; }
        let mode = input["mode"].as_str().unwrap_or_default();
        let Ok(random) = getrandom::u64().and_then(|hi| getrandom::u64().map(|lo| ((hi as u128)<<64) | lo as u128)) else { self.notice = Some("No se pudo crear la conexión."); return };
        let mut config = json!({"mode":mode,"nativeOpenCode":input["nativeOpenCode"]==true,"generation":format!("{random:032x}")});
        if mode == "https" || mode == "secure" {
            let port = input.get("port").map_or(49211, |v| v.as_u64().unwrap_or(0));
            if !(1..=65535).contains(&port) || port == self.port as u64 || port == self.guard as u64 {
                self.notice = Some("Elige otro puerto para el ingreso MCP."); return;
            }
            config["port"] = json!(port);
            if mode == "https" {
                let url = input["resource"].as_str().unwrap_or_default().trim().to_ascii_lowercase();
                let host = url.strip_prefix("https://").and_then(|u|u.strip_suffix("/mcp")).unwrap_or_default();
                if !host.contains('.') || host.len()>253 || host.ends_with(".trycloudflare.com")
                    || host.ends_with(".localhost") || host.ends_with(".local") || host.parse::<std::net::IpAddr>().is_ok()
                    || !host.bytes().all(|b|b.is_ascii_alphanumeric() || b==b'.' || b==b'-') {
                    self.notice = Some("Usa una URL pública estable como https://mcp.ejemplo.com/mcp, sin credenciales."); return;
                }
                config["resource"]=json!(url);
            } else {
                let ready = input["readyPort"].as_u64().unwrap_or_default();
                let name = input["platformWorkspace"].as_str().unwrap_or_default().trim();
                if !(1..=65535).contains(&ready) || ready == port || name.is_empty() || name.len()>128
                    || name.chars().any(char::is_control) || name.starts_with("sk-") {
                    self.notice = Some("Comprueba el workspace de Platform y los dos puertos distintos."); return;
                }
                config["readyPort"]=json!(ready);
                config["platformWorkspace"]=json!(name);
            }
        } else if mode != "open" { return; }
        let mut policy = json!({"connection":config});
        if mode == "secure" {
            let ceiling = input["runtimeModeCeiling"].as_str().unwrap_or("read-only");
            if !LEVELS.iter().any(|(value,_)| *value == ceiling) { return; }
            policy["runtimeModeCeiling"] = json!(ceiling);
            policy["connection"]["idleExpiry"] = json!(input["idleExpiry"] == true);
        }
        if self.save_policy(&policy).is_err() {
            self.notice=Some("No se guardó el alcance. No se publicó nada."); return;
        }
        self.restore(&policy);
    }

    fn restore(&mut self, policy: &Value) {
        if policy.get("revoked").is_some_and(|v|v!=false) {
            self.connection = policy.get("cleanup").cloned();
            if self.connection.is_some() {
                self.mode = match policy["cleanup"]["mode"].as_str() {
                    Some("open") => "open", Some("https") => "https", Some("secure") => "secure", _ => "cleanup",
                };
                self.phase = "cleanup_pending".into();
                self.access = "Bloqueado";
                self.subscription = "Pendiente de retirar";
                self.retry();
            } else {
                self.mode = "";
                self.phase = "revoked".into();
                self.tunnel = "Local";
                self.access = "Revocado";
                self.subscription = "Sin acceso";
                self.notice = None;
            }
            return;
        }
        let config=&policy["connection"];
        self.mode=match config["mode"].as_str() {
            Some("open")=>"open",Some("https")=>"https",Some("secure")=>"secure",_=>return,
        };
        self.destination=config["port"].as_u64().map(|p|format!("http://127.0.0.1:{p}/mcp"));
        self.resource=config["resource"].as_str().map(String::from);
        self.subscription="Sin comprobar en esta apertura";
        self.grant_revoked=false;
        self.managed=true;
        self.connection=Some(config.clone());
        self.retry();
    }

    pub fn can_check(&self) -> bool {
        if self.phase == "cleanup_pending" { return false; }
        match self.process {
            Some(_) => matches!(self.mode, "https" | "secure"),
            None => self.managed,
        }
    }

    pub fn check_route(&mut self) {
        if self.can_check() {
            self.retry();
        }
    }

    pub fn retry(&mut self) {
        if self.phase == "cleanup_pending" {
            if self.process.is_none() { self.start_cleanup(); }
            return;
        }
        if self.mode.is_empty() {return;}
        self.retry_seconds = 1;
        self.restart_at = None;
        self.probe_at = None;
        self.start_route(Instant::now());
    }

    fn start_route(&mut self, now: Instant) {
        self.notice=None;
        if self.process.is_some() {
            self.control("check", ""); return;
        }
        self.health.restarting();
        self.phase="publishing".into();
        self.tunnel="Comprobando conexión";
        if let Err(error) = self.launch() {
            use std::io::ErrorKind;
            match error.kind() {
                ErrorKind::NotFound => self.health.observe(self.mode, "package_missing"),
                ErrorKind::PermissionDenied => self.health.observe(self.mode, "permission_denied"),
                _ => None,
            };
            self.transport_failed(now);
        }
    }

    fn next_retry(seconds: &mut u64, now: Instant) -> Instant {
        let at = now + Duration::from_secs(*seconds);
        *seconds = (2 * *seconds).min(60);
        at
    }

    fn transport_failed(&mut self, now: Instant) {
        self.stop();
        if self.health.exited() == crate::health::Classification::Transient {
            self.restart_at = Some(Self::next_retry(&mut self.retry_seconds, now));
        }
        self.route_failed=true; self.phase="failed".into(); self.consent=None; self.verified=false; self.authorized=false;
        self.tunnel = if self.restart_at.is_some() { "Reintentando conexión…" } else { "Sin conexión" };
        self.access = "Sin conexión";
        self.subscription = "Sin comprobar";
    }

    pub fn revoke(&mut self) {
        if self.phase == "cleanup_pending" {
            self.retry();
            return;
        }
        let Some(config) = &self.connection else { return; };
        let pending = json!({"revoked":true,"cleanup":config});
        if self.save_policy(&pending).is_err() {
            self.managed = false;
            self.stop();
            self.route_failed=true; self.phase="failed".into();
            self.notice=Some("Transporte detenido. No se guardó la revocación. Reintenta antes de cerrar.");
            return;
        }
        self.stop();
        self.managed=false;
        self.health.unpublish();
        self.resource=None; self.destination=None; self.consent=None;
        self.authorized=false; self.verified=false;
        self.route_failed = false;
        self.restore(&pending);
    }

    fn start_cleanup(&mut self) {
        self.tunnel = "Local · limpieza de revocación pendiente";
        self.notice = Some("El acceso está bloqueado. La app reintentará retirar los avisos y las credenciales.");
        self.cleanup_retry = Instant::now() + Duration::from_secs(5);
        self.cleanup_deadline = Instant::now() + Duration::from_secs(20);
        if self.launch().is_err() { self.stop(); }
    }

    fn refresh_cleanup(&mut self) {
        if self.events.is_none() {
            if Instant::now() >= self.cleanup_retry { self.start_cleanup(); }
            return;
        }
        let generation = self.connection.as_ref().and_then(|c| c["generation"].as_str());
        match self.events.as_ref().unwrap().try_recv() {
            Ok(event) if event.strip_prefix("cleanup_complete ").is_some_and(|value| Some(value) == generation) => {
                self.stop();
                let complete = json!({"revoked":true});
                if self.save_policy(&complete).is_ok() { self.restore(&complete); }
            }
            Ok(_) | Err(TryRecvError::Disconnected) => self.stop(),
            Err(TryRecvError::Empty) if Instant::now() >= self.cleanup_deadline => self.stop(),
            Err(TryRecvError::Empty) => {}
        }
    }

    fn control(&mut self, action:&str, handle:&str) {
        self.send_control(action,handle,None,false);
    }
    fn send_control(&mut self, action:&str, handle:&str, ceiling:Option<&str>, idle:bool) {
        if self.phase == "cleanup_pending" { return; }
        let msg=json!({"action":action,"handle":handle,"idleExpiry":idle,"runtimeModeCeiling":ceiling});
        if !self.process.as_mut().and_then(|p|p.stdin.as_mut()).is_some_and(|pipe|writeln!(pipe,"{msg}").is_ok()) {
            self.notice=Some("No hay conexión con el transporte. Actualiza y reintenta.");
        }
    }
    pub fn approve(&mut self, handle:&str, ceiling:&str, idle:bool) { self.send_control("approve",handle,Some(ceiling),idle); }
    pub fn deny(&mut self, handle:&str) { self.control("deny",handle); }
    pub fn copy_bearer(&mut self) { if self.mode=="secure" { self.control("copy",""); } }

    pub fn stop(&mut self) {
        self.restart_at = None;
        self.probe_at = None;
        if let Some(mut child) = self.process.take() {
            drop(child.stdin.take());
            for _ in 0..20 {
                if matches!(child.try_wait(),Ok(Some(_))) {break;}
                std::thread::sleep(std::time::Duration::from_millis(25));
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        self.events = None;
    }

    #[cfg(test)]
    pub fn connect(&mut self, mode: &'static str) {
        let settings = fs::read(self.directory.join("connection.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<serde_json::Value>(&bytes).ok());
        let config = settings.as_ref().and_then(|settings| settings.get(mode));
        let configured = config.is_some_and(|route| match mode {
            "secure" => {
                ["port", "readyPort"]
                    .iter()
                    .all(|field| matches!(route[field].as_u64(), Some(1..=65535)))
                    && route["port"] != route["readyPort"]
            }
            "open" => {
                ["issuer", "clientId", "subject", "introspectionClient"]
                    .iter()
                    .all(|field| {
                        route[field]
                            .as_str()
                            .is_some_and(|value| !value.trim().is_empty())
                    })
                    && route["issuer"]
                        .as_str()
                        .is_some_and(|url| url.starts_with("https://"))
            }
            _ => false,
        });
        if !configured {
            self.notice = Some(match mode {
                "secure" => {
                    "En connection.json, añade secure con port y readyPort distintos. Inicia el cliente externo."
                }
                _ => {
                    "En connection.json, añade open con issuer HTTPS, clientId, subject e introspectionClient."
                }
            });
            return;
        }
        if fs::write(self.directory.join("route"), mode).is_err() {
            self.notice = Some("No se guardó la ruta. Revisa los permisos del perfil.");
            return;
        }
        self.notice = None;
        self.stop();
        self.mode = mode;
        self.access = "Pendiente";
        self.subscription = "Pendiente";
        self.resource = None;
        if self.launch().is_err() {
            self.stop();
            self.tunnel = "Revisa el paquete del transporte y los permisos del perfil.";
        }
    }

    fn launch(&mut self) -> std::io::Result<()> {
        #[cfg(not(test))]
        let binary = std::env::current_exe()?;
        #[cfg(not(test))]
        let root = binary.parent().unwrap();
        #[cfg(test)]
        let root = self.directory.as_path();
        fs::metadata(root.join("transport/main.js"))?;
        let mut command = Command::new(root.join(format!("node{}", std::env::consts::EXE_SUFFIX)));
        command
            .arg(root.join("transport/main.js"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        command
            .env_remove("SCHEDULER_DESKTOP_V2_PASSWORD")
            .env_remove("SCHEDULER_DESKTOP_LOCAL_ACP")
            .env_remove("SESSION_SCHEDULER_LOCAL_ACP");
        command.env_remove("NODE_OPTIONS").env_remove("NODE_PATH");
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        self.process = Some(command.spawn()?);
        let child = self.process.as_mut().unwrap();
        let init = if self.phase == "cleanup_pending" {
            json!({"directory":self.directory,"port":self.port,"key":self.key,"cleanup":true,
                "generation":self.connection.as_ref().and_then(|c| c["generation"].as_str())})
        } else {
            json!({"directory":self.directory,"mode":self.mode,"port":self.port,"guardPort":self.guard,"key":self.key,"managed":self.managed})
        };
        writeln!(child.stdin.as_mut().unwrap(), "{init}")?;
        let output = BufReader::new(child.stdout.take().unwrap());
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for line in output.lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        self.events = Some(rx);
        self.route_failed = false;
        if self.phase != "cleanup_pending" { self.tunnel = "Conectando…"; }
        Ok(())
    }

    fn ready_phase(&self) -> String {
        match (self.authorized, self.verified) {
            (false, _) => "authorize",
            (true, false) => "verify",
            (true, true) => "manage",
        }.into()
    }

    #[cfg(test)]
    pub fn receive(&mut self, event: &str) {
        let (tx, rx) = mpsc::channel();
        self.events = Some(rx);
        tx.send(event.into()).unwrap();
        self.refresh();
    }

    pub fn refresh(&mut self) {
        self.refresh_at(Instant::now());
    }

    fn refresh_at(&mut self, now: Instant) {
        self.poll_transport(now);
        self.health.tick_route(now);
    }

    fn poll_transport(&mut self, now: Instant) {
        if let Ok(entries) = workspaces::read(&self.directory.join("state")) {
            if entries != self.workspaces {
                self.workspaces = entries;
                self.snapshot_changed = true;
            }
        }
        if self.phase == "cleanup_pending" { self.refresh_cleanup(); return; }
        if self.probe_at.is_some_and(|at| now >= at) {
            self.probe_at = None;
            self.control("check", "");
        }
        if self.restart_at.is_some_and(|at| now >= at) {
            self.restart_at = None;
            self.start_route(now);
        }
        // The reader may still be forwarding the terminal cause after try_wait succeeds.
        // Wait for EOF across UI ticks, never block the UI thread on the reader.
        let exited = self.process.as_mut().is_some_and(|p| matches!(p.try_wait(), Ok(Some(_))));
        if let Some(events) = &self.events {
            loop {
                let event = match events.try_recv() {
                    Ok(event) => event,
                    Err(TryRecvError::Empty) => return,
                    Err(TryRecvError::Disconnected) => break,
                };
                if self.grant_revoked && matches!(event.as_str(), "accepted" | "read_verified") {
                    continue;
                }
                if let Some(failure) = self.health.observe(self.mode, &event) {
                    use crate::health::RouteFailure;
                    self.probe_at = (failure == RouteFailure::Unreachable).then(|| Self::next_retry(&mut self.retry_seconds, now));
                    if self.mode == "https" { self.tunnel = "Sin conexión"; }
                    self.route_failed = true;
                    self.phase = "failed".into();
                    self.notice = Some(failure.message());
                    continue;
                }
                match event.as_str() {
                    "deadline_changed" => self.snapshot_changed=true,
                    "authorized" => {self.grant_revoked=false;self.snapshot_changed=true; self.authorized=true; self.phase="verify".into(); self.consent=None; self.access="Autorizado · falta comprobar lectura";}
                    "read_verified" => {self.authorized=true;self.verified=true;self.phase="manage".into();self.access="Lectura MCP comprobada";}
                    "verified" => {
                        self.probe_at = Some(now + Duration::from_secs(10));
                        if self.route_failed { self.notice = None; }
                        self.retry_seconds = 1;
                        self.route_failed = false;
                        self.tunnel = "HTTPS verificado";
                        self.phase = self.ready_phase();
                    }
                    "revoked" => {self.grant_revoked=true;self.snapshot_changed=true; self.authorized=false;self.verified=false;self.phase="authorize".into(); self.access="Autorización revocada"; self.consent=None;}
                    "copied" => self.notice=Some("Credencial copiada. Pégala solo en ChatGPT y limpia el portapapeles."),
                    "control_failed"=>self.notice=Some("La solicitud ya no está disponible. Actualiza la conexión."),
                    "consent_closed"=>self.consent=None,
                    line if line.starts_with("expired ") && self.consent.as_deref()==Some(&line[8..]) => {
                        self.consent=None;
                        self.notice=Some("El código venció. Reinicia la autorización en ChatGPT.");
                    }
                    line if line.starts_with("consent ") => {self.notice=None;self.consent=Some(line[8..].to_owned());},
                    "credential_required" if self.managed => self.notice=Some("No se puede acceder al almacén de credenciales de Windows."),
                    "credential_required" => {
                        self.notice = Some(match self.mode {
                            "secure" => {
                                "Guarda el bearer MCP (mín. 32 caracteres) en el llavero Session Scheduler. Usa --entry secure."
                            }
                            _ => {
                                "Guarda el secreto de introspección en el llavero Session Scheduler. Usa --entry open."
                            }
                        });
                    }
                    "oauth_challenge" => {
                        self.access = "OAuth solicitado · pendiente de autorización"
                    }
                    "connected" => {self.retry_seconds=1;self.route_failed=false;self.tunnel = "Enlazado";self.phase = self.ready_phase();},
                    "unsubscribed" => self.subscription = "Suscripción retirada",
                    "disconnected" | "reconnecting" if self.mode == "open" => {
                        self.route_failed = false;
                        self.phase = "reconnecting".into();
                        self.tunnel = "Reconectando";
                    }
                    "disconnected" | "reconnecting" => { self.route_failed=true; self.phase="failed".into(); self.tunnel = "Revisa la conexión del túnel"; },
                    "denied" if self.mode == "secure" => {
                        self.access = "Acceso rechazado · revisa el bearer de Secure MCP Tunnel"
                    }
                    "denied" => self.access = "Acceso rechazado · vuelve a enlazar la app",
                    "accepted" => { self.authorized=true; if !self.verified {self.phase="verify".into();self.access = "Solicitud MCP autorizada";} },
                    "core_rejected" => self.access = "Solicitud rechazada por el Scheduler",
                    "unavailable" => self.access = "Revisa el proveedor de autorización",
                    "acknowledged" => {
                        self.subscription = "Dot confirmó la recepción de un aviso";
                        self.snapshot_changed = true;
                    }
                    "subscribed" => {
                        self.subscription = "Última suscripción aceptada · challenge confirmado"
                    }
                    "subscription_failed" => {
                        self.subscription = "Revisa el callback y el challenge firmado"
                    }
                    line if line.starts_with("url https://") => {
                        self.resource = Some(line[4..].to_owned())
                    }
                    _ => {}
                }
            }
        }
        if exited {
            self.transport_failed(now);
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    fn fixture(script: &str) -> Transport {
        let mut app = test_transport();
        let root = app.directory.clone();
        fs::create_dir_all(root.join("transport")).unwrap();
        std::os::unix::fs::symlink("/bin/bash", root.join("node")).unwrap();
        fs::write(root.join("transport/main.js"), format!("read -r init\n{script}\n")).unwrap();
        app.publish(json!({"mode":"open"}));
        app
    }

    #[cfg(unix)]
    fn until(app: &mut Transport, ready: impl Fn(&Transport) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while !ready(app) {
            assert!(Instant::now() < deadline, "{} {:?}", app.phase, app.notice);
            app.refresh();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[cfg(unix)]
    fn observe_exit(app: &mut Transport, now: Instant) {
        let deadline = Instant::now() + Duration::from_secs(3);
        while app.process.is_some() {
            assert!(Instant::now() < deadline, "child did not exit");
            app.refresh_at(now);
            std::thread::yield_now();
        }
    }

    #[cfg(unix)]
    #[test]
    fn own_tunnel_detects_outage_without_user_action() {
        let mut app = fixture(r#"echo verified
            read -r command && [[ $command == *check* ]] && echo unreachable
            read -r command"#);
        app.mode = "https";
        until(&mut app, |t| t.tunnel == "HTTPS verificado");
        app.refresh_at(Instant::now() + Duration::from_secs(10));
        until(&mut app, |t| t.health.first_failure() == Some(crate::health::Stage::Route));
        assert_ne!(app.tunnel, "HTTPS verificado");
        fs::remove_dir_all(&app.directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn unreachable_https_backs_off_until_manual_check() {
        let mut app = test_transport();
        app.mode = "https";
        let child = Command::new("cat").stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
        app.process = Some(child);
        let (tx, rx) = mpsc::channel();
        app.events = Some(rx);
        let mut now = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60, 0, 1] {
            tx.send("unreachable".into()).unwrap();
            app.refresh_at(now);
            now += Duration::from_secs(seconds);
            if seconds == 0 {
                app.check_route();
            } else {
                app.refresh_at(now - Duration::from_millis(1));
                app.control("boundary", "");
                app.refresh_at(now);
            }
            app.control("end", "");
        }
        let output = app.process.take().unwrap().wait_with_output().unwrap();
        let requests = String::from_utf8(output.stdout).unwrap();
        let mut actions = requests.lines().map(|line| serde_json::from_str::<Value>(line).unwrap()["action"].clone());
        for attempt in 1..=10 {
            if attempt != 9 { assert_eq!(actions.next(), Some(json!("boundary"))); }
            assert_eq!(actions.next(), Some(json!("check")));
            assert_eq!(actions.next(), Some(json!("end")));
        }
        assert_eq!(actions.next(), None);
    }

    #[cfg(unix)]
    #[test]
    fn open_outage_warns_only_after_one_continuous_minute() {
        let mut app = test_transport();
        app.mode = "open";
        let (tx, rx) = mpsc::channel();
        app.events = Some(rx);
        let start = Instant::now();
        for (second, event) in [(0, "disconnected"), (59, "reconnecting"), (60, "reconnecting")] {
            tx.send(event.into()).unwrap();
            app.refresh_at(start + Duration::from_secs(second));
            assert!(crate::connections::banner(&app.health).is_none());
        }
        app.refresh_at(start + Duration::from_millis(60001));
        assert_eq!(crate::connections::banner_message(&app.health).as_deref(), Some("OpenTunnel se desconectó."));
        tx.send("connected".into()).unwrap();
        app.refresh_at(start + Duration::from_secs(62));
        assert!(crate::connections::banner(&app.health).is_none());
        tx.send("disconnected".into()).unwrap();
        app.refresh_at(start + Duration::from_secs(63));
        assert!(crate::connections::banner(&app.health).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn crash_after_request_denial_still_restarts() {
        let mut app = fixture("echo connected; echo denied; exit 1");
        let now = Instant::now();
        observe_exit(&mut app, now);
        app.refresh_at(now + Duration::from_secs(1));
        assert!(app.process.is_some());
        fs::remove_dir_all(&app.directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn killed_transport_recovers_without_intervention() {
        let mut app = fixture("echo connected; read -r command");
        until(&mut app, |t| t.tunnel == "Enlazado");
        app.process.as_mut().unwrap().kill().unwrap();
        until(&mut app, |t| t.route_failed);
        until(&mut app, |t| t.tunnel == "Enlazado");
        assert!(app.health.problems().is_empty());
        fs::remove_dir_all(&app.directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn repeated_exits_back_off_and_keep_retrying_at_sixty_seconds() {
        let mut app = fixture("exit 1");
        let mut now = Instant::now();
        for seconds in [1, 2, 4, 8, 16, 32, 60, 60, 60] {
            observe_exit(&mut app, now);
            now += Duration::from_secs(seconds);
            app.refresh_at(now - Duration::from_millis(1));
            assert!(app.process.is_none(), "early restart at {seconds}s");
            app.refresh_at(now);
            assert!(app.process.is_some(), "missed restart at {seconds}s");
        }
        fs::remove_dir_all(&app.directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn check_route_restarts_immediately_and_resets_wait() {
        let mut app = fixture("exit 1");
        let now = Instant::now();
        observe_exit(&mut app, now);
        assert!(app.can_check());
        app.check_route();
        observe_exit(&mut app, now);
        app.refresh_at(now + Duration::from_secs(1));
        assert!(app.process.is_some());
        fs::remove_dir_all(&app.directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn permanent_exit_keeps_specific_banner_and_never_relaunches() {
        for (event, cause) in [
            ("port_in_use", "El puerto del transporte está en uso."),
            ("credential_required", "Faltan credenciales o no se puede acceder al almacén de credenciales."),
            ("identity_missing", "Falta la identidad de OpenTunnel."),
            ("startup_denied", "Se denegó el acceso a Dot."),
            ("configuration_failed", "No se pudo leer o validar la configuración de la ruta."),
            ("package_missing", "Falta el paquete de transporte. Reinstala la aplicación."),
        ] {
            let mut app = fixture(&format!("echo {event}; echo configuration_failed; exit 1"));
            observe_exit(&mut app, Instant::now());
            assert_eq!(crate::connections::banner_message(&app.health).as_deref(), Some(cause));
            app.refresh_at(Instant::now() + Duration::from_secs(120));
            assert!(app.process.is_none(), "{event}");
            assert!(app.can_check());
            fs::remove_dir_all(&app.directory).unwrap();
        }
    }

    #[test]
    fn missing_package_blocks_restart_until_checked() {
        let mut app = test_transport();
        fs::create_dir(&app.directory).unwrap();
        app.publish(json!({"mode":"open"}));
        assert_eq!(crate::connections::banner_message(&app.health).as_deref(), Some("Falta el paquete de transporte. Reinstala la aplicación."));
        assert!(app.can_check());
        app.refresh_at(Instant::now() + Duration::from_secs(120));
        assert_eq!(app.phase, "failed");
        fs::remove_dir_all(&app.directory).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn non_executable_transport_reports_permissions() {
        let mut app = test_transport();
        let root = app.directory.clone();
        fs::create_dir_all(root.join("transport")).unwrap();
        fs::write(root.join("transport/main.js"), "").unwrap();
        fs::write(root.join("node"), "").unwrap();
        app.publish(json!({"mode":"open"}));
        assert_eq!(crate::connections::banner_message(&app.health).as_deref(), Some("Faltan permisos para ejecutar el transporte."));
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn live_registry_keeps_dot_changes_during_owner_edits() {
        let mut app = test_transport();
        let root = app.directory.clone();
        fs::create_dir_all(&root).unwrap();
        let mut dot = Transport::new(root.clone(),0,0,String::new());
        dot.add_workspace("Dot",root.to_str().unwrap()).unwrap();
        app.refresh();
        assert_eq!(app.workspaces.len(),1);
        app.add_workspace("Owner",root.join("state").to_str().unwrap()).unwrap();
        dot.remove_workspace(&root.canonicalize().unwrap()).unwrap();
        app.refresh();
        assert_eq!(app.workspaces.len(),1);
        assert_eq!(app.workspaces[0].name,"Owner");
        fs::remove_dir_all(root).unwrap();
    }

    fn test_transport() -> Transport {
        let root = std::env::temp_dir().join(format!("scheduler-{}", getrandom::u64().unwrap()));
        Transport::new(root, 0, 0, String::new())
    }

    #[test]
    fn registry_survives_restart_and_removal() {
        let mut app = test_transport();
        let root = app.directory.clone();
        fs::create_dir_all(&root).unwrap();
        app.add_workspace("First",root.to_str().unwrap()).unwrap();
        app.add_workspace("Second",root.join("state").to_str().unwrap()).unwrap();
        let mut next = Transport::new(root.clone(),0,0,String::new());
        assert_eq!(next.workspaces.len(),2);
        next.remove_workspace(&root.canonicalize().unwrap()).unwrap();
        let last = Transport::new(root.clone(),0,0,String::new());
        assert_eq!(last.workspaces[0].name,"Second");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn secure_bearer_has_read_only_ceiling_unless_selected() {
        for selected in [None,Some("full-access")] {
            let mut app = test_transport();
            let root = app.directory.clone();
            fs::create_dir(&root).unwrap();
            let mut input = json!({"mode":"secure","platformWorkspace":"Trial","readyPort":49212});
            if let Some(value) = selected { input["runtimeModeCeiling"] = json!(value); }
            app.publish(input);
            let policy: Value = serde_json::from_slice(&fs::read(root.join("environment.json")).unwrap()).unwrap();
            assert_eq!(policy["runtimeModeCeiling"],selected.unwrap_or("read-only"));
            drop(app);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn local_by_default_and_revocation_survives_restart() {
        let mut app = test_transport();
        let root = app.directory.clone();
        fs::create_dir(&root).unwrap();
        assert_eq!(app.mode, "");
        assert!(!root.join("environment.json").exists());
        app.publish(serde_json::json!({"mode":"https","resource":"https://secret@host.example/mcp"}));
        assert!(!root.join("environment.json").exists());
        app.publish(serde_json::json!({"mode":"https","resource":"https://host.example/mcp"}));
        let policy = || serde_json::from_slice::<serde_json::Value>(&fs::read(root.join("environment.json")).unwrap()).unwrap();
        assert!(policy().get("runtimeModeCeiling").is_none());
        assert_eq!(app.destination.as_deref(),Some("http://127.0.0.1:49211/mcp"));
        let generation=policy()["connection"]["generation"].clone();
        app.receive("tls_failed");
        app.revoke();
        assert!(app.health.problems().is_empty());
        assert_eq!(policy()["revoked"], true);
        assert_eq!(policy()["cleanup"]["mode"], "https");
        assert_eq!(policy()["cleanup"]["generation"], generation);
        assert_eq!(app.phase, "cleanup_pending");
        drop(app);
        let mut next = Transport::new(root.clone(),0,0,String::new());
        assert!(next.resource.is_none());
        assert!(!next.authorized);
        assert_eq!(next.phase, "cleanup_pending");
        next.publish(json!({"mode":"open"}));
        assert_eq!(policy()["cleanup"]["generation"], generation);
        next.stop();
        let (tx,rx) = mpsc::channel();
        next.events = Some(rx);
        tx.send("cleanup_complete 00000000000000000000000000000000".into()).unwrap();
        next.refresh();
        assert_eq!(next.phase, "cleanup_pending");
        let (tx,rx) = mpsc::channel();
        next.events = Some(rx);
        tx.send(format!("cleanup_complete {}", generation.as_str().unwrap())).unwrap();
        next.refresh();
        assert_eq!(policy(),json!({"revoked":true}));
        assert_eq!(next.phase, "revoked");
        assert_eq!(next.mode, "");
        let reopened = Transport::new(root.clone(),0,0,String::new());
        assert_eq!(reopened.phase, "revoked");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn doctor_explains_how_to_provision_each_mode() {
        for (mode, field, credential) in [
            ("open", "introspectionClient", "secreto"),
            ("secure", "readyPort", "bearer"),
        ] {
            let mut transport = test_transport();
            transport.connect(mode);
            assert!(transport.notice.unwrap().contains(field));
            transport.mode = mode;
            transport.notice = None;
            let (tx, rx) = mpsc::channel();
            transport.events = Some(rx);
            tx.send("credential_required".into()).unwrap();
            transport.refresh();
            assert!(transport.notice.unwrap().contains(credential));
        }
    }

    #[test]
    fn route_exit_preserves_url_until_replaced() {
        let mut transport = test_transport();
        transport.mode = "open";
        transport.receive("url https://first.example/mcp");
        let mut child = Command::new(std::env::current_exe().unwrap())
            .arg("--list").stdout(Stdio::null()).spawn().unwrap();
        child.wait().unwrap();
        transport.process = Some(child);
        transport.refresh();
        assert!(transport.route_failed);
        use crate::health::{Classification, Problem, Stage};
        assert_eq!(transport.health.problems(), [Problem::TransportExited]);
        assert_eq!(Problem::TransportExited.classification(), Classification::Transient);
        assert_eq!(transport.health.first_failure(), Some(Stage::Tunnel));
        assert_eq!(transport.resource.as_deref(), Some("https://first.example/mcp"));
        transport.receive("url https://next.example/mcp");
        assert_eq!(transport.resource.as_deref(), Some("https://next.example/mcp"));
    }

    #[test]
    fn oauth_changes_refresh_the_displayed_level_including_reauthorization() {
        let mut app = test_transport();
        let (tx,rx) = mpsc::channel();
        app.events = Some(rx);
        for event in ["authorized", "deadline_changed", "authorized", "revoked"] {
            tx.send(event.to_string()).unwrap();
            app.refresh();
            assert!(std::mem::take(&mut app.snapshot_changed),"{event}");
        }
    }

    #[test]
    fn authorized_route_recovers_after_failure() {
        for event in ["connected", "verified"] {
            let mut transport = test_transport();
            let (tx, rx) = mpsc::channel();
            transport.events = Some(rx);
            for status in ["authorized", "disconnected", event] {
                tx.send(status.into()).unwrap();
                transport.refresh();
            }
            assert_ne!(transport.phase, "failed", "{event}");
            assert!(transport.authorized);
        }
    }

    #[test]
    fn doctor_distinguishes_oauth_discovery_from_a_rejected_grant() {
        let mut transport = test_transport();
        transport.mode = "open";
        let (tx, rx) = mpsc::channel();
        transport.events = Some(rx);
        tx.send("oauth_challenge".into()).unwrap();
        transport.refresh();
        assert!(transport.access.contains("OAuth"));
        tx.send("denied".into()).unwrap();
        transport.refresh();
        assert!(transport.access.contains("rechazado"));
    }

    #[test]
    fn doctor_records_the_challenge_without_claiming_current_validity() {
        let mut transport = test_transport();
        let (tx, rx) = mpsc::channel();
        transport.events = Some(rx);
        tx.send("subscribed".into()).unwrap();
        transport.refresh();
        assert_eq!(
            transport.subscription,
            "Última suscripción aceptada · challenge confirmado"
        );
    }

    #[cfg(unix)]
    #[test]
    fn check_route_requests_a_fresh_transport_result() {
        use crate::health::{Stage, Status};
        for (mode, failure, result, stage, index) in [
            ("https", "unreachable", "verified", Stage::Route, 2),
            ("secure", "disconnected", "connected", Stage::Tunnel, 1),
        ] {
            let mut transport = test_transport();
            transport.mode = mode;
            transport.receive(failure);
            assert_eq!(transport.health.first_failure(), Some(stage));
            let child = Command::new("bash").args(["-c", r#"read -rt 3 request && echo "$request""#])
                .stdin(Stdio::piped()).stdout(Stdio::piped()).spawn().unwrap();
            transport.process = Some(child);
            assert!(transport.can_check());
            transport.check_route();
            let output = transport.process.take().unwrap().wait_with_output().unwrap();
            let command: Value = serde_json::from_slice(&output.stdout).unwrap();
            assert_eq!(command["action"], "check");
            transport.receive(result);
            assert_eq!(transport.health.stages()[index], (stage, Status::Healthy));
            assert_eq!(transport.health.first_failure(), None);
        }
    }
}

pub const LEVELS: [(&str,&str);5] = [
    ("read-only", "Read-only"), ("supervised", "Supervised"),
    ("auto-accept-edits", "Auto-accept edits"), ("auto", "Auto"), ("full-access", "Full access"),
];

#[test]
fn update_health_probe_keeps_the_saved_route_offline() {
    let profile = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&profile).unwrap();
    let route = r#"{"connection":{"mode":"https","resource":"https://scheduler.example/mcp","port":49211}}"#;
    std::fs::write(profile.join("environment.json"), route).unwrap();
    let offline = Transport::offline(profile.clone(), 0, 0, String::new());
    assert_eq!(offline.mode, "");
    assert_eq!(std::fs::read_to_string(profile.join("environment.json")).unwrap(), route);
    drop(offline);
    std::fs::remove_dir_all(profile).unwrap();
}
