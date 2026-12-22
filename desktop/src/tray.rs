use crate::{Local, State};
use rune::{App, AppSpec, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec};

const ID: &str = "com.jerolan.SessionScheduler";

pub fn run(spec: AppSpec<State>) {
    if !cfg!(windows) || rune::is_headless() {
        return rune::run(spec);
    }
    // Claim before State::open starts the core. Rune restores the primary window on relaunch.
    if !rune::single_instance(ID) {
        return;
    }
    let app = App::new(spec).on_quit(|state, _| state.server = None);
    let handle = app.handle();
    let status = "Iniciando";
    let spec = TraySpec::new(ID, "Session Scheduler", icon())
        .tooltip("Session Scheduler")
        .menu(menu(status));
    match Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => handle.open(),
        TrayEvent::Menu(id) if id == "open" => handle.open(),
        TrayEvent::Menu(id) if id == "quit" => handle.quit(),
        _ => {}
    }) {
        Ok(tray) => app.keep_running().init(move || {
            let mut state = State::open();
            state.tray = Some(Indicator { tray, status });
            state
        }).run(),
        Err(error) => {
            eprintln!("Tray unavailable: {error}");
            app.run();
        }
    }
}

pub struct Indicator {
    tray: Tray,
    status: &'static str,
}

impl Indicator {
    pub fn sync(&mut self, server: Option<&Local>) {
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
