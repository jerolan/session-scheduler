mod banner;
#[cfg(test)]
pub(crate) use tests::banner_message;
pub(super) use banner::banner;
mod diagnostics;
pub use diagnostics::{diagnostics, UpdateStatus};
use crate::{State, button, button_face, label, list, muted, transport::Transport};
use rune::{El, TextEdit, Tx, col, row, text, text_input};
use serde_json::{Value, json};
use crate::transport::LEVELS;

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
    last_banner: Option<&'static str>,
    draft: Option<Draft>,
    review: Option<Value>,
    consent_handle: Option<String>,
    ceiling: usize,
    idle_expiry: bool,
    adding: bool,
    name: TextEdit,
    folder: TextEdit,
    registry_error: Option<&'static str>,
    browser_code: TextEdit,
    confirm_revoke: bool,
    feedback: Option<&'static str>,
}

impl Setup {
    pub(super) fn sync_consent(&mut self, handle: Option<&str>) -> bool {
        if self.consent_handle.as_deref() == handle {
            return false;
        }
        self.consent_handle = handle.map(str::to_owned);
        self.ceiling = 0;
        self.idle_expiry = false;
        self.browser_code = TextEdit::default();
        true
    }
}

#[derive(Default)]
struct Draft {
    route: Route,
    bring_own: bool,
    resource: TextEdit,
    platform_workspace: TextEdit,
    association_confirmed: bool,
    port: TextEdit,
    ready_port: TextEdit,
    ceiling: usize,
    idle_expiry: bool,
    native_open_code: bool,
}

impl Draft {
    fn ingress_port(&self) -> Option<u16> {
        self.port.text.trim().parse().ok().filter(|port| *port != 0)
    }

