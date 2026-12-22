use crate::{Local, State};
use crate::login;
use rune::{App, AppSpec, QuitReason, QuitResponse, Tx, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

use std::process::ExitCode;

// NSWorkspace accepts an early exit with code zero. Return from main so
// State and the probe drop their children before the supervisor rolls back.
fn startup_exit(verifying: bool, healthy: bool) -> ExitCode {
    if verifying && !healthy { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

#[test]
fn only_unhealthy_verification_fails_startup() {
    assert_eq!(startup_exit(true, false), ExitCode::FAILURE);
    assert_eq!(startup_exit(true, true), ExitCode::SUCCESS);
    assert_eq!(startup_exit(false, false), ExitCode::SUCCESS);
    assert_eq!(startup_exit(false, true), ExitCode::SUCCESS);
}

pub const ID: &str = "com.jerolan.SessionScheduler";

fn launch(app: App<State>, arg: Option<&str>, tray: bool) -> App<State> {
    if tray && arg == Some(login::LOGIN) { app.windowless() } else { app }
}

pub fn run(spec: AppSpec<State>) -> ExitCode {
    #[cfg(any(windows, target_os = "macos"))]
    let verifying = crate::updates::verifying();
    #[cfg(not(any(windows, target_os = "macos")))]
    let verifying = false;
    if !cfg!(any(windows, target_os = "macos")) || rune::is_headless() {
        if !verifying { rune::run(spec); }
        return startup_exit(verifying, false);
    }
    // The menu bar and hidden readiness probe both use NSStatusBar before App::run.
    #[cfg(target_os = "macos")]
     {
        rune::handoff::drain_prev_pid_asn();
        rune_host::platform::macos::set_dock_icon(false);
    };
    let arg = std::env::args_os().nth(1);
    let arg = arg.as_deref().and_then(|a| a.to_str());
    if cfg!(windows) && arg == Some(login::INSTALL) {
        if login::startup_login(arg).is_err() { return ExitCode::FAILURE; }
        return startup_exit(verifying, false);
    }
    #[cfg(any(windows, target_os = "macos"))]
    if arg == Some(crate::updates::PROBE) && !crate::updates::restart_requested() {
        // A restored passive install stays closed, even if its core is broken.
        return startup_exit(verifying, verifying && probe());
    }
    // Claim before State::open starts the core. A forwarded launch did not verify it.
    startup_exit(verifying, run_primary(ID, || run_desktop(spec, arg)))
}

#[cfg(any(windows, target_os = "macos"))]
fn probe() -> bool {
    #[cfg(windows)]
    let start = std::time::Instant::now();
    let Ok(_tray) = Tray::new(TraySpec::new(ID, "Session Scheduler", icon()), |_| {}) else { return false };
    let Ok(mut core) = Local::probe() else { return false };
    if core.list().is_err() || !core.alive() { return false; }
    #[cfg(target_os = "macos")]
    {
        crate::updates::healthy();
        rune::handoff::signal_ready();
        true
    }
    #[cfg(windows)]
    {
        let receipt = rune::handoff::ReadyReceipt::new(std::process::id(), ID,
            start.elapsed().as_millis() as u64, "5366c8c");
        matches!(receipt.write_from_env(), Some(Ok(_)))
    }
}

fn run_primary(id: &str, start: impl FnOnce() -> bool) -> bool {
    rune::single_instance(id) && start()
}

#[cfg(any(windows, target_os = "macos", test))]
fn install_after_exit(remaining: Option<usize>, session_end: bool) -> bool {
    !session_end && remaining == Some(0)
}

fn run_desktop(spec: AppSpec<State>, arg: Option<&str>) -> bool {
    // A visible window or Rune's first frame is enough for the supervisor.
    // Check the real, resumed core before either can signal readiness.
    #[cfg(any(windows, target_os = "macos"))]
    let resumed = if arg == Some(crate::updates::PROBE) {
        let mut state = State::open();
        if crate::updates::verifying()
            && (state.rows.is_err() || !state.server.as_mut().is_some_and(Local::alive)) {
            return false;
        }
        #[cfg(target_os = "macos")]
        crate::updates::healthy();
        Some(state)
    } else { None };
    let app = App::new(spec).on_quit(|state, _| {
        state.server = None; // Local::drop joins both children before the helper starts.
        #[cfg(any(windows, target_os = "macos"))]
        if let Some(tray) = &mut state.tray
            && install_after_exit(tray.remaining, tray.session_end)
            && let Some(updates) = &mut tray.updates {
            updates.install_on_exit(tray.restart);
        } else if state.tray.as_ref().is_some_and(|tray| tray.reopen && !tray.session_end) {
            crate::updates::reopen_current();
        }
    });
    let handle = app.handle();
    let settings_handle = handle.clone();

    let status = "Iniciando";
    let spec = TraySpec::new(ID, "Session Scheduler", icon())
        .tooltip("Session Scheduler")
        .menu(menu(status));
    let tray = Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            let app = handle.clone();
            handle.update(move |state, _| {
                activate(progress(state), || { app.open(); });
            });
        }
        TrayEvent::Menu(id) if id == "open" => handle.open(),
        #[cfg(any(windows, target_os = "macos"))]
        TrayEvent::Menu(id) if id == "restart" => handle.update(|state, tx| {
            if let Some(tray) = &mut state.tray { tray.request_restart(tx); }
        }),
        TrayEvent::Menu(id) if id == "quit" => handle.request_quit(),
        TrayEvent::Menu(id) if id == "force" => handle.quit(),
        _ => {}
    });
    let app = launch(app, arg, tray.is_ok());
    // Accessory apps have no default Quit item. Route Cmd-Q through the same drain.
    let app = if cfg!(target_os = "macos") && tray.is_ok() {
        let quit = app.handle();
        app.accessory().standard_menus().menu_item(
            rune::MenuItem::with_action("Salir", move |_, _| quit.request_quit())
                .key_equivalent("cmd+q".parse().unwrap()),
        )
    } else { app };
    let app = match &tray {
        Ok(_) => app.keep_running()
            .on_reopen(|state, _, _| suppress_reopen(progress(state)))
            .on_quit_request_with_reason(request_quit),
        Err(error) => {
            #[cfg(target_os = "macos")]
            rune_host::platform::macos::set_dock_icon(true);
            eprintln!("Tray unavailable: {error}");
            app
        }
    };
    app.init(move || {
        #[cfg(any(windows, target_os = "macos"))]
        let mut state = resumed.unwrap_or_else(State::open);
        #[cfg(not(any(windows, target_os = "macos")))]
        let mut state = State::open();
        state.login = Some(login::LoginSetting::new(settings_handle));
        state.tray = tray.ok().map(|tray| Indicator { tray, status, drain: None, remaining: None,
            #[cfg(any(windows, target_os = "macos"))]
            session_end: false,
            #[cfg(any(windows, target_os = "macos"))]
            restart: false,
            #[cfg(any(windows, target_os = "macos"))]
            reopen: false,
            #[cfg(any(windows, target_os = "macos"))]
            offered: false,
            #[cfg(any(windows, target_os = "macos"))]
            updates: crate::updates::DesktopUpdates::start(),
        });
        state
    }).run();
    true
}

