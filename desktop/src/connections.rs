use crate::{State, button, button_face, label, muted, transport::Transport};
use rune::{El, TextEdit, Tx, col, row, text, text_input};
use serde_json::{Value, json};
use std::path::Path;

#[derive(Clone, Copy, Default, PartialEq)]
enum Route {
    #[default]
    Open,
    Https,
    Secure,
}

impl Route {
    fn mode(self) -> &'static str {
        match self {
            Self::Open => "open",
            Self::Https => "https",
            Self::Secure => "secure",
        }
    }

    fn title(self) -> &'static str {
        match self {
            Self::Open => "OpenTunnel integrado",
            Self::Https => "URL HTTPS propia",
            Self::Secure => "Secure MCP Tunnel",
        }
    }
}

#[derive(Default)]
pub(super) struct Setup {
    draft: Option<Draft>,
    review: Option<Value>,
    browser_code: TextEdit,
    confirm_revoke: bool,
    feedback: Option<&'static str>,
}

#[derive(Default)]
struct Draft {
    route: Route,
    bring_own: bool,
    workspace: TextEdit,
    resource: TextEdit,
    platform_workspace: TextEdit,
    port: TextEdit,
    ready_port: TextEdit,
    start: bool,
    resume: bool,
    answer: bool,
    native_open_code: bool,
}

impl Draft {
    fn ingress_port(&self) -> Option<u16> {
        self.port.text.trim().parse().ok().filter(|port| *port != 0)
    }

    fn config(&self) -> Result<Value, &'static str> {
        let workspace = self.workspace.text.trim();
        if !Path::new(workspace).is_absolute() || !Path::new(workspace).is_dir() {
            return Err("Introduce la ruta absoluta de una carpeta de workspace existente.");
        }
        let mut resource = "";
        let mut platform_workspace = "";
        let port = if self.route == Route::Open {
            0
        } else {
            self.ingress_port().ok_or("Usa un puerto MCP entre 1 y 65535.")?
        };
        let mut ready_port = 0;
        match self.route {
            Route::Open => {}
            Route::Https => {
                resource = self.resource.text.trim();
                if !resource.starts_with("https://")
                    || !resource.ends_with("/mcp")
                    || resource.contains(['@', '?', '#'])
                    || resource.chars().any(char::is_whitespace)
                {
                    return Err("Introduce una URL HTTPS estable que termine en /mcp, sin credenciales, consulta ni fragmento.");
                }
            }
            Route::Secure => {
                platform_workspace = self.platform_workspace.text.trim();
                if platform_workspace.is_empty() {
                    return Err("Indica el workspace autorizado para el túnel en Platform.");
                }
                ready_port = self.ready_port.text.trim().parse::<u16>().unwrap_or(0);
                if ready_port == 0 || port == ready_port {
                    return Err("Usa dos puertos distintos entre 1 y 65535.");
                }
            }
        }
        Ok(json!({
            "mode": self.route.mode(), "workspace": workspace,
            "start": self.start, "continue": self.resume, "answer": self.answer,
            "resource": resource, "platformWorkspace": platform_workspace,
            "port": port, "readyPort": ready_port, "nativeOpenCode": self.native_open_code,
        }))
    }
}

fn card(key: &'static str, title: &str) -> El {
    let k = rune_theme_opencode::kit(true);
    col()
        .key(key)
        .w_full()
        .padding(14.0)
        .gap(8.0)
        .radius(8.0)
        .fill(k.c.surface_base)
        .child(text(title.to_owned()).font(k.ty.ui_medium).color(k.c.text_base).w_full().wrap())
}

fn note(value: impl Into<String>) -> El {
    muted(value).w_full().wrap()
}

fn detail(value: impl Into<String>) -> El {
    label(value).w_full().wrap()
}

fn field(
    key: &'static str,
    title: &'static str,
    value: &TextEdit,
    edit: impl for<'a> Fn(&'a mut State) -> Option<&'a mut TextEdit> + 'static,
) -> El {
    let k = rune_theme_opencode::kit(true);
    col().key(format!("field-{key}")).w_full().gap(4.0).child(detail(title)).child(
        text_input(value, k.ty.ui)
            .key(key)
            .label(title)
            .single_line()
            .w_full()
            .h(36.0)
            .padding(8.0)
            .radius(6.0)
            .fill(k.c.bg_base)
            .color(k.c.text_base)
            .on_edit_opt(edit),
    )
}