    fn config(&self) -> Result<Value, &'static str> {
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
            "idleExpiry": self.idle_expiry, "mode": self.route.mode(), "runtimeModeCeiling": LEVELS[self.ceiling].0,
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
    row().key(id).role("checkbox").label(title).checked(value).focusable(true).press_on_return()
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

fn choice(key: &'static str, title: &'static str, selected: bool) -> El {
    let caption = if selected { format!("● {title}") } else { title.to_owned() };
    button_face(key, caption, selected).role("radio").label(title).checked(selected)
}

fn levels(selected: usize, secure: bool, idle: bool) -> El {
    let mut group = col().w_full().gap(4.0).role("radiogroup").label("Nivel máximo")
        .child(detail("Nivel máximo para todo el entorno"));
    for (i,(key,title)) in LEVELS.iter().copied().enumerate() {
        group = group.child(choice(key,title,i == selected)
            .on_press(move |s: &mut State| {
                if secure {
                    if let Some(draft) = &mut s.connections.draft { draft.ceiling = i; }
                } else { s.connections.ceiling = i; }
            }));
    }
    let mut expiry = row().gap(8.0).role("radiogroup").label("Vencimiento");
    for (value,key,title) in [(false,"dot-never","No caduca"),(true,"dot-idle","30 días sin uso")] {
        expiry = expiry.child(choice(key,title,idle == value)
            .on_press(move |s: &mut State| {
                if secure {
                    if let Some(draft) = &mut s.connections.draft { draft.idle_expiry = value; }
                } else { s.connections.idle_expiry = value; }
            }));
    }
    col().w_full().gap(6.0).child(group).child(detail(if idle { "Vencimiento · 30 días sin uso" } else { "Vencimiento · No caduca" })).child(expiry)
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
        .child(toggle("dot-native-opencode", "Usar el OpenCode local que ya está en ejecución", draft.native_open_code,
            |d| d.native_open_code = !d.native_open_code))
        .child(note("Session Scheduler usa la CLI oficial de OpenCode para el acceso local. Si activas esta opción, cierra y vuelve a abrir Session Scheduler antes del primer turno de OpenCode."));
    if draft.route == Route::Secure { panel = panel.child(levels(draft.ceiling,true,draft.idle_expiry)); }
    if let Some(error) = error {
        panel = panel.child(detail(error).key("dot-form-error"));
    }
    panel.child(row().gap(8.0)
            .child(button("dot-review", "Revisar publicación", true, review))
            .child(button("dot-cancel-draft", "Cancelar", false, |s| s.connections = Setup::default())))
}

fn review(state: &mut State) {
    if let Some(draft) = &mut state.connections.draft {
        draft.association_confirmed = false;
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
    let mut panel = card("dot-confirmation", "1. Confirmar publicación")
        .child(detail(draft.route.title()));
    if draft.route == Route::Secure {
        panel = panel.child(detail(format!("Nivel máximo · {}", LEVELS[draft.ceiling].1)))
            .child(detail(if draft.idle_expiry { "30 días sin uso" } else { "No caduca" }));
    }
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
            .child(detail(format!("Workspace de ChatGPT · {}", draft.platform_workspace.text.trim())))
            .child(detail(format!("Puerto MCP · {} · Readiness · {}", config["port"], config["readyPort"])))
            .child(note("En Platform, abre el túnel que usa este cliente y comprueba que el workspace indicado figure en ChatGPT workspaces. El estado del cliente no confirma esa asociación."))
            .child(toggle("dot-confirm-association", "Verifiqué la asociación en Platform", draft.association_confirmed,
                |d| d.association_confirmed = !d.association_confirmed)),
    };
    panel.child(note("Publicar habilita la ruta remota. Dot todavía debe autorizarse."))
        .child(row().gap(8.0)
            .child(button("dot-publish", "Publicar", true, publish)
                .disabled(draft.route == Route::Secure && !draft.association_confirmed))
            .child(button("dot-edit-draft", "Volver", false, |s| s.connections.review = None))
            .child(button("dot-cancel-draft", "Cancelar", false, |s| s.connections = Setup::default())))
}

fn publish(state: &mut State) {
    if state.connections.draft.as_ref().is_some_and(|d| d.route == Route::Secure && !d.association_confirmed) {
        return;
    }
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
        state.connections.sync_consent(server.transport.consent.as_deref());
        if server.transport.consent.as_deref() != Some(handle) {
            state.connections.feedback = Some("La solicitud ya no está pendiente. Revisa el navegador.");
            return;
        }
        if approve {
            if state.connections.browser_code.text.trim() != handle {
                return;
            }
            server.transport.approve(handle, LEVELS[state.connections.ceiling].0, state.connections.idle_expiry);
        } else {
            server.transport.deny(handle);
        }
        state.connections.browser_code = TextEdit::default();
        state.connections.feedback = None;
    }
}

pub(super) fn pending_consent(state: &State, handle: &str) -> El {
    let k = rune_theme_opencode::kit(true);
    let approved_handle = handle.to_owned();
    let rejected_handle = handle.to_owned();
    card("dot-consent", "Dot solicita acceso")
        .child(
            text(format!("Código de esta solicitud: {handle}"))
                .font(k.ty.body_medium)
                .color(k.c.warning.fg)
                .w_full()
                .wrap(),
        )
        .child(note("Comprueba que el código coincide con el del navegador. Pega el código del navegador y pulsa Aprobar."))
        .child(levels(state.connections.ceiling,false,state.connections.idle_expiry))
        .child(field("dot-browser-code", "Código del navegador", &state.connections.browser_code,
            |s| Some(&mut s.connections.browser_code)))
        .child(row().gap(8.0)
            .child(button_face("dot-approve", "Aprobar", true)
                .on_press(move |s: &mut State| consent(s, &approved_handle, true))
                .disabled(state.connections.browser_code.text.trim() != handle))
            .child(button_face("dot-deny", "Rechazar", false)
                .on_press(move |s: &mut State| consent(s, &rejected_handle, false))))
}

/// One settings row: title and description on the left, status or action on the right.
fn setting(key: &'static str, title: &'static str, lines: Vec<El>, trailing: Option<El>) -> El {
    let k = rune_theme_opencode::kit(true);
    let mut info = col().grow(1.0).gap(3.0)
        .child(text(title).font(k.ty.ui_medium).color(k.c.text_base));
    for line in lines {
        info = info.child(line);
    }
    let row = row().key(key).w_full().padding(14.0).gap(16.0).center_y().child(info);
    match trailing {
        Some(trailing) => row.child(trailing),
        None => row,
    }
}

