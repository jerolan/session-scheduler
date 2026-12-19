use std::{
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::mpsc::{self, Receiver},
};

pub struct Transport {
    pub mode: &'static str,
    pub notice: Option<&'static str>,
    pub tunnel: &'static str,
    pub access: &'static str,
    pub subscription: &'static str,
    pub registration: &'static str,
    pub resource: Option<String>,
    directory: PathBuf,
    port: u16,
    guard: u16,
    key: String,
    process: Option<Child>,
    events: Option<Receiver<String>>,
}

impl Transport {
    pub fn new(directory: PathBuf, port: u16, guard: u16, key: String) -> Self {
        let mut transport = Self {
            directory,
            port,
            guard,
            key,
            mode: "",
            notice: None,
            tunnel: "Pendiente de configuración",
            access: "Pendiente",
            subscription: "Pendiente",
            registration: "",
            resource: None,
            process: None,
            events: None,
        };
        if let Ok(mode) = fs::read_to_string(transport.directory.join("route")) {
            match mode.as_str() {
                "open" => transport.connect("open"),
                "secure" => transport.connect("secure"),
                _ => {}
            }
        }
        transport
    }

    pub fn stop(&mut self) {
        if let Some(mut child) = self.process.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        self.events = None;
    }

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
        self.registration = "";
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
        let init = serde_json::json!({"directory":self.directory,"mode":self.mode,"port":self.port,"guardPort":self.guard,"key":self.key});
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
        self.tunnel = "Conectando · actualiza para comprobar el estado";
        Ok(())
    }

    pub fn refresh(&mut self) {
        if let Some(events) = &self.events {
            for event in events.try_iter() {
                match event.as_str() {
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
                    "callback_specific" => {
                        self.registration =
                            "OAuth · Registra en el emisor la URI de retorno específica de ChatGPT."
                    }
                    "callback_stable" => {
                        self.registration = "OAuth · Registra la URI estable de ChatGPT y comprueba que el emisor devuelve iss."
                    }
                    "oauth_challenge" => {
                        self.access = "OAuth solicitado · pendiente de autorización"
                    }
                    "connected" => self.tunnel = "Enlazado",
                    "unsubscribed" => self.subscription = "Suscripción retirada",
                    "disconnected" | "reconnecting" => self.tunnel = "Revisa la conexión del túnel",
                    "denied" if self.mode == "secure" => {
                        self.access = "Acceso rechazado · revisa el bearer de Secure MCP Tunnel"
                    }
                    "denied" => self.access = "Acceso rechazado · vuelve a enlazar la app",
                    "accepted" => self.access = "Solicitud MCP autorizada",
                    "core_rejected" => self.access = "Solicitud rechazada por el Scheduler",
                    "unavailable" => self.access = "Revisa el proveedor de autorización",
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
            self.tunnel = match self.mode {
                "secure" => {
                    "Revisa los puertos y el cliente externo. Vuelve a pulsar Usar Secure MCP Tunnel."
                }
                _ => "Revisa el emisor OAuth y la red. Vuelve a pulsar Conectar OpenTunnel.",
            };
            self.access = "Sin conexión";
            self.resource = None;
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
    fn doctor_distinguishes_oauth_discovery_from_a_rejected_grant() {
        let mut transport = test_transport();
        transport.mode = "open";
        let (tx, rx) = mpsc::channel();
        transport.events = Some(rx);
        for (event, expected) in [
            ("callback_specific", "específica"),
            ("callback_stable", "iss"),
        ] {
            tx.send(event.into()).unwrap();
            tx.send("oauth_challenge".into()).unwrap();
            transport.refresh();
            assert!(transport.registration.contains(expected));
            assert!(transport.access.contains("OAuth"));
        }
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
