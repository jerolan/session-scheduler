#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]
mod connections;
mod local;
mod login;
mod snapshot;
mod health;
mod transport;
mod tray;
#[cfg(any(windows, target_os = "macos", test))]
mod updates;

use local::Local;
use rune::{AppSpec, Cx, El, ScrollSpec, Tx, WakeKey, col, row, text};
use snapshot::{Session, Snapshot};
use transport::Transport;

/// Sessions shown at once, newest first.
const RECENT: usize = 20;

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Sessions,
    Connection,
    Diagnostics,
    Settings,
}

struct State {
    pane: Pane,
    server: Option<Local>,
    rows: Result<Snapshot, &'static str>,
    show_archived: bool,
    connections: connections::Setup,
    transport_wake: f64,
    login: Option<login::LoginSetting>,
    tray: Option<tray::Indicator>,
    update: connections::UpdateStatus,
}

impl State {
    fn open() -> Self {
        let mut state = Self {
            pane: Pane::Sessions,
            server: None,
            rows: Err("Iniciando el servicio local"),
            show_archived: false,
            connections: connections::Setup::default(),
            transport_wake: 0.0,
            login: None,
            tray: None,
            update: Default::default(),
        };
        state.refresh();
        state
    }

    fn connection_banner(&self, transport: &Transport) -> Option<El> {
        if self.pane != Pane::Connection { return None; }
        connections::banner(&transport.health)
    }

    fn refresh(&mut self) {
        if !self.server.as_mut().is_some_and(Local::alive) {
            self.server = None;
            match Local::start() {
                Ok(server) => self.server = Some(server),
                Err(message) => {
                    self.rows = Err(message);
                    self.connections.sync_consent(None);
                    if self.pane == Pane::Sessions { self.pane = Pane::Connection; }
                    return;
                }
            }
        }
        let server = self.server.as_mut().unwrap();
        self.rows = server.list();
        self.connections.sync_consent(server.transport.consent.as_deref());
        if self.rows.is_err() {
            if self.pane == Pane::Sessions { self.pane = Pane::Connection; }
        }
    }

    fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        let changed = self.poll_service(now, tx);
        if let Some(tray) = &mut self.tray {
            let updated = tray.sync(self.server.as_mut(), &mut self.update, tx);
            return changed || (updated && self.pane == Pane::Diagnostics);
        }
        changed
    }

    fn poll_service(&mut self, now: f64, tx: &mut Tx) -> bool {
        const TRANSPORT_WAKE: WakeKey = WakeKey::new(1);
        let Some(server) = self.server.as_mut().filter(|server| self.tray.is_some() || self.pane != Pane::Sessions || !server.transport.mode.is_empty())
        else {
            // Update checks and tray commands must still run if the core never started.
            if self.tray.is_some() {
                tx.wake_at_key(TRANSPORT_WAKE, now + 0.25);
                return false;
            }
            tx.cancel_wake(TRANSPORT_WAKE);
            self.transport_wake = 0.0;
            return false;
        };
        if now < self.transport_wake {
            return false;
        }
        self.transport_wake = now + 0.25;
        tx.wake_at_key(TRANSPORT_WAKE, self.transport_wake);

        // Drain child stdout locally. Refresh the private snapshot when authorization or delivery changes.
        let transport = &mut server.transport;
        let before = transport_status(transport);
        transport.refresh();
        let consent_changed = self.connections.sync_consent(transport.consent.as_deref());
        let transport_changed = before != transport_status(transport);
        let mut changed = false;
        if let Some(rows) = server.poll_snapshot() {
            changed = self.rows != rows;
            self.rows = rows;
        }
        let banner_changed = self.pane == Pane::Connection
            && self.connections.tick_banner(&server.transport.health);
        changed || banner_changed || consent_changed || transport_changed
    }

    fn show(&mut self, pane: Pane) {
        self.pane = pane;
        if pane == Pane::Settings && let Some(login) = &mut self.login {
            login.request(None);
            return;
        }
        self.refresh();
    }
}