fn line(value: impl Into<String>) -> El {
    let k = rune_theme_opencode::kit(true);
    text(value.into()).font(k.ty.text_small).color(k.c.text_muted).w_full().wrap()
}

fn badge(value: &'static str, good: bool) -> El {
    let k = rune_theme_opencode::kit(true);
    text(value).font(k.ty.ui_medium).color(if good { k.c.success.fg } else { k.c.warning.fg })
}

fn copy(id: &'static str, value: String) -> El {
    button_face(id, "Copiar", false).on_press(move |_: &mut State, tx: &mut Tx| tx.copy(value.clone()))
}

fn revoke(state: &mut State) {
    if let Some(server) = state.server.as_mut() {
        server.transport.revoke();
    }
    state.connections = Setup::default();
    state.refresh();
}

fn has_publication(transport: &Transport) -> bool {
    !transport.mode.is_empty() && transport.phase != "revoked"
}

pub(crate) fn published(transport: &Transport) -> bool {
    has_publication(transport) && transport.phase != "cleanup_pending"
}

fn route_title(mode: &str) -> &str {
    match mode {
        "open" => Route::Open.title(),
        "https" => Route::Https.title(),
        "secure" => Route::Secure.title(),
        mode => mode,
    }
}

fn route(state: &State, transport: &Transport) -> El {
    let published = has_publication(transport);
    let mut lines = vec![line(if published { route_title(transport.mode) } else { "Solo local" })];
    lines.push(line(format!("Túnel · {}", transport.tunnel)));
    let phase = match transport.phase.as_str() {
        "publishing" => Some("Comprobando la publicación"),
        _ if transport.route_failed => Some("La comprobación de la ruta falló"),
        "revoked" => Some("Acceso de Dot revocado"),
        _ => None,
    };
    if let Some(phase) = phase {
        lines.push(line(phase).key("dot-phase"));
    }
    if let Some(message) = transport.notice {
        lines.push(line(message).key("dot-feedback"));
    }
    let action = if transport.phase == "cleanup_pending" {
        Some(button_face("dot-retry-cleanup", "Reintentar limpieza", false).on_press(|s: &mut State| {
            if let Some(server) = s.server.as_mut() {
                server.transport.retry();
            }
        }))
    } else if !published && state.connections.draft.is_none() {
        lines.push(line("Conecta Dot para leer sesiones del entorno y recibir avisos de finalización."));
        Some(button("dot-connect", "Conectar Dot", true, |s| {
            s.connections.draft = Some(Draft { port: TextEdit::new("49211"), ..Draft::default() });
        }))
    } else {
        None
    };
    setting("dot-route", "Acceso remoto", lines, action)
}

fn mcp_url(transport: &Transport) -> El {
    if transport.mode == "secure" {
        return setting("dot-bearer", "Bearer MCP", vec![
            line("Configura el cliente del túnel con el destino local y el bearer MCP."),
        ], Some(button("dot-copy-bearer", "Copiar", false, |s| {
            if let Some(server) = s.server.as_mut() {
                server.transport.copy_bearer();
            }
        })));
    }
    match &transport.resource {
        Some(resource) => setting("dot-url", "URL MCP", vec![line(resource.clone())],
            Some(copy("dot-copy-url", resource.clone()))),
        None => setting("dot-url", "URL MCP", vec![line("Esperando la URL MCP…")], None),
    }
}

fn needs_authorization_request(transport: &Transport) -> bool {
    !transport.authorized && transport.consent.is_none()
}

