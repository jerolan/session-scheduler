use crate::State;
use rune::login_item::{self, LoginItemError, LoginItemOptions, LoginItemStatus};

pub const INSTALL: &str = "--install-login";
pub const LOGIN: &str = "--login";

pub type LoginResult = Result<LoginItemStatus, LoginItemError>;

fn login_options() -> LoginItemOptions {
    LoginItemOptions::new().app_id(crate::tray::ID).arg(LOGIN)
}

fn set_login(enabled: bool) -> LoginResult {
    login_item::set_enabled_with(enabled, &login_options())
}

// The per-user registration itself stores the preference. Only setup seeds it.
pub fn startup_login(arg: Option<&str>) -> LoginResult {
    if arg == Some(INSTALL) {
        set_login(true)
    } else {
        Ok(login_item::status_with(&login_options()))
    }
}

pub struct LoginSetting {
    handle: rune::AppHandle<State>,
    result: Option<LoginResult>,
}

impl LoginSetting {
    pub fn new(handle: rune::AppHandle<State>, result: LoginResult) -> Self {
        Self { handle, result: Some(result) }
    }

    pub fn view(&self) -> rune::El {
        use LoginItemStatus::*;
        let mut body = rune::col().gap(10.0).child(crate::label("Abrir al iniciar sesión"));
        let (message, action, enabled) = match &self.result {
            Some(Ok(Enabled)) => ("Se iniciará en la bandeja, sin abrir la ventana.", "Desactivar", Some(false)),
            Some(Ok(Disabled)) => ("No se iniciará automáticamente.", "Activar", Some(true)),
            Some(Ok(RequiresApproval)) => ("Windows bloqueó el inicio. Revisa Configuración → Aplicaciones → Inicio.", "Desactivar", Some(false)),
            Some(_) => ("No se pudo comprobar o cambiar el inicio automático.", "Volver a consultar", None),
            None => return body.child(crate::muted("Consultando Windows…")),
        };
        body = body.child(crate::muted(message).wrap());
        body.child(crate::button_face("login-item", action, false).on_press(move |state: &mut State| {
            if let Some(login) = &mut state.login { login.request(enabled); }
        }))
    }

    pub fn request(&mut self, enabled: Option<bool>) {
        if self.result.take().is_none() { return; }
        let handle = self.handle.clone();
        std::thread::spawn(move || {
            let result = enabled.map_or_else(|| startup_login(None), set_login);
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
    assert_eq!(login_options().args, ["--login"]);
    assert_eq!(login_options().app_id.as_deref(), Some("com.jerolan.SessionScheduler"));
    assert_eq!(startup_login(Some("--install-login")), Ok(Enabled));
    assert_eq!(set_login(false), Ok(Disabled));
    assert_eq!(startup_login(None), Ok(Disabled));
    assert_eq!(set_login(true), Ok(Enabled));
    assert_eq!(startup_login(Some("--login")), Ok(Enabled));
}