fn transport_status(transport: &Transport) -> ([&'static str; 4], [Option<String>; 2], bool, bool, bool) {
    (
        [transport.tunnel, transport.access, transport.subscription,
            transport.notice.unwrap_or_default()],
        [Some(transport.phase.clone()), transport.resource.clone()],
        transport.authorized,
        transport.verified,
        transport.route_failed,
    )
}

fn label(value: impl Into<String>) -> El {
    let k = rune_theme_opencode::kit(true);
    text(value.into()).font(k.ty.ui).color(k.c.text_base)
}

fn muted(value: impl Into<String>) -> El {
    let k = rune_theme_opencode::kit(true);
    text(value.into()).font(k.ty.ui).color(k.c.text_muted)
}

fn button_face(id: &'static str, title: impl Into<String>, selected: bool) -> El {
    let title = title.into();
    let k = rune_theme_opencode::kit(true);
    row()
        .key(id)
        .role("button")
        .label(title.clone())
        .focusable(true)
        .press_on_return()
        .h(32.0)
        .px(12.0)
        .radius(6.0)
        .center_y()
        .border(1.0, k.c.border_weak)
        .fill(if selected {
            k.c.surface_raised
        } else {
            k.c.bg_base
        })
        .hover(k.c.hover)
        .child(label(title))
}

fn button(id: &'static str, title: &'static str, selected: bool, action: fn(&mut State)) -> El {
    button_face(id, title, selected).on_press(action)
}

fn nav_item(id: &'static str, title: &'static str, selected: bool, pane: Pane) -> El {
    let k = rune_theme_opencode::kit(true);
    row()
        .key(id)
        .role("button")
        .label(title)
        .focusable(true)
        .press_on_return()
        .w_full()
        .h(34.0)
        .px(12.0)
        .radius(6.0)
        .center_y()
        .fill(if selected { k.c.surface_raised } else { k.c.bg_base })
        .hover(k.c.hover)
        .child(label(title))
        .on_press(move |s: &mut State| s.show(pane))
}

/// A bordered list whose rows are separated by hairlines, like a settings page.
fn list(key: &'static str, rows: Vec<El>) -> El {
    let k = rune_theme_opencode::kit(true);
    let mut list = col()
        .key(key)
        .w_full()
        .radius(10.0)
        .border(1.0, k.c.border_weak)
        .fill(k.c.surface_base);
    for (index, item) in rows.into_iter().enumerate() {
        if index > 0 {
            list = list.child(col().w_full().h(1.0).fill(k.c.border_weak));
        }
        list = list.child(item);
    }
    list
}

fn view(state: &State, _: &mut Cx<State>) -> El {
    let k = rune_theme_opencode::kit(true);
    let online = state.rows.is_ok();
    let consent = state.server.as_ref().and_then(|server| server.transport.consent.as_deref());
    let nav = col()
        .w(200.0)
        .h_full()
        .padding(18.0)
        .gap(6.0)
        .fill(k.c.bg_base)
        .child(
            text("Session Scheduler")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text(if online { "Local · En línea" } else { "Sin conexión" })
                .font(k.ty.ui)
                .color(if online { k.c.success.fg } else { k.c.warning.fg }),
        )
        .child(col().h(8.0))
        .child(nav_item("sessions", "Sesiones", state.pane == Pane::Sessions, Pane::Sessions))
        .child(nav_item(
            "connections",
            if consent.is_some() { "Conexión · Solicitud" } else { "Conexión" },
            state.pane == Pane::Connection,
            Pane::Connection,
        ))
        .child(nav_item("diagnostics", "Diagnóstico", state.pane == Pane::Diagnostics, Pane::Diagnostics));
    let nav = if state.login.is_some() {
        nav.child(nav_item("settings", "Ajustes", state.pane == Pane::Settings, Pane::Settings))
    } else { nav };
    let title = match state.pane {
        Pane::Settings => "Ajustes",
        Pane::Sessions => "Sesiones",
        Pane::Connection => "Conexión",
        Pane::Diagnostics => "Diagnóstico",
    };
    let mut heading = row().w_full().center_y().gap(8.0).child(
        text(title)
            .font(k.ty.body_medium)
            .color(k.c.text_base)
            .grow(1.0),
    );
    if state.pane == Pane::Sessions && online {
        heading = heading.child(archived_toggle(state.show_archived));
    }
    heading = heading.child(button(
        "refresh",
        if online { "Actualizar" } else { "Reintentar" },
        false,
        State::refresh,
    ));
    let mut panel = col()
        .grow(1.0)
        .h_full()
        .padding(24.0)
        .gap(12.0)
        .fill(k.c.surface_raised)
        .child(heading);
    if let Some(server) = &state.server
        && let Some(banner) = state.connection_banner(&server.transport)
    {
        panel = panel.child(banner);
    }
    let body = match state.pane {
        Pane::Settings => state.login.as_ref().map_or_else(col, login::LoginSetting::view),
        Pane::Sessions => sessions(state),
        Pane::Diagnostics => connections::diagnostics(state, state.server.as_ref().map(|server| &server.transport)),
        Pane::Connection => match consent {
            Some(handle) => col().w_full().gap(12.0)
                .child(connections::pending_consent(state, handle)).child(connections::view(state)),
            None => connections::view(state),
        },
    };
    row()
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(nav)
        .child(panel.child(col().key("pane-scroll").w_full().grow(1.0)
            .scroll(ScrollSpec::default())
            .child(body)))
}

fn archived_toggle(value: bool) -> El {
    let k = rune_theme_opencode::kit(true);
    row()
        .key("show-archived")
        .role("checkbox")
        .label("Mostrar archivadas")
        .checked(value)
        .focusable(true)
        .press_on_return()
        .gap(6.0)
        .h(32.0)
        .px(10.0)
        .radius(6.0)
        .center_y()
        .hover(k.c.hover)
        .child(label(if value { "☑" } else { "☐" }))
        .child(label("Mostrar archivadas"))
        .on_press(|s: &mut State| s.show_archived = !s.show_archived)
}

fn sessions(state: &State) -> El {
    let snapshot = match &state.rows {
        Err(message) => {
            return col().w_full().gap(6.0)
                .child(label("Servicio local no disponible"))
                .child(muted(*message).w_full().wrap());
        }
        Ok(snapshot) => snapshot,
    };
    let (rows, total) = snapshot.recent(state.show_archived, RECENT);
    if rows.is_empty() {
        return muted(if state.show_archived {
            "El registro no tiene sesiones."
        } else {
            "No hay sesiones activas. Marca Mostrar archivadas para ver el resto."
        })
        .w_full()
        .wrap();
    }
    let shown = rows.len();
    let mut content = col().w_full().gap(10.0)
        .child(list("session-list", rows.into_iter().map(session_row).collect()));
    if total > shown {
        content = content.child(muted(format!("Mostrando las {shown} más recientes de {total}.")));
    }
    content
}

fn session_row(session: &Session) -> El {
    let k = rune_theme_opencode::kit(true);
    let mut summary = col().grow(1.0).gap(3.0)
        .child(text(format!("{}  /  {}", session.agent, session.project()))
            .font(k.ty.ui_medium)
            .color(k.c.text_base))
        .child(text(session.session_id.clone()).font(k.ty.text_xsmall).color(k.c.text_muted));
    if let Some(turn_id) = &session.turn_id {
        summary = summary.child(
            text(format!("Turno · {turn_id}")).font(k.ty.text_xsmall).color(k.c.text_muted),
        );
    }
    if let Some(attention) = session.attention() {
        summary = summary.child(
            text(attention).font(k.ty.text_xsmall).color(k.c.warning.fg).w_full().wrap(),
        );
    }
    let outcome = session.stop_reason.as_ref().map(|s| format!(" · {s}")).unwrap_or_default();
    let mut status = col().gap(3.0)
        .child(label(format!("{}{outcome}", session.status)));
    if let Some(count) = session.queue_label() {
        status = status.child(muted(count));
    }
    if session.archived {
        status = status.child(text("Archivada").font(k.ty.text_xsmall).color(k.c.text_muted));
    }
    if let Some(created) = session.created() {
        status = status.child(text(created).font(k.ty.text_xsmall).color(k.c.text_muted));
    }
    row().w_full().padding(14.0).gap(16.0).child(summary).child(status)
}

fn main() -> std::process::ExitCode {
    #[cfg(any(windows, target_os = "macos"))]
    updates::run_helper();
    if std::env::args_os().nth(1).as_deref() == Some(std::ffi::OsStr::new("--version")) {
        println!("{}", env!("CARGO_PKG_VERSION"));
        return std::process::ExitCode::SUCCESS;
    }
    rune::ensure_el_hooks();
    tray::run(AppSpec::<State> {
        poll: Some(State::poll),
        scenes: &[
            ("connections", |s| s.show(Pane::Connection)),
            ("diagnostics", |s| s.show(Pane::Diagnostics)),
            ("archived", |s| {
                s.show_archived = true;
                s.show(Pane::Sessions);
            }),
        ],
        ..AppSpec::new("Session Scheduler", (920.0, 640.0), State::open, view)
    })
}