fn dot(state: &State, transport: &Transport) -> El {
    let mut lines = vec![line(if transport.consent.is_some() {
        "Solicitud pendiente"
    } else if transport.authorized {
        "Autorizado"
    } else {
        "No autorizado"
    })];
    if (transport.authorized || transport.mode == "secure")
        && let Ok(snapshot) = &state.rows
        && let Some(expiry) = snapshot.dot_expiry()
    {
        lines.push(line(expiry));
    }
    if let Some(message) = state.connections.feedback {
        lines.push(line(message).key("dot-action-feedback"));
    }
    let action = needs_authorization_request(transport).then(|| {
        button_face("dot-chatgpt", "Abrir ChatGPT", true).on_press(|_: &mut State, tx: &mut Tx| {
            let _ = tx.open_url("https://chatgpt.com/plugins");
        })
    });
    setting("dot-authorization", "Dot", lines, action)
}

fn manage(state: &State, transport: &Transport) -> El {
    if state.connections.confirm_revoke {
        return setting("dot-management", "Revocar acceso", vec![
            line("Se corta el acceso de Dot y se cancelan los avisos pendientes. El historial local y tu túnel externo se conservan."),
        ], Some(row().gap(8.0)
            .child(button("dot-keep", "Volver", false, |s| s.connections.confirm_revoke = false))
            .child(button("dot-revoke", "Confirmar", true, revoke))));
    }
    if transport.authorized {
        setting("dot-management", "Revocar acceso", vec![line("Corta el acceso de Dot. Conserva el historial local.")],
            Some(button("dot-revoke-review", "Revocar", false, |s| s.connections.confirm_revoke = true)))
    } else {
        setting("dot-management", "Cancelar conexión", vec![line("Retira la publicación antes de autorizar a Dot.")],
            Some(button("dot-cancel-publication", "Cancelar", false, revoke)))
    }
}

fn connection_rows(state: &State, transport: &Transport, rows: &mut Vec<El>) {
    rows.push(route(state, transport));
    if published(transport) {
        if transport.mode == "secure" && transport.grant_revoked {
            rows.push(setting("dot-authorization", "Dot", vec![line("No autorizado"),
                line("Retira la conexión y vuelve a configurar Secure MCP Tunnel para generar otro bearer.")],
                Some(button("dot-cancel-publication", "Retirar conexión", false, revoke))));
            return;
        }
        rows.push(mcp_url(transport));
        if needs_authorization_request(transport)
            && let Some(destination) = &transport.destination
        {
            rows.push(setting("dot-target", "Destino MCP local", vec![line(destination.clone())],
                Some(copy("dot-copy-target", destination.clone()))));
        }
        rows.push(dot(state, transport));
        rows.push(manage(state, transport));
    }
}

pub(super) fn view(state: &State) -> El {
    let service = match &state.rows {
        Ok(snapshot) => setting("service", "Servicio local", vec![
            line(format!("Lectura autenticada · {} sesiones en el registro", snapshot.sessions.len())),
        ], Some(badge("Operativo", true))),
        Err(message) => setting("service", "Servicio local", vec![line(*message)], Some(badge("No disponible", false))),
    };
    let mut rows = vec![service];
    let Some(server) = &state.server else {
        return list("connection", rows);
    };
    if let Ok(snapshot) = &state.rows {
        if let Some(agents) = snapshot.agents() {
            rows.push(setting("agents", "Agentes disponibles", vec![line(agents)], None));
        }
        rows.push(setting("permissions", "Nivel máximo de Dot", vec![line(snapshot.dot_permissions())], None));
    }
    let transport = &server.transport;
    let mut entries = vec![];
    for (index,entry) in transport.workspaces.iter().enumerate() {
        let name = &entry.name;
        let path = entry.path.clone();
        entries.push(row().key(format!("workspace-{index}")).w_full().center_y().gap(8.0)
            .child(col().grow(1.0).child(detail(name.to_owned())).child(line(path.display().to_string())))
            .child(button_face("remove-workspace","Quitar",false).key(format!("remove-{index}"))
                .label(format!("Quitar {name}"))
                .on_press(move |s: &mut State| {
                    if let Some(server) = &mut s.server {
                        s.connections.registry_error = server.transport.remove_workspace(&path).err();
                    }
                })));
    }
    if entries.is_empty() { entries.push(line("Sin workspaces registrados")); }
    if state.connections.adding {
        entries.push(field("workspace-name","Nombre",&state.connections.name,|s| Some(&mut s.connections.name)));
        entries.push(field("workspace-folder","Ruta absoluta",&state.connections.folder,|s| Some(&mut s.connections.folder)));
        entries.push(button("workspace-save","Guardar",true,|s| {
            if let Some(server) = &mut s.server {
                let setup = &mut s.connections;
                setup.registry_error = server.transport.add_workspace(&setup.name.text,&setup.folder.text).err();
                if setup.registry_error.is_none() {
                    setup.adding = false;
                    setup.name = TextEdit::default();
                    setup.folder = TextEdit::default();
                }
            }
        }));
    }
    if let Some(error) = state.connections.registry_error { entries.push(line(error)); }
    rows.push(setting("workspace-registry","Workspaces",entries,
        Some(button("workspace-add",if state.connections.adding { "Cancelar" } else { "Agregar" },false,|s| {
            s.connections.adding = !s.connections.adding;
            s.connections.registry_error = None;
        }))));
    connection_rows(state, transport, &mut rows);
    let mut content = col().w_full().gap(12.0).child(list("connection", rows));
    if !has_publication(transport)
        && let Some(draft) = &state.connections.draft
    {
        content = content.child(match &state.connections.review {
            Some(config) => confirm_publication(config, draft),
            None => draft_form(draft, state.connections.feedback),
        });
    }
    content
}

