use crate::{Local, State};
use crate::login;
use rune::{App, AppSpec, QuitReason, QuitResponse, Tx, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

pub const ID: &str = "com.jerolan.SessionScheduler";

fn launch(app: App<State>, arg: Option<&str>, tray: bool) -> App<State> {
    if tray && arg == Some(login::LOGIN) { app.windowless() } else { app }
}

pub fn run(spec: AppSpec<State>) {
    if !cfg!(windows) || rune::is_headless() {
        return rune::run(spec);
    }
    let arg = std::env::args_os().nth(1);
    let arg = arg.as_deref().and_then(|a| a.to_str());
    let login = login::startup_login(arg);
    if arg == Some(login::INSTALL) {
        if login.is_err() { std::process::exit(1); }
        return;
    }
    // Claim before State::open starts the core. Rune restores the primary window on relaunch.
    if !rune::single_instance(ID) {
        return;
    }
    let app = App::new(spec).on_quit(|state, _| state.server = None);
    let handle = app.handle();
    let settings = login::LoginSetting::new(handle.clone(), login);

    let status = "Iniciando";
    let spec = TraySpec::new(ID, "Session Scheduler", icon())
        .tooltip("Session Scheduler")
        .menu(menu(status));
    let tray = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            let app = handle.clone();
            handle.update(move |state, _| {
                if !draining(state) { app.open(); }
            });
        }
        TrayEvent::Menu(id) if id == "open" => handle.open(),
        TrayEvent::Menu(id) if id == "quit" => handle.request_quit(),
        TrayEvent::Menu(id) if id == "force" => handle.quit(),
        _ => {}
    });
    let app = launch(app, arg, tray.is_ok());
    let app = match &tray {
        Ok(_) => app.keep_running()
            .on_reopen(|state, _, _| draining(state))
            .on_quit_request_with_reason(request_quit),
        Err(error) => {
            eprintln!("Tray unavailable: {error}");
            app
        }
    };
    app.init(move || {
        let mut state = State::open();
        state.login = Some(settings);
        state.tray = tray.ok().map(|tray| Indicator { tray, status, drain: None, remaining: None });
        state
    }).run();
}

pub struct Indicator {
    tray: Tray,
    status: &'static str,
    drain: Option<std::sync::mpsc::Receiver<Option<usize>>>,
    remaining: Option<usize>,
}

impl Indicator {
    pub fn sync(&mut self, server: Option<&mut Local>, tx: &mut Tx) {
        if let Some(progress) = &self.drain {
            if !server.is_some_and(Local::alive) {
                tx.quit();
                return;
            }
            if let Some(count) = progress.try_iter().last() {
                if count == Some(0) {
                    self.remaining = count;
                    tx.quit();
                } else if count != self.remaining {
                    self.remaining = count;
                    self.tray.set_menu(exit_menu(count));
                }
            }
            return;
        }
        let status = match server {
            Some(local) => local.transport.health.tray_status(crate::connections::published(&local.transport)),
            None => "Servicio local no disponible",
        };
        if self.status != status {
            self.tray.set_menu(menu(status));
            self.status = status;
        }
    }
}

fn draining(state: &State) -> bool {
    state.tray.as_ref().is_some_and(|tray| tray.drain.is_some())
}

fn quit_response(reason: QuitReason, remaining: Option<usize>) -> QuitResponse {
    if reason == QuitReason::SessionEnd || remaining == Some(0) {
        QuitResponse::Quit
    } else {
        QuitResponse::Defer
    }
}

fn request_quit(state: &mut State, reason: QuitReason, tx: &mut Tx) -> QuitResponse {
    let (Some(tray), Some(server)) = (&mut state.tray, &mut state.server) else {
        return QuitResponse::Quit;
    };
    if reason != QuitReason::SessionEnd && tray.drain.is_none() {
        tray.remaining = server.pause_for_exit();
    }
    let response = quit_response(reason, tray.remaining);
    if response == QuitResponse::Defer && tray.drain.is_none() {
        tray.drain = Some(server.drain());
        tray.tray.set_menu(exit_menu(tray.remaining));
        tx.close_window();
    }
    response
}

fn exit_menu(remaining: Option<usize>) -> Vec<TrayItem> {
    let status = match remaining {
        None => "Consultando turnos…".to_owned(),
        Some(1) => "Saliendo cuando termine 1 turno".to_owned(),
        Some(n) => format!("Saliendo cuando terminen {n} turnos"),
    };
    vec![
        TrayItem::action("status", status).enabled(false),
        TrayItem::action("force", "Salir ya"),
    ]
}

// Clock face at the Windows notification area's native 16px size.
fn icon() -> TrayIcon {
    let mut pixels = Vec::with_capacity(16 * 16 * 4);
    for y in 0..16 {
        for x in 0..16 {
            let dx = 2 * x - 15;
            let dy = 2 * y - 15;
            let pixel = if dx * dx + dy * dy > 225 {
                [0; 4]
            } else if ((7..=8).contains(&x) && (3..=8).contains(&y))
                || ((7..=11).contains(&x) && (7..=8).contains(&y)) {
                [255; 4]
            } else {
                [28, 103, 190, 255]
            };
            pixels.extend(pixel);
        }
    }
    TrayIcon::rgba(16, 16, pixels)
}

fn menu(status: &str) -> Vec<TrayItem> {
    vec![
        TrayItem::action("status", status).enabled(false),
        TrayItem::action("open", "Abrir"),
        TrayItem::action("quit", "Salir"),
    ]
}

#[test]
fn only_open_and_quit_are_actionable() {
    assert_eq!(menu("Ruta caída"), [
        TrayItem::Action { id: "status".into(), label: "Ruta caída".into(), enabled: false },
        TrayItem::action("open", "Abrir"),
        TrayItem::action("quit", "Salir"),
    ]);
}

#[test]
fn quit_waits_for_the_last_turn_unless_forced() {
    assert_eq!(quit_response(QuitReason::User, Some(2)), QuitResponse::Defer);
    assert_eq!(quit_response(QuitReason::Update, Some(1)), QuitResponse::Defer);
    assert_eq!(quit_response(QuitReason::User, None), QuitResponse::Defer);
    assert_eq!(quit_response(QuitReason::User, Some(0)), QuitResponse::Quit);
    assert_eq!(quit_response(QuitReason::SessionEnd, Some(2)), QuitResponse::Quit);
    assert_eq!(exit_menu(Some(2)), [
        TrayItem::action("status", "Saliendo cuando terminen 2 turnos").enabled(false),
        TrayItem::action("force", "Salir ya"),
    ]);
    assert_eq!(exit_menu(Some(1))[0], TrayItem::action("status", "Saliendo cuando termine 1 turno").enabled(false));
}

#[test]
fn login_starts_windowless_only_with_a_tray() {
    let app = || App::new(AppSpec::new("Test", (500., 400.), State::open, crate::view));
    assert!(!launch(app(), Some("--login"), true).opens_at_launch());
    assert!(launch(app(), None, true).opens_at_launch());
    assert!(launch(app(), Some("--login"), false).opens_at_launch());
}
