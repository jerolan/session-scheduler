use serde_json::{Value,json};
use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver, TryRecvError},
    time::{Duration, Instant},
};

pub struct Transport {
    pub mode: &'static str,
    pub notice: Option<&'static str>,
    pub tunnel: &'static str,
    pub access: &'static str,
    pub subscription: &'static str,
    pub resource: Option<String>,
    pub workspace:String,
    pub scope:String,
    pub phase:String,
    pub route_failed: bool,
    pub consent:Option<String>,
    pub verified:bool,
    pub receipt_changed:bool,
    pub authorized:bool,
    pub destination:Option<String>,
    managed:bool,
    directory: PathBuf,
    port: u16,
    guard: u16,
    key: String,
    process: Option<Child>,
    events: Option<Receiver<String>>,
    connection: Option<Value>,
    cleanup_retry: Instant,
    cleanup_deadline: Instant,
}

impl Transport {
    pub fn new(directory: PathBuf, port: u16, guard: u16, key: String) -> Self {
        let mut transport = Self {
            workspace:String::new(),scope:String::new(),phase:"local".into(),
            route_failed: false,
            consent:None,verified:false,receipt_changed:false,authorized:false,destination:None,managed:false,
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
            cleanup_retry: Instant::now(),
            cleanup_deadline: Instant::now(),
        };
        if let Some(policy)=fs::read(transport.directory.join("access.json")).ok()
            .and_then(|b|serde_json::from_slice::<Value>(&b).ok()) {
            transport.restore(&policy);
        }
        transport
    }

    fn save_policy(&self, policy: &Value) -> std::io::Result<()> {
        let file = self.directory.join("access.json");
        let tmp = self.directory.join("access.json.new");
        fs::write(&tmp, serde_json::to_vec(policy)?)?;
        fs::rename(tmp, file)
    }

    pub fn publish(&mut self, input: Value) {
        if !self.mode.is_empty() { return; }
        let workspace = PathBuf::from(input["workspace"].as_str().unwrap_or_default());
        if !workspace.is_absolute() || !workspace.is_dir() {
            self.notice = Some("Selecciona una carpeta local existente con ruta absoluta.");
            return;
        }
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
        let policy = json!({"workspaces":[workspace],"connection":config,
            "start":input["start"]==true,"continue":input["continue"]==true,"answer":input["answer"]==true});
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
        self.workspace=policy["workspaces"][0].as_str().unwrap_or_default().into();
        let mut rights=vec!["leer"];
        for (key,name) in [("start","iniciar"),("continue","continuar"),("answer","responder")] {
            if policy[key]==true {rights.push(name)}
        }
        self.scope=rights.join(", ");
        if let Some(name)=config["platformWorkspace"].as_str() { self.scope.push_str(&format!(" · Platform: {name}")); }
        self.destination=config["port"].as_u64().map(|p|format!("http://127.0.0.1:{p}/mcp"));
        self.resource=config["resource"].as_str().map(String::from);
        self.subscription="Sin comprobar en esta apertura";
        self.managed=true;
        self.connection=Some(config.clone());
        self.retry();
    }

    pub fn retry(&mut self) {
        if self.phase == "cleanup_pending" {
            if self.process.is_none() { self.start_cleanup(); }
            return;
        }
        if self.mode.is_empty() {return;}
        self.notice=None;
        if self.process.is_some() {
            self.control("check", ""); return;
        }
        self.phase="publishing".into();
        self.tunnel="Comprobando conexión";
        if self.launch().is_err() {
            self.stop(); self.route_failed=true; self.phase="failed".into();
            self.notice=Some("No arrancó el transporte. Revisa la instalación.");
        }
    }

    pub fn revoke(&mut self) {
        if self.phase == "cleanup_pending" {
            self.retry();
            return;
        }
        let Some(config) = &self.connection else { return; };
        let pending = json!({"revoked":true,"cleanup":config});
        if self.save_policy(&pending).is_err() {
            self.stop();
            self.route_failed=true; self.phase="failed".into();
            self.notice=Some("Transporte detenido. No se guardó la revocación. Reintenta antes de cerrar.");
            return;
        }
        self.stop();
        self.managed=false;
        self.workspace.clear(); self.scope.clear();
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
        if self.phase == "cleanup_pending" { return; }
        let msg=json!({"action":action,"handle":handle});
        if !self.process.as_mut().and_then(|p|p.stdin.as_mut()).is_some_and(|pipe|writeln!(pipe,"{msg}").is_ok()) {
            self.notice=Some("No hay conexión con el transporte. Actualiza y reintenta.");
        }
    }
    pub fn approve(&mut self, handle:&str) { self.control("approve",handle); }
    pub fn deny(&mut self, handle:&str) { self.control("deny",handle); }
    pub fn copy_bearer(&mut self) { if self.mode=="secure" { self.control("copy",""); } }