#[cfg(test)]
mod tests {
    mod banner;
    use super::*;

    fn connection() -> (State, Transport) {
        let state = State {
            pane: crate::Pane::Connection,
            server: None,
            rows: Err("Sin servicio"),
            show_archived: false,
            connections: Setup::default(),
            transport_wake: 0.0,
            login: None,
            tray: None,
            update: Default::default(),
        };
        let root = std::env::temp_dir().join(format!("scheduler-{}", getrandom::u64().unwrap()));
        let mut transport = Transport::new(root, 0, 0, String::new());
        transport.mode = "open";
        (state, transport)
    }

    pub(crate) fn banner_message(health: &crate::health::Health) -> Option<String> {
        super::banner(health).and_then(|el| labels(&el).into_iter().next())
    }

    fn labels(el: &El) -> Vec<String> {
        let mut result = Vec::new();
        if let Some(text) = &el.text {
            result.push(text.content.to_string());
        }
        result.extend(el.children.iter().flat_map(labels));
        result
    }

    #[test]
    fn diagnostics_tracks_download_and_http_failure() {
        use rune_update::machine::View;
        let (mut state, transport) = connection();
        for (view, expected) in [
            (View::Disabled, "Actualizaciones desactivadas"),
            (View::UpToDate, "Al día"),
            (View::Downloading("2.0.0".into()), "Descargando v2.0.0…"),
            (View::Ready("2.0.0".into()), "Lista para instalar: v2.0.0"),
            (View::Error("archive download failed with HTTP status 503".into()),
                "Falló la descarga: el servidor respondió con HTTP 503."),
        ] {
            state.update.view = view;
            assert!(labels(&diagnostics(&state, Some(&transport))).iter().any(|s| s == expected), "{expected}");
        }
    }

    #[test]
    fn diagnostics_explains_rollback_even_after_another_check() {
        use rune_update::{machine::View, store::{ApplyFailureKind, FailedApply}};
        let (mut state, transport) = connection();
        state.update.checked = Some(std::time::SystemTime::UNIX_EPOCH);
        state.update.view = View::UpToDate;
        state.update.failure = Some(FailedApply { version: "1.0.3".into(), digest: None,
            count: 1, kind: ApplyFailureKind::ReplacementCrashed });
        let text = labels(&diagnostics(&state, Some(&transport)));
        assert!(text.contains(&"Última comprobación: 1970-01-01 00:00 UTC".into()));
        assert!(text.contains(&"La versión v1.0.3 no arrancó. Se restauró la versión anterior.".into()));
        assert!(!text.contains(&"Al día".into()));
    }

