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
                "secure" => "Configura Secure MCP Tunnel en connection.json (port y readyPort).",
                _ => "Configura OpenTunnel en connection.json (emisor HTTPS y clientes OAuth).",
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
                    "subscribed" => self.subscription = "Suscripción aceptada · challenge vigente",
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
            self.tunnel = "Revisa la configuración, las credenciales y el cliente del túnel.";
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