fn toggle(id: &'static str, title: &'static str, value: bool, action: fn(&mut Draft)) -> El {
    let k = rune_theme_opencode::kit(true);
    row().key(id).role("checkbox").label(title).checked(value).focusable(true)
        .gap(8.0).h(36.0).px(12.0).radius(6.0).center_y()
        .fill(k.c.bg_base).hover(k.c.hover)
        .child(label(if value { "☑" } else { "☐" }))
        .child(label(title))
        .on_press(move |s: &mut State| {
            if let Some(draft) = s.connections.draft.as_mut() {
                action(draft);
            }
        })
}

fn select_route(id: &'static str, route: Route, selected: bool) -> El {
    button_face(id, route.title(), selected)
        .role("radio").checked(selected)
        .on_press(move |s: &mut State| {
            if let Some(draft) = s.connections.draft.as_mut() {
                draft.route = route;
                s.connections.feedback = None;
            }
        })
}

fn show_destination(destination: &str) -> El {
    let target = destination.to_owned();
    col().key("dot-target").w_full().gap(4.0)
        .child(detail(format!("Destino MCP local · {destination}")))
        .child(button_face("dot-copy-target", "Copiar destino local", false)
            .on_press(move |_: &mut State, tx: &mut Tx| tx.copy(target.clone())))
}

fn draft_form(draft: &Draft, error: Option<&str>) -> El {
    let mut panel = card("dot-draft", "Conectar Dot · 1. Publicar")
        .child(note("Elige cómo llegará Dot a este equipo. La publicación empieza solo al confirmar."))
        .child(row().gap(8.0)
            .child(button("dot-managed", "Configurar por mí", !draft.bring_own, |s| {
                if let Some(draft) = s.connections.draft.as_mut() {
                    draft.route = Route::Open;
                    draft.bring_own = false;
                }
                s.connections.feedback = None;
            }))
            .child(button("dot-byo", "Ya tengo un túnel", draft.bring_own, |s| {
                if let Some(draft) = s.connections.draft.as_mut() {
                    if !draft.bring_own {
                        draft.route = Route::Https;
                    }
                    draft.bring_own = true;
                }
                s.connections.feedback = None;
            })));
    if draft.bring_own {
        panel = panel.child(col().key("dot-external-routes").role("radiogroup").label("Ruta propia").gap(4.0)
            .child(select_route("dot-https", Route::Https, draft.route == Route::Https))
            .child(select_route("dot-secure", Route::Secure, draft.route == Route::Secure)));
    }
    panel = match draft.route {
        Route::Open => panel.child(note("OpenTunnel integrado · Session Scheduler administra la ruta y recupera el mismo hostname.")),
        Route::Https => panel
            .child(note("Configura tu proxy para apuntar solo a este ingreso. Usa Cloudflare con hostname fijo, Tailscale Funnel, OpenTunnel existente u otro proxy público. Un túnel temporal o privado no sirve."))
            .child(field("dot-resource", "URL HTTPS estable de MCP", &draft.resource,
                |s| s.connections.draft.as_mut().map(|draft| &mut draft.resource))),
        Route::Secure => panel
            .child(note("Usa un túnel autorizado en Platform y asociado al mismo workspace de ChatGPT. Session Scheduler no concede permisos de Platform."))
            .child(button_face("dot-platform", "Abrir túneles en Platform", false)
                .on_press(|_: &mut State, tx: &mut Tx| {
                    let _ = tx.open_url("https://platform.openai.com/settings/organization/tunnels");
                }))
            .child(field("dot-platform-workspace", "Workspace autorizado en Platform", &draft.platform_workspace,
                |s| s.connections.draft.as_mut().map(|draft| &mut draft.platform_workspace)))
            .child(field("dot-ready-port", "Puerto de readiness del cliente", &draft.ready_port,
                |s| s.connections.draft.as_mut().map(|draft| &mut draft.ready_port))),
    };
    if draft.route != Route::Open {
        panel = panel.child(field("dot-port", "Puerto local del ingreso MCP", &draft.port,
            |s| s.connections.draft.as_mut().map(|draft| &mut draft.port)));
        if let Some(port) = draft.ingress_port() {
            panel = panel.child(show_destination(&format!("http://127.0.0.1:{port}/mcp")));
        }
    }
    panel = panel
        .child(field("dot-workspace", "Ruta absoluta del workspace local", &draft.workspace,
            |s| s.connections.draft.as_mut().map(|draft| &mut draft.workspace)))
        .child(note("Dot puede leer el workspace elegido. Selecciona otras operaciones solo si las necesitas."))
        .child(toggle("dot-start", "Iniciar sesiones", draft.start, |d| d.start = !d.start))
        .child(toggle("dot-continue", "Continuar sesiones", draft.resume, |d| d.resume = !d.resume))
        .child(toggle("dot-answer", "Responder preguntas", draft.answer, |d| d.answer = !d.answer))
        .child(note("Responder preguntas no permite aprobar la ejecución de herramientas del agente."))
        .child(toggle("dot-native-opencode", "Usar el OpenCode local que ya está en ejecución", draft.native_open_code,
            |d| d.native_open_code = !d.native_open_code))
        .child(note("Session Scheduler usa la CLI oficial de OpenCode para el acceso local. Si activas esta opción, cierra y vuelve a abrir Session Scheduler antes del primer turno de OpenCode."));
    if let Some(error) = error {
        panel = panel.child(detail(error).key("dot-form-error"));
    }
    panel.child(row().gap(8.0)
            .child(button("dot-review", "Revisar publicación", true, review))
            .child(button("dot-cancel-draft", "Cancelar", false, |s| s.connections = Setup::default())))
}