    #[test]
    fn failed_refresh_keeps_the_staged_offer_in_diagnostics() {
        let (mut state, mut transport) = connection();
        transport.receive("connected");
        state.update.view = rune_update::machine::View::Ready("1.0.1".into());
        for reason in ["signature verification failed", "checksum mismatch"] {
            state.update.refresh_error = Some(reason.into());
            let text = labels(&diagnostics(&state, Some(&transport)));
            assert!(text.contains(&"Lista para instalar: v1.0.1".into()));
            assert!(text.iter().any(|line| line.starts_with("Falló la verificación:")), "{text:?}");
            assert!(state.connection_banner(&transport).is_none());
        }
        state.update.refresh_error = None;
        assert!(!labels(&diagnostics(&state, Some(&transport))).iter().any(|line| line.starts_with("Falló")));
    }

    #[test]
    fn update_failure_stays_in_diagnostics() {
        use rune_update::machine::View;
        let (mut state, mut transport) = connection();
        transport.receive("connected");
        state.update.view = View::Error("checksum mismatch".into());
        let text = labels(&diagnostics(&state, Some(&transport)));
        assert!(text.contains(&format!("Versión instalada: v{}", env!("CARGO_PKG_VERSION"))));
        assert!(text.contains(&"Falló la verificación: el archivo no coincide con la descarga esperada.".into()));
        assert!(state.connection_banner(&transport).is_none());
    }

    #[test]
    fn consent_and_secure_publication_offer_all_levels() {
        let (state, _) = connection();
        let draft = Draft { route: Route::Secure, ..Draft::default() };
        for view in [pending_consent(&state,"code"),draft_form(&draft,None)] {
            let text = labels(&view);
            assert!(text.iter().any(|s| s == "● Read-only"));
            assert!(text.iter().any(|s| s == "● No caduca"));
            assert!(text.iter().any(|s| s == "Vencimiento · No caduca"));
            for level in ["Read-only","Supervised","Auto-accept edits","Auto","Full access","No caduca","30 días sin uso"] {
                assert!(text.iter().any(|s| s.trim_start_matches("● ") == level), "{level}");
            }
        }
    }

    #[test]
    fn changed_choices_move_both_selection_markers() {
        let text = labels(&levels(4, false, true));
        assert_eq!(text.iter().filter(|s| s.starts_with("● ")).map(String::as_str).collect::<Vec<_>>(),
                   ["● Full access", "● 30 días sin uso"]);
    }

    #[test]
    fn expired_secure_requires_new_authorization() {
        let (state,mut transport) = connection();
        transport.mode = "secure";
        transport.receive("authorized");
        transport.receive("revoked");
        transport.receive("accepted");
        let mut rows = Vec::new();
        connection_rows(&state,&transport,&mut rows);
        let text: Vec<_> = rows.iter().flat_map(labels).collect();
        assert!(text.contains(&"No autorizado".into()));
        assert!(!text.contains(&"Bearer MCP".into()));
    }

    #[test]
    fn expiry_follows_the_committed_grant() {
        let (mut state,mut transport) = connection();
        transport.authorized = true;
        for (expiry,expected) in [(Value::Null,"No caduca"),(json!("2027-01-19 12:00 UTC"),"30 días sin uso · Vence el 2027-01-19 12:00 UTC")] {
            state.rows = Ok(serde_json::from_value(json!({"sessions":[],"access":{
                "revoked":false,"runtimeModeCeiling":"auto","harnesses":[],"expiresAt":expiry
            }})).unwrap());
            assert!(labels(&dot(&state,&transport)).contains(&expected.into()));
        }
        transport.receive("revoked");
        assert_eq!(labels(&dot(&state,&transport)), ["Dot","No autorizado","Abrir ChatGPT"]);
    }

