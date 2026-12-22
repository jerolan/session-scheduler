use crate::State;
use rune::login_item::{self, LoginItemError, LoginItemOptions, LoginItemStatus};

pub const INSTALL: &str = "--install-login";
pub const LOGIN: &str = "--login";

pub type LoginResult = Result<LoginItemStatus, LoginItemError>;

fn login_options() -> LoginItemOptions {
    let options = LoginItemOptions::new().app_id(crate::tray::ID).arg(LOGIN);
    if cfg!(target_os = "macos") {
        options.macos_agent_plist("com.jerolan.session-scheduler.login.plist")
    } else {
        options
    }
}

fn set_login(enabled: bool) -> LoginResult {
    login_item::set_enabled_with(enabled, &login_options())
}

// macOS has no per-user setup step. Record the first bundled launch even
// when approval is pending, so later launches never override an opt-out.
#[cfg(any(test, target_os = "macos"))]
fn seed_login(root: &std::path::Path, status: LoginItemStatus, enable: impl FnOnce() -> LoginResult) -> LoginResult {
    use LoginItemStatus::*;
    if matches!(status, NotFound | Unsupported) { return Ok(status); }
    let marker = root.join("login-initialized");
    match std::fs::create_dir_all(root).and_then(|_| std::fs::File::create_new(&marker)) {
        Ok(_) if status == Disabled => enable().inspect_err(|_| {
            let _ = std::fs::remove_file(&marker);
        }),
        Ok(_) => Ok(status),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(status),
        Err(e) => Err(LoginItemError::Failed(e.to_string())),
    }
}

pub fn startup_login(arg: Option<&str>) -> LoginResult {
    if arg == Some(INSTALL) {
        set_login(true)
    } else {
        Ok(login_item::status_with(&login_options()))
    }
}

#[cfg(target_os = "macos")]
fn first_launch() -> LoginResult {
    let root = crate::local::profile().map_err(|e| LoginItemError::Failed(e.into()))?;
    seed_login(&root, startup_login(None)?, || set_login(true))
}

pub struct LoginSetting {
    handle: rune::AppHandle<State>,
    result: Option<LoginResult>,
}

impl LoginSetting {
    pub fn new(handle: rune::AppHandle<State>) -> Self {
        let setting = Self { handle, result: None };
        #[cfg(target_os = "macos")]
        setting.query(first_launch);
        #[cfg(not(target_os = "macos"))]
        setting.query(|| startup_login(None));
        setting
    }

    pub fn view(&self) -> rune::El {
        use LoginItemStatus::*;
        let mut body = rune::col().gap(10.0).child(crate::label("Abrir al iniciar sesión"));
        let (message, action, enabled) = match &self.result {
            Some(Ok(Enabled)) => ("Se iniciará en segundo plano, sin abrir la ventana.", "Desactivar", Some(false)),
            Some(Ok(Disabled)) => ("No se iniciará automáticamente.", "Activar", Some(true)),
            Some(Ok(RequiresApproval)) if cfg!(target_os = "macos") => ("Permite el inicio en Ajustes del Sistema → General → Ítems de inicio.", "Desactivar", Some(false)),
            Some(Ok(RequiresApproval)) => ("Windows bloqueó el inicio. Revisa Configuración → Aplicaciones → Inicio.", "Desactivar", Some(false)),
            Some(_) => ("No se pudo comprobar o cambiar el inicio automático.", "Volver a consultar", None),
            None => return body.child(crate::muted("Consultando el sistema…")),
        };
        body = body.child(crate::muted(message).wrap());
        body.child(crate::button_face("login-item", action, false).on_press(move |state: &mut State| {
            if let Some(login) = &mut state.login { login.request(enabled); }
        }))
    }

    pub fn request(&mut self, enabled: Option<bool>) {
        if self.result.take().is_none() { return; }
        self.query(move || enabled.map_or_else(|| startup_login(None), set_login));
    }

    fn query(&self, operation: impl FnOnce() -> LoginResult + Send + 'static) {
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let result = operation();
            handle.update(move |state, _| {
                if let Some(login) = &mut state.login { login.result = Some(result); }
            });
        });
    }
}

#[test]
fn install_enables_login_and_manual_launch_preserves_opt_out() {
    // Run Rune's process-wide memory backend without changing the parent test environment.
    if std::env::var("RUNE_LOGIN_ITEM").as_deref() != Ok("memory") {
        assert!(std::process::Command::new(std::env::current_exe().unwrap())
            .env("RUNE_LOGIN_ITEM", "memory")
            .args(["--exact", "login::install_enables_login_and_manual_launch_preserves_opt_out"])
            .status().unwrap().success());
        return;
    }
    use rune::login_item::LoginItemStatus::*;
    #[cfg(target_os = "macos")]
    assert_eq!(login_options().macos_agent_plist_name(), Some("com.jerolan.session-scheduler.login.plist"));
    assert_eq!(login_options().args, ["--login"]);
    assert_eq!(login_options().app_id.as_deref(), Some("com.jerolan.SessionScheduler"));
    assert_eq!(startup_login(Some("--install-login")), Ok(Enabled));
    assert_eq!(set_login(false), Ok(Disabled));
    assert_eq!(startup_login(None), Ok(Disabled));
    assert_eq!(set_login(true), Ok(Enabled));
    assert_eq!(startup_login(Some("--login")), Ok(Enabled));
}

#[test]
fn mac_first_launch_enables_once_and_respects_opt_out() {
    use LoginItemStatus::*;
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    assert_eq!(seed_login(&dir, Disabled, || Ok(Enabled)), Ok(Enabled));
    assert_eq!(seed_login(&dir, Disabled, || panic!("re-enabled after opt-out")), Ok(Disabled));
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn failed_first_registration_can_retry_next_launch() {
    use LoginItemStatus::*;
    let dir = std::env::temp_dir().join(uuid::Uuid::new_v4().to_string());
    let error = LoginItemError::Failed("unavailable".into());
    assert_eq!(seed_login(&dir, Disabled, || Err(error.clone())), Err(error));
    assert_eq!(seed_login(&dir, Disabled, || Ok(Enabled)), Ok(Enabled));
    std::fs::remove_dir_all(dir).unwrap();
}