fn review(state: &mut State) {
    if let Some(draft) = &state.connections.draft {
        match draft.config() {
            Ok(config) => {
                state.connections.review = Some(config);
                state.connections.feedback = None;
            }
            Err(message) => state.connections.feedback = Some(message),
        }
    }
}

fn confirm_publication(config: &Value, draft: &Draft) -> El {
    let mut operations = vec!["leer"];
    for (enabled, operation) in [(draft.start, "iniciar"), (draft.resume, "continuar"), (draft.answer, "responder")] {
        if enabled {
            operations.push(operation);
        }
    }
    let mut panel = card("dot-confirmation", "1. Confirmar publicación")
        .child(detail(draft.route.title()))
        .child(detail(format!("Workspace local · {}", config["workspace"].as_str().unwrap_or_default())))
        .child(detail(format!("Operaciones · {}", operations.join(", "))));
    if draft.native_open_code {
        panel = panel.child(detail("OpenCode local · activado"))
            .child(note("Tras publicar, cierra y vuelve a abrir Session Scheduler antes del primer turno de OpenCode."));
    }
    panel = match draft.route {
        Route::Open => panel,
        Route::Https => panel
            .child(detail(format!("URL MCP · {}", draft.resource.text.trim())))
            .child(detail(format!("Destino MCP local · http://127.0.0.1:{}/mcp", config["port"]))),
        Route::Secure => panel
            .child(detail(format!("Workspace autorizado en Platform · {}", draft.platform_workspace.text.trim())))
            .child(detail(format!("Puerto MCP · {} · Readiness · {}", config["port"], config["readyPort"]))),
    };
    panel.child(note("Publicar habilita la ruta remota. Dot todavía debe autorizarse."))
        .child(row().gap(8.0)
            .child(button("dot-publish", "Publicar", true, publish))
            .child(button("dot-edit-draft", "Volver", false, |s| s.connections.review = None))
            .child(button("dot-cancel-draft", "Cancelar", false, |s| s.connections = Setup::default())))
}

fn publish(state: &mut State) {
    if state.rows.is_err() {
        state.connections.feedback = Some("El servicio local no responde. Pulsa Actualizar antes de publicar.");
        state.connections.review = None;
        return;
    }
    if let Some(server) = state.server.as_mut() {
        if let Some(config) = state.connections.review.take() {
            server.transport.publish(config);
            state.refresh();
            if state.server.as_ref().is_some_and(|server| has_publication(&server.transport)) {
                state.connections = Setup::default();
            }
        }
    }
}

fn consent(state: &mut State, handle: &str, approve: bool) {
    if let Some(server) = state.server.as_mut() {
        server.transport.refresh();
        if server.transport.consent.as_deref() != Some(handle) {
            state.connections.browser_code = TextEdit::default();
            state.connections.feedback = Some("La solicitud ya no está pendiente. Revisa el navegador.");
            return;
        }
        if approve {
            if state.connections.browser_code.text.trim() != handle {
                return;
            }
            server.transport.approve(handle);
        } else {
            server.transport.deny(handle);
        }
        state.connections.browser_code = TextEdit::default();
        state.connections.feedback = None;
        state.refresh();
    }
}