    #[test]
    fn pending_request_keeps_existing_grant_revocable() {
        let (state, mut transport) = connection();
        transport.authorized = true;
        transport.consent = Some("request".into());
        let mut rows = Vec::new();
        connection_rows(&state, &transport, &mut rows);
        let labels: Vec<_> = rows.iter().flat_map(labels).collect();
        assert!(labels.windows(2).any(|pair| pair == ["Dot", "Solicitud pendiente"]));
        assert!(labels.contains(&"Revocar acceso".into()));
        for moved in ["Lectura MCP", "Suscripción", "Suscripción de finalización", "Entrega de eventos"] {
            assert!(!labels.iter().any(|label| label == moved), "{moved}");
        }
        for hidden in ["Autorizado", "No autorizado", "Abrir ChatGPT", "Cancelar conexión"] {
            assert!(!labels.iter().any(|label| label == hidden), "{hidden}");
        }
    }

    #[test]
    fn only_unrequested_authorization_offers_chatgpt() {
        let (state, mut transport) = connection();
        assert_eq!(labels(&dot(&state, &transport)), ["Dot", "No autorizado", "Abrir ChatGPT"]);
        transport.consent = Some("request".into());
        assert_eq!(labels(&dot(&state, &transport)), ["Dot", "Solicitud pendiente"]);
        transport.consent = None;
        transport.authorized = true;
        assert_eq!(labels(&dot(&state, &transport)), ["Dot", "Autorizado"]);
    }

    #[test]
    fn brief_open_outage_shows_reconnecting_without_failure() {
        let (state, mut transport) = connection();
        transport.receive("connected");
        for event in ["disconnected", "reconnecting"] {
            transport.receive(event);
            let row = labels(&route(&state, &transport));
            assert!(row.contains(&"Túnel · Reconectando".into()), "{row:?}");
            assert!(!row.contains(&"La comprobación de la ruta falló".into()));
            let stages = labels(&diagnostics(&state, Some(&transport)));
            assert!(stages.windows(2).any(|pair| pair == ["Túnel", "Reconectando"]));
            assert!(!stages.contains(&"Primer fallo".into()));
            assert!(banner(&transport.health).is_none());
        }
        transport.receive("connected");
        assert!(labels(&route(&state, &transport)).contains(&"Túnel · Enlazado".into()));
    }

    #[test]
    fn failed_route_has_no_manual_retry() {
        let (state, mut transport) = connection();
        for (event, failed) in [
            ("verified", false), ("tls_failed", true), ("authorized", true),
            ("read_verified", true), ("revoked", true), ("accepted", true),
            ("verified", false), ("disconnected", false), ("connected", false),
        ] {
            transport.receive(event);
            let row = labels(&route(&state, &transport));
            assert!(!row.contains(&"Reintentar ruta".into()), "{event}");
            assert_eq!(row.contains(&"La comprobación de la ruta falló".into()), failed, "{event}");
            assert!(!row.contains(&"Conectar Dot".into()));
        }
    }

    #[test]
    fn mcp_copy_before_and_after_authorization() {
        let (mut state, mut transport) = connection();
        let url = "https://scheduler.example/mcp";
        transport.resource = Some(url.into());
        transport.destination = Some("http://127.0.0.1:49211/mcp".into());
        for authorized in [false, true] {
            transport.authorized = authorized;
            for (mode, title) in [("open", "URL MCP"), ("https", "URL MCP"), ("secure", "Bearer MCP")] {
                transport.mode = mode;
                let mut rows = Vec::new();
                connection_rows(&state, &transport, &mut rows);
                let row = rows.iter().find(|row| labels(row)[0] == title).unwrap();
                let button = row.children.last().unwrap();
                assert_eq!(labels(button), ["Copiar"]);
                assert!(button.handlers.on_press.is_some());
                if mode != "secure" {
                    assert_eq!(labels(row), [title, url, "Copiar"]);
                    let mut tx = Tx::default();
                    let press = button.handlers.on_press.as_ref().unwrap();
                    press(rune_el::states::States::one(&mut state), &mut tx);
                    let write = tx.take_cold(|cold| &mut cold.copy).unwrap();
                    assert_eq!(write.content().text(), url);
                }
                assert_eq!(rows.iter().any(|row| labels(row)[0] == "Destino MCP local"), !authorized);
            }
        }
    }