pub struct Indicator {
    tray: Tray,
    status: &'static str,
    drain: Option<Progress>,
    remaining: Option<usize>,
    #[cfg(any(windows, target_os = "macos"))]
    session_end: bool,
    #[cfg(any(windows, target_os = "macos"))]
    restart: bool,
    #[cfg(any(windows, target_os = "macos"))]
    reopen: bool,
    #[cfg(any(windows, target_os = "macos"))]
    offered: bool,
    #[cfg(any(windows, target_os = "macos"))]
    pub updates: Option<crate::updates::DesktopUpdates>,
}

impl Indicator {
    #[cfg(any(windows, target_os = "macos"))]
    fn request_restart(&mut self, tx: &mut Tx) {
        if self.offered && self.drain.is_none() {
            if let Some(updates) = &mut self.updates { updates.stop_checks(); }
            self.restart = true;
            tx.request_quit();
        }
    }

    pub fn sync(&mut self, server: Option<&mut Local>, _update: &mut crate::connections::UpdateStatus, tx: &mut Tx) -> bool {
        #[cfg(not(any(windows, target_os = "macos")))]
        let changed = false;
        #[cfg(any(windows, target_os = "macos"))]
        let changed = if let Some(updates) = &mut self.updates {
            updates.poll();
            let status = updates.status();
            let offered = updates.installable_version().is_some();
            let changed = *_update != status || self.offered != offered;
            *_update = status;
            self.offered = offered;
            #[cfg(all(debug_assertions, feature="update-fixture"))]
            {
                let (restart, quit) = crate::updates::fixture::poll(changed, _update, self.drain.is_none());
                if restart { self.request_restart(tx); }
                if quit { tx.request_quit(); }
            }
            changed
        } else { false };
        if let Some(progress) = &self.drain {
            if server.is_none_or(Local::exited) {
                // Lost the drain receipt. Leave installation for a later clean exit.
                #[cfg(any(windows, target_os = "macos"))]
                if self.restart { self.reopen = true; }
                tx.quit();
                return changed;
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
            return changed;
        }
        let status = match server {
            Some(local) => local.transport.health.tray_status(crate::connections::published(&local.transport)),
            None => "Servicio local no disponible",
        };
        if self.status != status || changed {
            #[cfg(not(any(windows, target_os = "macos")))]
            let items = menu(status);
            #[cfg(any(windows, target_os = "macos"))]
            let items = if self.offered || _update.view == rune_update::machine::View::Disabled {
                update_menu(status, &_update.view)
            } else { menu(status) };
            #[cfg(all(any(windows, target_os = "macos"), debug_assertions, feature="update-fixture"))]
            crate::updates::fixture::menu(&items);
            self.tray.set_menu(items);
            self.status = status;
        }
        changed
    }
}

type Progress = std::sync::mpsc::Receiver<Option<usize>>;

fn progress(state: &State) -> Option<&Progress> {
    state.tray.as_ref()?.drain.as_ref()
}

fn suppress_reopen(drain: Option<&Progress>) -> bool {
    drain.is_some()
}

fn activate(drain: Option<&Progress>, open: impl FnOnce()) {
    if !suppress_reopen(drain) { open(); }
}

#[test]
fn draining_suppresses_relaunch_and_tray_activation() {
    let (_sender, drain) = std::sync::mpsc::channel();
    assert!(suppress_reopen(Some(&drain)));
    activate(Some(&drain), || panic!("opened while draining"));
    assert!(!suppress_reopen(None));
    let mut opened = false;
    activate(None, || opened = true);
    assert!(opened);
}

fn quit_response(reason: QuitReason, remaining: Option<usize>) -> QuitResponse {
    if reason == QuitReason::SessionEnd || remaining == Some(0) {
        QuitResponse::Quit
    } else {
        QuitResponse::Defer
    }
}

fn request_quit(state: &mut State, reason: QuitReason, tx: &mut Tx) -> QuitResponse {
    let Some(tray) = &mut state.tray else {
        return QuitResponse::Quit;
    };
    if reason == QuitReason::SessionEnd {
        #[cfg(any(windows, target_os = "macos"))]
        { tray.session_end = true; }
        return QuitResponse::Quit;
    }
    let Some(server) = state.server.as_mut() else {
        if tray.drain.is_none() { tray.remaining = Some(0); }
        return QuitResponse::Quit;
    };
    if tray.drain.is_none() {
        tray.remaining = if server.exited() { Some(0) } else { server.pause_for_exit() };
    }
    let response = quit_response(reason, tray.remaining);
    if response == QuitResponse::Defer && tray.drain.is_none() {
        tray.drain = Some(server.drain());
        #[cfg(all(any(windows, target_os = "macos"), debug_assertions, feature="update-fixture"))]
        crate::updates::fixture::draining();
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

// Clock face at the Windows notification area's native size; Rune scales it on macOS.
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

#[cfg(unix)]
#[test]
fn second_launch_hands_off_before_starting_a_core() {
    const CHILD: &str = "SCHEDULER_TEST_INSTANCE";
    if let Ok(id) = std::env::var(CHILD) {
        assert!(!run_primary(&id, || panic!("second launch started another core")));
        return;
    }
    let id = format!("scheduler.{}", std::process::id());
    let mut started = false;
    assert!(run_primary(&id, || { started = true; true }));
    assert!(started);
    let status = std::process::Command::new(std::env::current_exe().unwrap())
        .env(CHILD, id)
        .args(["--exact", "tray::second_launch_hands_off_before_starting_a_core"])
        .status().unwrap();
    rune::release_instance();
    assert!(status.success());
}

#[test]
fn only_a_drained_normal_quit_can_install() {
    assert!(!install_after_exit(None, false));
    assert!(!install_after_exit(Some(1), false));
    assert!(!install_after_exit(Some(0), true));
    assert!(install_after_exit(Some(0), false));
}

#[test]
fn restart_offer_tracks_verified_version() {
    use rune_update::machine::View;
    assert_eq!(update_menu("En línea", &View::Ready("1.2.3".into()))[2],
        TrayItem::action("restart", "Reiniciar para actualizar a v1.2.3"));
    for view in [View::Downloading("1.2.3".into()), View::Error("checksum mismatch".into()), View::UpToDate] {
        assert_eq!(update_menu("En línea", &view), menu("En línea"));
    }
}

#[cfg(any(windows, target_os = "macos", test))]
fn update_menu(status: &str, view: &rune_update::machine::View) -> Vec<TrayItem> {
    use rune_update::machine::View;
    let mut items = menu(status);
    match view {
        View::Ready(version) => items.insert(2, TrayItem::action("restart",
            format!("Reiniciar para actualizar a v{version}"))),
        View::Disabled => items.insert(1, TrayItem::action("updates-off",
            "Actualizaciones desactivadas").enabled(false)),
        _ => {}
    }
    items
}
