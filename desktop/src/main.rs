#![forbid(unsafe_code)]
#![cfg_attr(windows, windows_subsystem = "windows")]
mod local;
mod snapshot;
mod transport;

use local::Local;
use rune::{AppSpec, Cx, El, ScrollSpec, col, row, text};
use snapshot::Snapshot;
use std::path::Path;

#[derive(Clone, Copy, PartialEq)]
enum Pane {
    Sessions,
    History,
    Doctor,
}

struct State {
    pane: Pane,
    server: Option<Local>,
    rows: Result<Snapshot, &'static str>,
    page: usize,
}

impl State {
    fn open() -> Self {
        let mut state = Self {
            pane: Pane::Sessions,
            server: None,
            rows: Err("Iniciando el servicio local"),
            page: 0,
        };
        state.refresh();
        state
    }

    fn refresh(&mut self) {
        self.page = 0;
        if !self.server.as_mut().is_some_and(Local::alive) {
            self.server = None;
            match Local::start() {
                Ok(server) => self.server = Some(server),
                Err(message) => {
                    self.rows = Err(message);
                    self.pane = Pane::Doctor;
                    return;
                }
            }
        }
        self.rows = self.server.as_mut().unwrap().list();
        if self.rows.is_err() {
            self.pane = Pane::Doctor;
        }
    }

    fn connect(&mut self, mode: &'static str) {
        if let Some(server) = self.server.as_mut() {
            server.transport.connect(mode);
        }
        self.refresh();
    }

    fn show(&mut self, pane: Pane) {
        self.pane = pane;
        self.refresh();
    }
}

fn label(value: impl Into<String>) -> El {
    let k = rune_theme_opencode::kit(true);
    text(value.into()).font(k.ty.ui).color(k.c.text_base)
}

fn muted(value: impl Into<String>) -> El {
    let k = rune_theme_opencode::kit(true);
    text(value.into()).font(k.ty.ui).color(k.c.text_muted)
}

fn button(id: &'static str, title: &'static str, selected: bool, action: fn(&mut State)) -> El {
    let k = rune_theme_opencode::kit(true);
    row()
        .key(id)
        .role("button")
        .label(title)
        .focusable(true)
        .h(36.0)
        .px(12.0)
        .radius(6.0)
        .center_y()
        .fill(if selected {
            k.c.surface_raised
        } else {
            k.c.bg_base
        })
        .hover(k.c.hover)
        .on_press(action)
        .child(label(title))
}