    pub fn stop(&mut self) {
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
        let binary = std::env::current_exe()?;
        let root = binary.parent().unwrap();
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
        if self.phase == "cleanup_pending" { self.refresh_cleanup(); return; }
        if let Some(events) = &self.events {
            for event in events.try_iter() {
                match event.as_str() {
                    "authorized" => {self.authorized=true; self.phase="verify".into(); self.consent=None; self.access="Autorizado · falta comprobar lectura";}
                    "read_verified" => {self.authorized=true;self.verified=true;self.phase="manage".into();self.access="Lectura MCP comprobada";}
                    "verified" => {self.route_failed=false;self.tunnel="HTTPS verificado";self.notice=None;self.phase = self.ready_phase();}
                    "tls_failed"|"auth_failed"|"wrong_ingress"|"unreachable"|"identity_missing" => {
                        self.route_failed=true; self.phase="failed".into();
                        self.notice=Some(match event.as_str(){
                            "tls_failed"=>"Revisa el certificado TLS del proxy.",
                            "auth_failed"=>"El proxy no devuelve el desafío OAuth de Session Scheduler.",
                            "wrong_ingress"=>"El proxy no apunta al ingreso de esta aplicación.",
                            "identity_missing"=>"Falta la identidad de OpenTunnel. No se registró otro hostname.",
                            _=>"Dot necesita una URL HTTPS pública y alcanzable.",
                        });
                    }
                    "revoked" => {self.authorized=false;self.verified=false;self.phase="authorize".into(); self.access="Autorización revocada"; self.consent=None;}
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
                    "connected" => {self.route_failed=false;self.tunnel = "Enlazado";self.phase = self.ready_phase();},
                    "unsubscribed" => self.subscription = "Suscripción retirada",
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
                        self.receipt_changed = true;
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
        if self
            .process
            .as_mut()
            .is_some_and(|p| !matches!(p.try_wait(), Ok(None)))
        {
            self.stop();
            self.route_failed=true; self.phase="failed".into(); self.consent=None; self.verified=false; self.authorized=false;
            self.tunnel = match self.mode {
                "secure" => {
                    "Revisa los puertos y el cliente externo. Vuelve a pulsar Usar Secure MCP Tunnel."
                }
                "https" => "Revisa la URL y el puerto local. Reintenta la conexión.",
                _ => "Revisa el almacén de credenciales y la red. Reintenta OpenTunnel.",
            };
            self.access = "Sin conexión";
            self.subscription = "Sin comprobar";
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

    fn test_transport() -> Transport {
        let root = std::env::temp_dir().join(format!("scheduler-{}", getrandom::u64().unwrap()));
        Transport::new(root, 0, 0, String::new())
    }

    #[test]
    fn local_by_default_and_revocation_survives_restart() {
        let mut app = test_transport();
        let root = app.directory.clone();
        fs::create_dir(&root).unwrap();
        assert_eq!(app.mode, "");
        assert!(!root.join("access.json").exists());
        app.publish(serde_json::json!({"mode":"https","resource":"https://secret@host.example/mcp","workspace":root}));
        assert!(!root.join("access.json").exists());
        app.publish(serde_json::json!({"mode":"https","resource":"https://host.example/mcp","workspace":root,"start":true}));
        let policy = || serde_json::from_slice::<serde_json::Value>(&fs::read(root.join("access.json")).unwrap()).unwrap();
        assert_eq!(policy()["start"], true);
        assert_eq!(policy()["answer"], false);
        assert_eq!(app.destination.as_deref(),Some("http://127.0.0.1:49211/mcp"));
        let generation=policy()["connection"]["generation"].clone();
        app.revoke();
        assert_eq!(policy()["revoked"], true);
        assert_eq!(policy()["cleanup"]["mode"], "https");
        assert_eq!(policy()["cleanup"]["generation"], generation);
        assert_eq!(app.phase, "cleanup_pending");
        drop(app);
        let mut next = Transport::new(root.clone(),0,0,String::new());
        assert!(next.resource.is_none());
        assert!(!next.authorized);
        assert_eq!(next.phase, "cleanup_pending");
        next.publish(json!({"mode":"open","workspace":root}));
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
        assert_eq!(transport.resource.as_deref(), Some("https://first.example/mcp"));
        transport.receive("url https://next.example/mcp");
        assert_eq!(transport.resource.as_deref(), Some("https://next.example/mcp"));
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
}