fn authorization(state: &State, transport: &Transport) -> El {
    if transport.authorized && transport.consent.is_none() {
        return card("dot-authorization", "2. Autorizar Dot").child(detail("Autorización vigente"));
    }
    let mut panel = card("dot-authorization", "2. Autorizar Dot");
    if transport.mode == "secure" {
        panel = panel.child(note("Confirma en Platform que el túnel esté asociado al workspace de ChatGPT. La comprobación local de readiness no confirma esa asociación."))
            .child(note("Apunta el cliente de Secure MCP Tunnel a este destino con el bearer MCP. En ChatGPT, añade un servidor MCP llamado Session Scheduler y selecciona ese mismo túnel."))
            .child(button("dot-copy-bearer", "Copiar bearer MCP", false, |s| {
                if let Some(server) = s.server.as_mut() {
                    server.transport.copy_bearer();
                }
                s.refresh();
            }));
    } else if let Some(resource) = &transport.resource {
        panel = panel.child(note("En el workspace elegido de ChatGPT, añade un servidor MCP llamado Session Scheduler con esta URL y autenticación OAuth. Habilita la app en Dot e inicia el consentimiento desde ChatGPT."))
            .child(detail(resource));
        let resource = resource.clone();
        panel = panel.child(button_face("dot-copy-url", "Copiar URL MCP", false)
            .on_press(move |_: &mut State, tx: &mut Tx| tx.copy(resource.clone())));
    } else {
        return panel.child(note("La URL MCP todavía no está lista. Pulsa Actualizar para comprobar el estado de la ruta."));
    }
    panel = panel.child(button_face("dot-chatgpt", "Abrir ChatGPT", true)
        .on_press(|_: &mut State, tx: &mut Tx| {
            let _ = tx.open_url("https://chatgpt.com/plugins");
        }));
    if !transport.registration.is_empty() {
        panel = panel.child(note(transport.registration));
    }
    if let Some(handle) = &transport.consent {
        let approved_handle = handle.clone();
        let rejected_handle = handle.clone();
        panel = panel
            .child(detail(format!("Código de la solicitud local · {handle}")))
            .child(note("Verifica que el navegador muestra el mismo código. Escribe el código que ves en el navegador para aprobar esta solicitud."))
            .child(field("dot-browser-code", "Código que muestra el navegador", &state.connections.browser_code,
                |s| Some(&mut s.connections.browser_code)))
            .child(row().gap(8.0)
                .child(button_face("dot-approve", "Aprobar en este equipo", true)
                    .on_press(move |s: &mut State| consent(s, &approved_handle, true))
                    .disabled(state.connections.browser_code.text.trim() != handle))
                .child(button_face("dot-deny", "Rechazar solicitud", false)
                    .on_press(move |s: &mut State| consent(s, &rejected_handle, false))));
    } else if transport.mode != "secure" {
        panel = panel.child(note("Después de iniciar el consentimiento en el navegador, pulsa Actualizar para ver la solicitud local."));
    }
    panel
}

fn verification(state: &State, transport: &Transport) -> El {
    let reading = if transport.verified { "Comprobada" } else { "Pendiente de comprobar" };
    let mut panel = card("dot-verification", "3. Verificar")
        .child(detail(format!("Lectura MCP · {reading}")))
        .child(note(transport.access))
        .child(detail(format!("Suscripción · {}", transport.subscription)));
    if let Some(receipt) = state.rows.as_ref().ok().and_then(|snapshot| snapshot.receipt.as_ref()) {
        panel = panel.child(detail("Última entrega registrada en este equipo · puede pertenecer a otra autorización. Compara estos identificadores con el aviso recibido en Dot."))
            .child(note(format!("Sesión · {}", receipt.session_id)))
            .child(note(format!("Turno · {}", receipt.turn_id)))
            .child(note(format!("Evento · {}", receipt.event_id)));
    } else {
        panel = panel.child(detail("Entrega de eventos · sin acuse registrado"));
    }
    if transport.authorized {
        panel = panel.child(note("Pide a Dot que liste las sesiones. Haz un turno de prueba en el workspace y comprueba que el aviso turn.completed llegue a Dot. Pulsa Actualizar para consultar el acuse."));
    }
    panel
}