fn view(state: &State, _: &mut Cx<State>) -> El {
    let k = rune_theme_opencode::kit(true);
    let online = state.rows.is_ok();
    let nav = col()
        .w(212.0)
        .h_full()
        .padding(18.0)
        .gap(10.0)
        .fill(k.c.bg_base)
        .child(
            text("Session Scheduler")
                .font(k.ty.body_medium)
                .color(k.c.text_base),
        )
        .child(
            text(if online {
                "Local · En línea"
            } else {
                "Sin conexión"
            })
            .font(k.ty.ui)
            .color(if online {
                k.c.success.fg
            } else {
                k.c.warning.fg
            }),
        )
        .child(button(
            "sessions",
            "Sesiones",
            state.pane == Pane::Sessions,
            |s| s.show(Pane::Sessions),
        ))
        .child(button(
            "history",
            "Historial",
            state.pane == Pane::History,
            |s| s.show(Pane::History),
        ))
        .child(button(
            "doctor",
            "Diagnóstico",
            state.pane == Pane::Doctor,
            |s| s.show(Pane::Doctor),
        ));
    let title = match state.pane {
        Pane::Sessions => "Sesiones",
        Pane::History => "Historial",
        Pane::Doctor => "Diagnóstico",
    };
    let mut content = col()
        .grow(1.0)
        .h_full()
        .scroll(ScrollSpec::default())
        .padding(24.0)
        .gap(12.0)
        .fill(k.c.surface_raised)
        .child(
            row()
                .w_full()
                .center_y()
                .child(
                    text(title)
                        .font(k.ty.body_medium)
                        .color(k.c.text_base)
                        .grow(1.0),
                )
                .child(button(
                    "refresh",
                    if online { "Actualizar" } else { "Reintentar" },
                    false,
                    State::refresh,
                )),
        );
    match &state.rows {
        Err(message) => {
            content = content
                .child(label("Servicio local no disponible"))
                .child(muted(*message))
        }
        Ok(snapshot) if state.pane == Pane::Doctor => {
            content = content
                .child(label("Scheduler local"))
                .child(text("Operativo").font(k.ty.ui_medium).color(k.c.success.fg))
                .child(muted(format!(
                    "Lectura autenticada · {} sesiones en el registro",
                    snapshot.sessions.len()
                )));
            let server = state.server.as_ref().unwrap();
            let transport = &server.transport;
            content = content
                .child(
                    row()
                        .gap(8.0)
                        .child(button(
                            "open",
                            "Conectar OpenTunnel",
                            transport.mode == "open",
                            |s| s.connect("open"),
                        ))
                        .child(button(
                            "secure",
                            "Usar Secure MCP Tunnel",
                            transport.mode == "secure",
                            |s| s.connect("secure"),
                        )),
                )
                .child(label(format!("Túnel · {}", transport.tunnel)));
            if let Some(notice) = transport.notice {
                content = content.child(muted(notice));
            }
            if let Some(url) = &transport.resource {
                content = content
                    .child(muted(
                        "Registra esta URL en ChatGPT con OAuth y habilita la app en Dot.",
                    ))
                    .child(label(url))
                    .child(muted(transport.registration));
            }
            content = content
                .child(label(format!("MCP · {}", transport.access)))
                .child(label(format!("Suscripción · {}", transport.subscription)));
            for line in snapshot.doctor() {
                content = content.child(label(line).w_full().wrap());
            }
        }
        Ok(snapshot) => {
            content = content.child(muted(snapshot.dot_permissions()).w_full().wrap());
            const PAGE: usize = 4;
            let visible: Vec<_> = snapshot
                .sessions
                .iter()
                .filter(|s| state.pane == Pane::History || !s.archived)
                .collect();
            if visible.is_empty() {
                content = content.child(muted("El registro no tiene sesiones en esta vista."));
            }
            for session in visible.iter().skip(state.page * PAGE).take(PAGE) {
                let project = Path::new(&session.workspace)
                    .file_name()
                    .and_then(|p| p.to_str())
                    .unwrap_or(&session.workspace);
                let archived = if session.archived {
                    " · Archivada"
                } else {
                    ""
                };
                let outcome = session
                    .stop_reason
                    .as_ref()
                    .map(|s| format!(" · {s}"))
                    .unwrap_or_default();
                let mut card = col()
                    .w_full()
                    .padding(12.0)
                    .gap(5.0)
                    .radius(8.0)
                    .fill(k.c.surface_base)
                    .child(label(format!("{}  /  {project}{archived}", session.agent)))
                    .child(muted(&session.session_id));
                if let Some(turn_id) = &session.turn_id {
                    card = card.child(muted(format!("Turno · {turn_id}")).w_full().wrap());
                }
                card = card.child(label(format!("{}{outcome}", session.status)));
                for line in session.capability_lines() {
                    card = card.child(muted(line).w_full().wrap());
                }
                for line in session.conversation() {
                    card = card.child(label(line).w_full().wrap());
                }
                content = content.child(card);
            }
            let mut controls = row().gap(12.0);
            if state.page > 0 {
                controls = controls.child(button("previous", "Anterior", false, |s| s.page -= 1));
            }
            if (state.page + 1) * PAGE < visible.len() {
                controls = controls.child(button("next", "Siguiente", false, |s| s.page += 1));
            }
            content = content.child(controls);
        }
    }
    row()
        .w_full()
        .h_full()
        .fill(k.c.bg_base)
        .child(nav)
        .child(content)
}

fn main() {
    rune::ensure_el_hooks();
    rune::run(AppSpec::<State> {
        scenes: &[
            ("doctor", |s| s.show(Pane::Doctor)),
            ("history", |s| s.show(Pane::History)),
        ],
        ..AppSpec::new("Session Scheduler", (920.0, 620.0), State::open, view)
    });
}