    #[test]
    fn diagnostics_marks_only_the_first_failed_stage() {
        let (state, mut transport) = connection();
        transport.mode = "https";
        transport.receive("unreachable");
        transport.receive("denied");
        let text = labels(&diagnostics(&state, Some(&transport)));
        assert!(text.windows(9).any(|rows| rows == ["Servicio local", "Pendiente", "Túnel", "Sin comprobar",
            "Ruta (HTTPS)", "Falló la comprobación HTTPS del túnel propio.", "Primer fallo", "Dot", "Falló"]), "{text:?}");
        assert!(labels(&diagnostics(&state, None)).windows(2).any(|pair| pair == ["Servicio local", "Primer fallo"]));
    }

    #[test]
    fn diagnostics_reopens_without_activity_even_with_a_receipt() {
        let (mut state, mut transport) = connection();
        transport.receive("authorized");
        state.rows = Ok(serde_json::from_value(json!({"sessions":[],"delivery":"callback_accepted",
            "confirmed_event":"previous", "receipt":{"session_id":"s1","turn_id":"t2","event_id":"new"}})).unwrap());
        let text = labels(&diagnostics(&state, Some(&transport)));
        let idle = "Sin actividad desde que abriste la app";
        assert!(text.windows(4).any(|rows| rows == ["Lectura MCP", idle, "Suscripción de finalización", idle]));
        assert!(!text.iter().any(|label| label.contains("fallo") || label.contains("Falló")));
        for expected in ["Último callback aceptado", "Último aviso confirmado en Dot · previous",
            "Sesión · s1", "Turno · t2", "Evento · new"] {
            assert!(text.iter().any(|line| line == expected), "{expected}");
        }
    }

    #[test]
    fn diagnostics_reopens_with_last_dot_activity() {
        let (mut state, transport) = connection();
        state.rows = Ok(serde_json::from_value(json!({
            "sessions":[], "last_read_at":"2026-08-01T14:32:05+00:00",
            "last_subscription_at":"2026-07-30T03:21:09Z"
        })).unwrap());
        let text = labels(&diagnostics(&state, Some(&transport)));
        assert!(text.windows(4).any(|rows| rows == ["Lectura MCP", "Última lectura: 2026-08-01 14:32 UTC",
            "Suscripción de finalización", "Última suscripción: 2026-07-30 03:21 UTC"]), "{text:?}");
    }

    #[test]
    fn diagnostics_shows_live_open_tunnel_and_dot_activity() {
        let (state, mut transport) = connection();
        for event in ["connected", "read_verified", "subscribed"] { transport.receive(event); }
        let text = labels(&diagnostics(&state, Some(&transport)));
        for expected in [["Túnel", "Operativo"], ["Dot", "Operativo"], ["Lectura MCP", "Comprobada"],
            ["Suscripción de finalización", "Última suscripción aceptada"], ["Comprobar ahora", "OpenTunnel informa de su estado automáticamente."]] {
            assert!(text.windows(2).any(|pair| pair == expected), "{expected:?}");
        }
        let view = diagnostics(&state, Some(&transport));
        assert!(view.children[0].children[1].cold.a11y.disabled);
        transport.receive("reconnecting");
        assert!(labels(&diagnostics(&state, Some(&transport))).windows(2).any(|pair| pair == ["Túnel", "Reconectando"]));
    }

    #[test]
    fn diagnostics_distinguishes_authorization_from_reading() {
        let (state, mut transport) = connection();
        transport.receive("authorized");
        assert!(labels(&diagnostics(&state, Some(&transport))).windows(2)
            .any(|pair| pair == ["Dot", "Autorizado · lectura pendiente"]));
        transport.receive("core_rejected");
        let text = labels(&diagnostics(&state, Some(&transport)));
        assert!(text.windows(2).any(|pair| pair == ["Lectura MCP", "Solicitud rechazada por el Scheduler"]));
    }
}