fn revoke(state: &mut State) {
    if let Some(server) = state.server.as_mut() {
        server.transport.revoke();
    }
    state.connections = Setup::default();
    state.refresh();
}

fn manage(state: &State, transport: &Transport) -> El {
    let mut panel = card("dot-management", "4. Administrar");
    if state.connections.confirm_revoke {
        panel = panel.child(note("Se corta el acceso de Dot y se cancelan los avisos pendientes. El historial local y tu túnel externo se conservan."))
            .child(row().gap(8.0)
                .child(button("dot-revoke", "Confirmar revocación", true, revoke))
                .child(button("dot-keep", "Volver", false, |s| s.connections.confirm_revoke = false)));
    } else {
        let mut actions = row().gap(8.0).child(button("dot-retry", "Reintentar ruta", false, |s| {
            if let Some(server) = s.server.as_mut() {
                server.transport.retry();
            }
            s.refresh();
        }));
        actions = if transport.authorized {
            actions.child(button("dot-revoke-review", "Revocar acceso", false, |s| s.connections.confirm_revoke = true))
        } else {
            actions.child(button("dot-cancel-publication", "Cancelar conexión", false, revoke))
        };
        panel = panel.child(actions);
    }
    panel
}

fn has_publication(transport: &Transport) -> bool {
    !transport.mode.is_empty() && transport.phase != "revoked"
}

pub(super) fn view(state: &State) -> El {
    let status = if state.rows.is_ok() { "En línea" } else { "No disponible" };
    let mut overview = card("dot-overview", "Estado de la conexión").child(detail(format!("Servicio local · {status}")));
    let Some(server) = &state.server else {
        if let Err(message) = &state.rows {
            overview = overview.child(note(*message));
        }
        return overview;
    };
    let transport = &server.transport;
    overview = overview.child(detail(format!("Estado de la ruta · {}", transport.tunnel)));
    let phase = match transport.phase.as_str() {
        "publishing" => Some("Comprobando la publicación"),
        "authorize" => Some("Pendiente de autorizar Dot"),
        "verify" => Some("Pendiente de verificar la conexión"),
        "manage" => Some("Conexión lista para administrar"),
        "failed" => Some("La comprobación de la ruta falló"),
        "revoked" => Some("Acceso de Dot revocado"),
        _ => None,
    };
    if let Some(phase) = phase {
        overview = overview.child(detail(phase).key("dot-phase"));
    }
    if let Some(message) = transport.notice {
        overview = overview.child(note(message).key("dot-feedback"));
    }
    let mut content = col().w_full().gap(12.0);
    if !has_publication(transport) {
        overview = overview.child(detail("Solo local"));
        return content.child(overview).child(match (&state.connections.draft, &state.connections.review) {
            (Some(draft), Some(config)) => confirm_publication(config, draft),
            (Some(draft), None) => draft_form(draft, state.connections.feedback),
            _ => card("dot-local", "Dot")
                .child(note("Conecta Dot para leer sesiones del workspace que elijas y recibir avisos de finalización."))
                .child(button("dot-connect", "Conectar Dot", true, |s| {
                    s.connections.draft = Some(Draft { port: TextEdit::new("49211"), ..Draft::default() });
                })),
        });
    }
    let route = match transport.mode {
        "open" => Route::Open.title(),
        "https" => Route::Https.title(),
        "secure" => Route::Secure.title(),
        mode => mode,
    };
    overview = overview
        .child(detail(format!("Ruta · {route}")))
        .child(detail(format!("Workspace local · {}", transport.workspace)))
        .child(detail(format!("Alcance · {}", transport.scope)))
        .child(detail(if transport.authorized && transport.consent.is_none() { "Dot · autorizado" } else { "Dot · sin autorización vigente" }));
    if let Some(destination) = &transport.destination {
        overview = overview.child(show_destination(destination));
    }
    if let Some(resource) = &transport.resource {
        overview = overview.child(detail(format!("URL MCP · {resource}")));
    }
    if let Some(message) = state.connections.feedback {
        overview = overview.child(note(message).key("dot-feedback"));
    }
    content = content.child(overview).child(authorization(state, transport));
    content.child(verification(state, transport)).child(manage(state, transport))
}
