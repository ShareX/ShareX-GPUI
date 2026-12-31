//! Linux Wayland global hotkeys via `org.freedesktop.portal.GlobalShortcuts` (`ashpd`), plus
//! dynamic Hyprland binding synchronization over Hyprland's IPC socket when `xdg-desktop-portal-hyprland`
//! leaves `trigger_description` empty (R002 §3.3, #15).

use super::hotkeys_protocol::{
    HyprBind, HyprGlobalShortcut, HyprKeyState, PortalEvent, PortalShortcut, classify_hypr_key,
    find_portal_target_name, hypr_keyword_bind_request, hypr_keyword_unbind_request, hypr_lua_bind_request,
    hypr_lua_chord, hypr_lua_unbind_request, hypr_modmask, hypr_mods_string, parse_hypr_binds,
    parse_hypr_globalshortcuts, sanitize_hypr_description, xkb_keysym,
};
use ashpd::desktop::global_shortcuts::{
    Activated, BindShortcutsOptions, GlobalShortcuts, NewShortcut, Shortcut, ShortcutsChanged,
};
use ashpd::desktop::{CreateSessionOptions, Session};
use futures_lite::StreamExt;
use std::collections::HashMap;
use std::fs::{File, TryLockError};
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// Candidate `.desktop` application IDs registered with `org.freedesktop.host.portal.Registry`
/// when running unsandboxed. `xdg-desktop-portal` 1.22+ requires an app ID matching an installed
/// `<id>.desktop` file before `GlobalShortcuts.CreateSession` is allowed.
const PORTAL_APP_ID_CANDIDATES: &[&str] = &["com.getsharex.ShareX", "sharex-rust", "sharex", "ShareX"];

enum Command {
    Sync(Vec<PortalShortcut>),
    UnregisterAll,
    Shutdown(std::sync::mpsc::SyncSender<()>),
}

/// Handle to the background Wayland `GlobalShortcuts` portal thread.
pub struct PortalHandle {
    cmd_tx: async_channel::Sender<Command>,
    stopped: Arc<AtomicBool>,
}

impl PortalHandle {
    /// Spawns the background portal worker thread and returns its command handle and event receiver.
    pub fn start() -> Option<(Self, async_channel::Receiver<PortalEvent>)> {
        let (cmd_tx, cmd_rx) = async_channel::bounded::<Command>(32);
        let (evt_tx, evt_rx) = async_channel::bounded::<PortalEvent>(64);
        let stopped = Arc::new(AtomicBool::new(false));
        let thread_stopped = stopped.clone();
        let spawned = std::thread::Builder::new()
            .name("sharex-portal-hotkeys".into())
            .spawn(move || futures_lite::future::block_on(run_worker(cmd_rx, evt_tx, thread_stopped)));
        if let Err(e) = spawned {
            log::warn!("cannot start Wayland global hotkey worker: {e}");
            return None;
        }
        Some((Self { cmd_tx, stopped }, evt_rx))
    }

    pub fn sync(&self, shortcuts: Vec<PortalShortcut>) {
        if !self.stopped.load(Ordering::Relaxed) {
            let _ = self.cmd_tx.try_send(Command::Sync(shortcuts));
        }
    }

    pub fn unregister_all(&self) {
        if !self.stopped.load(Ordering::Relaxed) {
            let _ = self.cmd_tx.try_send(Command::UnregisterAll);
        }
    }

    /// Unregisters all shortcuts and Hyprland bindings synchronously before process exit.
    pub fn shutdown(&self) {
        if self.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        let (ack_tx, ack_rx) = std::sync::mpsc::sync_channel(1);
        if self.cmd_tx.try_send(Command::Shutdown(ack_tx)).is_ok() {
            let _ = ack_rx.recv_timeout(Duration::from_millis(500));
        }
    }
}

impl Drop for PortalHandle {
    fn drop(&mut self) {
        self.shutdown();
    }
}

enum LoopEvent {
    Cmd(Option<Command>),
    Activated(Option<Activated>),
    Changed(Option<ShortcutsChanged>),
    HyprReload,
}

async fn register_portal_app_id(conn: &ashpd::zbus::Connection) -> Option<String> {
    if ashpd::is_sandboxed() {
        return None;
    }
    let proxy = ashpd::zbus::Proxy::new(
        conn,
        "org.freedesktop.portal.Desktop",
        "/org/freedesktop/portal/desktop",
        "org.freedesktop.host.portal.Registry",
    )
    .await
    .ok()?;
    let empty: HashMap<&str, ashpd::zbus::Variant<'_>> = HashMap::new();
    for &candidate in PORTAL_APP_ID_CANDIDATES {
        match proxy.call::<_, _, ()>("Register", &(candidate, &empty)).await {
            Ok(()) => {
                log::info!("registered portal host app id {candidate}");
                return Some(candidate.to_string());
            }
            Err(e) => {
                log::debug!("portal host registry registration skipped ({candidate}): {e}");
            }
        }
    }
    log::warn!(
        "no installed desktop entry matched {:?}; Wayland GlobalShortcuts may require an installed .desktop file",
        PORTAL_APP_ID_CANDIDATES
    );
    None
}

async fn run_worker(
    cmd_rx: async_channel::Receiver<Command>,
    evt_tx: async_channel::Sender<PortalEvent>,
    stopped: Arc<AtomicBool>,
) {
    let conn = match ashpd::zbus::Connection::session().await {
        Ok(c) => c,
        Err(e) => {
            log::info!("D-Bus session bus is unavailable for GlobalShortcuts: {e}");
            let _ = evt_tx.send(PortalEvent::Unavailable(e.to_string())).await;
            return;
        }
    };
    let registered_app_id = register_portal_app_id(&conn).await;

    let portal = match GlobalShortcuts::with_connection(conn).await {
        Ok(p) => p,
        Err(e) => {
            log::info!("Wayland GlobalShortcuts portal is unavailable: {e}");
            let _ = evt_tx.send(PortalEvent::Unavailable(e.to_string())).await;
            return;
        }
    };
    log::info!("Wayland GlobalShortcuts portal connected (v{})", portal.version());

    let activated_stream = match portal.receive_activated().await {
        Ok(s) => Some(s),
        Err(e) => {
            log::warn!("cannot subscribe to GlobalShortcuts Activated signal: {e}");
            None
        }
    };
    let changed_stream = match portal.receive_shortcuts_changed().await {
        Ok(s) => Some(s),
        Err(e) => {
            log::debug!("cannot subscribe to GlobalShortcuts ShortcutsChanged signal: {e}");
            None
        }
    };

    let mut hypr = HyprIpc::detect();
    let reload_rx = hypr.as_ref().and_then(|h| h.spawn_reload_watcher(stopped.clone()));

    let mut activated_pin = activated_stream.map(Box::pin);
    let mut changed_pin = changed_stream.map(Box::pin);

    let mut session: Option<Session<GlobalShortcuts>> = None;
    let mut current_specs: Vec<PortalShortcut> = Vec::new();
    // Those of `current_specs` that no other running copy holds: the only ones this one registers or binds.
    let mut own_specs: Vec<PortalShortcut> = Vec::new();
    let mut portal_bound_triggers: HashMap<String, String> = HashMap::new();
    // The shortcuts last reported as bound.
    let mut registered: Vec<String> = Vec::new();

    loop {
        let event = {
            let cmd_fut = async { LoopEvent::Cmd(cmd_rx.recv().await.ok()) };
            let act_fut = async {
                match activated_pin.as_mut() {
                    Some(stream) => LoopEvent::Activated(stream.next().await),
                    None => std::future::pending().await,
                }
            };
            let chg_fut = async {
                match changed_pin.as_mut() {
                    Some(stream) => LoopEvent::Changed(stream.next().await),
                    None => std::future::pending().await,
                }
            };
            let rel_fut = async {
                match &reload_rx {
                    Some(rx) => match rx.recv().await {
                        Ok(()) => LoopEvent::HyprReload,
                        Err(_) => std::future::pending().await,
                    },
                    None => std::future::pending().await,
                }
            };
            futures_lite::future::race(
                futures_lite::future::race(cmd_fut, act_fut),
                futures_lite::future::race(chg_fut, rel_fut),
            )
            .await
        };

        match event {
            LoopEvent::Cmd(None) => {
                cleanup(&mut session, hypr.as_mut()).await;
                return;
            }
            LoopEvent::Cmd(Some(first_cmd)) => {
                // Coalesce burst updates (for example, rapid edits) so we only rebind once.
                let mut cmd = first_cmd;
                while let Ok(next) = cmd_rx.try_recv() {
                    if let Command::Shutdown(ack) = cmd {
                        cleanup(&mut session, hypr.as_mut()).await;
                        let _ = ack.try_send(());
                        return;
                    }
                    cmd = next;
                }
                match cmd {
                    Command::Shutdown(ack) => {
                        cleanup(&mut session, hypr.as_mut()).await;
                        let _ = ack.try_send(());
                        return;
                    }
                    Command::UnregisterAll => {
                        cleanup(&mut session, hypr.as_mut()).await;
                        current_specs.clear();
                        own_specs.clear();
                        portal_bound_triggers.clear();
                        registered.clear();
                        let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: Vec::new() }).await;
                    }
                    Command::Sync(specs) => {
                        if specs == current_specs && (session.is_some() || specs.is_empty()) {
                            // Told again, as an unregistering merged into this command made the app forget it.
                            let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: registered.clone() }).await;
                            continue;
                        }
                        cleanup(&mut session, hypr.as_mut()).await;
                        current_specs = specs;
                        portal_bound_triggers.clear();
                        registered.clear();
                        own_specs = match hypr.as_mut() {
                            Some(h) => h.claim(&current_specs, registered_app_id.as_deref()),
                            None => current_specs.clone(),
                        };

                        if own_specs.is_empty() {
                            let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: Vec::new() }).await;
                            continue;
                        }

                        match bind_portal_session(&portal, &own_specs).await {
                            Ok((new_session, bound)) => {
                                session = Some(new_session);
                                for s in bound {
                                    portal_bound_triggers.insert(s.id().to_string(), s.trigger_description().to_string());
                                }
                                registered = sync_registered_state(
                                    &own_specs,
                                    &portal_bound_triggers,
                                    hypr.as_mut(),
                                    registered_app_id.as_deref(),
                                );
                                let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: registered.clone() }).await;
                            }
                            Err(e) => {
                                log::warn!("Wayland GlobalShortcuts binding failed: {e}");
                                let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: Vec::new() }).await;
                            }
                        }
                    }
                }
            }
            LoopEvent::Activated(Some(act)) => {
                let id = act.shortcut_id().to_string();
                if own_specs.iter().any(|s| s.id == id) {
                    let _ = evt_tx.send(PortalEvent::Activated { id }).await;
                }
            }
            LoopEvent::Activated(None) => {
                activated_pin = None;
            }
            LoopEvent::Changed(Some(changed)) => {
                for s in changed.shortcuts() {
                    portal_bound_triggers.insert(s.id().to_string(), s.trigger_description().to_string());
                }
                registered = sync_registered_state(
                    &own_specs,
                    &portal_bound_triggers,
                    hypr.as_mut(),
                    registered_app_id.as_deref(),
                );
                let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: registered.clone() }).await;
            }
            LoopEvent::Changed(None) => {
                changed_pin = None;
            }
            LoopEvent::HyprReload => {
                if !own_specs.is_empty() {
                    // Hyprland config reload dropped dynamic `keyword bindd` entries; clear our
                    // tracked list and re-apply any chords that remain free.
                    if let Some(h) = hypr.as_mut() {
                        h.clear_tracked();
                    }
                    registered = sync_registered_state(
                        &own_specs,
                        &portal_bound_triggers,
                        hypr.as_mut(),
                        registered_app_id.as_deref(),
                    );
                    let _ = evt_tx.send(PortalEvent::StatusUpdated { registered: registered.clone() }).await;
                }
            }
        }
    }
}

async fn cleanup(session: &mut Option<Session<GlobalShortcuts>>, hypr: Option<&mut HyprIpc>) {
    if let Some(h) = hypr {
        h.unbind_all();
    }
    if let Some(old) = session.take() {
        let _ = old.close().await;
    }
}

async fn bind_portal_session(
    portal: &GlobalShortcuts,
    specs: &[PortalShortcut],
) -> ashpd::Result<(Session<GlobalShortcuts>, Vec<Shortcut>)> {
    let session = portal.create_session(CreateSessionOptions::default()).await?;
    let new_shortcuts: Vec<NewShortcut> = specs
        .iter()
        .map(|s| NewShortcut::new(s.id.clone(), s.description.clone()).preferred_trigger(s.preferred_trigger.as_str()))
        .collect();
    let request = portal.bind_shortcuts(&session, &new_shortcuts, None, BindShortcutsOptions::default()).await?;
    let response = request.response()?;
    Ok((session, response.shortcuts().to_vec()))
}

/// Computes which hotkeys are actively bound, syncing live Hyprland bindings for any shortcuts
/// whose portal implementation does not auto-bind `preferred_trigger` (such as
/// `xdg-desktop-portal-hyprland`).
fn sync_registered_state(
    specs: &[PortalShortcut],
    portal_bound_triggers: &HashMap<String, String>,
    mut hypr: Option<&mut HyprIpc>,
    registered_app_id: Option<&str>,
) -> Vec<String> {
    let mut registered = Vec::new();
    let needs_hypr_sync = specs.iter().any(|s| {
        portal_bound_triggers.get(&s.id).is_none_or(|t| t.trim().is_empty())
    });

    let (hypr_binds, mut hypr_globals) = if needs_hypr_sync {
        if let Some(h) = hypr.as_deref() {
            (h.query_binds(), h.query_globalshortcuts_for(specs, registered_app_id))
        } else {
            (Vec::new(), Vec::new())
        }
    } else {
        (Vec::new(), Vec::new())
    };
    let mut known_binds = hypr_binds;
    // The chords this pass has bound or found bound: the first shortcut on a chord keeps it (#1599).
    let mut held: Vec<(u32, &str)> = Vec::new();

    for spec in specs {
        let portal_trigger = portal_bound_triggers.get(&spec.id).map(|s| s.trim()).unwrap_or("");
        if !portal_trigger.is_empty() {
            registered.push(spec.id.clone());
            continue;
        }
        let Some(h) = hypr.as_deref_mut() else {
            continue;
        };
        let Some(key) = xkb_keysym(spec.info.hotkey.key_code()) else {
            continue;
        };
        let target = match find_portal_target_name(&hypr_globals, &spec.id, registered_app_id) {
            Some(t) => t,
            None => {
                hypr_globals = h.query_globalshortcuts();
                let Some(t) = find_portal_target_name(&hypr_globals, &spec.id, registered_app_id) else {
                    log::debug!("Hyprland global shortcut {} not visible in globalshortcuts list yet", spec.id);
                    continue;
                };
                t
            }
        };
        let modmask = hypr_modmask(&spec.info);
        // Before `classify_hypr_key`, which takes an earlier shortcut with the same description for a leftover.
        if held.contains(&(modmask, key)) {
            log::warn!("hotkey {} ({}) could not be registered: an earlier hotkey has its keys", spec.info.display(), spec.id);
            continue;
        }
        let desc = sanitize_hypr_description(&spec.description);
        let mut state = classify_hypr_key(&known_binds, modmask, key, &target, &desc);
        if state == HyprKeyState::LeftBehind {
            let chord = hypr_lua_chord(&spec.info).unwrap_or_else(|| key.to_string());
            h.remove_left_behind(&hypr_mods_string(&spec.info), key, &chord);
            known_binds.retain(|b| !(b.modmask == modmask && b.key.eq_ignore_ascii_case(key)));
            state = HyprKeyState::Free;
        }
        match state {
            // Replaced above.
            HyprKeyState::LeftBehind => {}
            HyprKeyState::AlreadyBoundToUs => {
                registered.push(spec.id.clone());
                held.push((modmask, key));
            }
            HyprKeyState::TakenByOther => {
                log::warn!(
                    "hotkey {} ({}) could not be registered: already bound in Hyprland",
                    spec.info.display(),
                    spec.id
                );
            }
            HyprKeyState::Free => {
                let mods = hypr_mods_string(&spec.info);
                let chord = hypr_lua_chord(&spec.info).unwrap_or_else(|| key.to_string());
                if h.bind_global(&mods, key, &chord, &desc, &target) {
                    known_binds.push(HyprBind {
                        modmask,
                        key: key.to_string(),
                        dispatcher: "global".to_string(),
                        arg: target,
                        description: desc,
                    });
                    registered.push(spec.id.clone());
                    held.push((modmask, key));
                }
            }
        }
    }
    registered
}

/// How an owned live binding was installed in Hyprland, so `unbind_all` removes it with the same API.
enum OwnedHyprBind {
    Keyword { mods: String, key: String },
    Lua { chord: String },
}

/// Live Hyprland IPC client (`$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket.sock`),
/// used only when running unsandboxed under Hyprland to map ShareX's configured chords onto its
/// `GlobalShortcuts` portal targets without requiring manual `bindings.lua` / `hyprland.conf` edits.
struct HyprIpc {
    cmd_socket: PathBuf,
    event_socket: PathBuf,
    /// Bindings dynamically installed by this ShareX process and safe to unbind.
    owned_binds: Vec<OwnedHyprBind>,
    /// Where running copies of ShareX say which shortcuts and chords are theirs.
    claim_dir: PathBuf,
    /// The locked files of this copy's claims, by name. The system unlocks them when the process ends, also when it
    /// crashes, so what an earlier ShareX left behind is free again.
    claims: HashMap<String, File>,
}

impl HyprIpc {
    fn detect() -> Option<Self> {
        if ashpd::is_sandboxed() {
            return None;
        }
        let sig = std::env::var("HYPRLAND_INSTANCE_SIGNATURE").ok()?;
        let runtime = std::env::var("XDG_RUNTIME_DIR").ok()?;
        if sig.trim().is_empty() || runtime.trim().is_empty() {
            return None;
        }
        let dir = PathBuf::from(runtime).join("hypr").join(sig);
        let cmd_socket = dir.join(".socket.sock");
        let event_socket = dir.join(".socket2.sock");
        if !cmd_socket.exists() {
            return None;
        }
        let claim_dir = dir.join("sharex-hotkeys");
        Some(Self { cmd_socket, event_socket, owned_binds: Vec::new(), claim_dir, claims: HashMap::new() })
    }

    /// The shortcuts of `specs` that are free for this copy, claiming them until the process ends or a later call
    /// leaves them out. One that another running copy holds, by its portal name or by its keys, is left out:
    /// registering it would take the other copy's key presses, and closing would leave that copy without them.
    fn claim(&mut self, specs: &[PortalShortcut], app_id: Option<&str>) -> Vec<PortalShortcut> {
        let names = |spec: &PortalShortcut| {
            let mut names = vec![format!("{}.{}", app_id.unwrap_or_default(), spec.id)];
            if let Some(key) = xkb_keysym(spec.info.hotkey.key_code()) {
                names.push(format!("keys.{}.{}", hypr_modmask(&spec.info), key.to_ascii_lowercase()));
            }
            names
        };
        let wanted: Vec<String> = specs.iter().flat_map(&names).collect();
        self.claims.retain(|name, _| wanted.contains(name));
        let mut own = Vec::new();
        for spec in specs {
            let mut taken = Vec::new();
            let free = names(spec).into_iter().all(|name| {
                if self.claims.contains_key(&name) {
                    return true;
                }
                match lock_claim(&self.claim_dir, &name) {
                    Ok(Some(file)) => {
                        self.claims.insert(name.clone(), file);
                        taken.push(name);
                        true
                    }
                    Ok(None) => false,
                    // Without the file there is nothing to go by; the shortcuts still work for a single copy.
                    Err(e) => {
                        log::warn!("cannot claim the hotkey {name}: {e}");
                        true
                    }
                }
            });
            if free {
                own.push(spec.clone());
            } else {
                for name in taken {
                    self.claims.remove(&name);
                }
                log::warn!(
                    "hotkey {} ({}) could not be registered: another running ShareX has it",
                    spec.info.display(),
                    spec.id
                );
            }
        }
        own
    }

    fn send(&self, request: &str) -> Option<String> {
        let mut stream = UnixStream::connect(&self.cmd_socket).ok()?;
        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
        let _ = stream.set_write_timeout(Some(Duration::from_millis(500)));
        stream.write_all(request.as_bytes()).ok()?;
        let mut out = String::new();
        stream.read_to_string(&mut out).ok()?;
        Some(out)
    }

    fn query_binds(&self) -> Vec<HyprBind> {
        self.send("j/binds").map(|j| parse_hypr_binds(&j)).unwrap_or_default()
    }

    fn query_globalshortcuts(&self) -> Vec<HyprGlobalShortcut> {
        self.send("j/globalshortcuts").map(|j| parse_hypr_globalshortcuts(&j)).unwrap_or_default()
    }

    /// Queries `j/globalshortcuts`, retrying briefly if `xdg-desktop-portal-hyprland` is still
    /// flushing newly bound shortcuts to the compositor.
    fn query_globalshortcuts_for(&self, specs: &[PortalShortcut], app_id: Option<&str>) -> Vec<HyprGlobalShortcut> {
        for attempt in 0..5 {
            let list = self.query_globalshortcuts();
            if specs.iter().all(|s| find_portal_target_name(&list, &s.id, app_id).is_some()) {
                return list;
            }
            if attempt + 1 < 5 {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        self.query_globalshortcuts()
    }

    fn bind_global(&mut self, mods: &str, key: &str, chord: &str, description: &str, target: &str) -> bool {
        let kw_req = hypr_keyword_bind_request(mods, key, description, target);
        if let Some(reply) = self.send(&kw_req)
            && reply.trim() == "ok"
        {
            self.owned_binds.push(OwnedHyprBind::Keyword { mods: mods.to_string(), key: key.to_string() });
            log::info!("bound Hyprland shortcut {mods} + {key} -> global,{target}");
            return true;
        }
        let lua_req = hypr_lua_bind_request(chord, description, target);
        match self.send(&lua_req) {
            Some(reply) if reply.trim() == "ok" => {
                self.owned_binds.push(OwnedHyprBind::Lua { chord: chord.to_string() });
                log::info!("bound Hyprland shortcut {chord} -> global,{target}");
                true
            }
            Some(reply) => {
                log::warn!("Hyprland bind failed for {chord}: {}", reply.trim());
                false
            }
            None => false,
        }
    }

    /// Unbinds what an earlier ShareX left on a chord, with whichever API the configuration accepts.
    fn remove_left_behind(&mut self, mods: &str, key: &str, chord: &str) {
        log::info!("removing a Hyprland shortcut an earlier ShareX left on {chord}");
        let keyword = self.send(&hypr_keyword_unbind_request(mods, key));
        if keyword.is_none_or(|r| r.trim() != "ok") {
            let _ = self.send(&hypr_lua_unbind_request(chord));
        }
        self.owned_binds.retain(|b| match b {
            OwnedHyprBind::Keyword { mods: m, key: k } => !(m == mods && k == key),
            OwnedHyprBind::Lua { chord: c } => c != chord,
        });
    }

    fn unbind_all(&mut self) {
        for owned in std::mem::take(&mut self.owned_binds) {
            let req = match &owned {
                OwnedHyprBind::Keyword { mods, key } => hypr_keyword_unbind_request(mods, key),
                OwnedHyprBind::Lua { chord } => hypr_lua_unbind_request(chord),
            };
            if let Some(reply) = self.send(&req)
                && reply.trim() != "ok"
            {
                log::debug!("Hyprland unbind ({req}): {}", reply.trim());
            }
        }
    }

    fn clear_tracked(&mut self) {
        self.owned_binds.clear();
    }

    /// Watches Hyprland's `.socket2.sock` for `configreloaded>>` events so ShareX re-applies its
    /// dynamic bindings after `hyprctl reload`.
    fn spawn_reload_watcher(&self, stopped: Arc<AtomicBool>) -> Option<async_channel::Receiver<()>> {
        if !self.event_socket.exists() {
            return None;
        }
        let path = self.event_socket.clone();
        let (tx, rx) = async_channel::bounded::<()>(8);
        std::thread::Builder::new()
            .name("sharex-hypr-events".into())
            .spawn(move || {
                let Ok(stream) = UnixStream::connect(&path) else {
                    return;
                };
                let mut reader = BufReader::new(stream);
                // Bytes, not text: a window title in an event need not be UTF-8.
                let mut line = Vec::new();
                while !stopped.load(Ordering::Relaxed) {
                    line.clear();
                    match reader.read_until(b'\n', &mut line) {
                        Ok(0) | Err(_) => break,
                        Ok(_) => {
                            if line.starts_with(b"configreloaded>>") {
                                let _ = tx.try_send(());
                            }
                        }
                    }
                }
            })
            .ok()?;
        Some(rx)
    }
}

/// Locks the claim file `name` in `dir`, or `None` when another copy of ShareX holds it.
fn lock_claim(dir: &Path, name: &str) -> std::io::Result<Option<File>> {
    std::fs::create_dir_all(dir)?;
    let file = File::options().create(true).truncate(false).write(true).open(dir.join(name))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sharex_core::HotkeyInfo;
    use sharex_core::input_key::InputKey;
    use std::os::unix::net::UnixListener;

    /// Two shortcuts with the same keys and description on a stand-in Hyprland socket: the first binds, the second
    /// neither binds nor removes the first one's binding (#1599).
    #[test]
    fn the_first_of_two_shortcuts_with_the_same_keys_is_the_one_bound() {
        let path = sharex_test_support::temp_path("hypr.sock");
        let listener = UnixListener::bind(&path).expect("stand-in socket");
        let server = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for stream in listener.incoming() {
                let mut stream = stream.expect("connection");
                let mut buffer = [0u8; 1024];
                let length = stream.read(&mut buffer).expect("request");
                let request = String::from_utf8_lossy(&buffer[..length]).into_owned();
                if request == "stop" {
                    break;
                }
                let reply = match request.as_str() {
                    "j/binds" => "[]",
                    "j/globalshortcuts" => r#"[{"name":"app:sharex-A"},{"name":"app:sharex-A-2"}]"#,
                    _ => "ok",
                };
                stream.write_all(reply.as_bytes()).expect("reply");
                requests.push(request);
            }
            requests
        });
        let info = HotkeyInfo { hotkey: InputKey::new(122, true, false, false), win: false };
        let specs: Vec<PortalShortcut> = ["sharex-A", "sharex-A-2"]
            .iter()
            .enumerate()
            .map(|(index, id)| PortalShortcut {
                id: id.to_string(),
                index,
                info,
                description: "Capture region".into(),
                preferred_trigger: "CTRL+F11".into(),
            })
            .collect();
        let mut hypr = HyprIpc {
            cmd_socket: path.clone(),
            event_socket: path.clone(),
            owned_binds: Vec::new(),
            claim_dir: PathBuf::new(),
            claims: HashMap::new(),
        };

        let registered = sync_registered_state(&specs, &HashMap::new(), Some(&mut hypr), Some("app"));

        UnixStream::connect(&path).expect("stop").write_all(b"stop").expect("stop");
        let requests = server.join().expect("server");
        let _ = std::fs::remove_file(&path);
        assert_eq!(registered, ["sharex-A"]);
        assert_eq!(hypr.owned_binds.len(), 1, "{requests:?}");
        assert!(!requests.iter().any(|r| r.contains("unbind")), "{requests:?}");
    }

    /// A second running copy gets neither a shortcut the first one has, by name or by keys, nor, once the first one is
    /// gone (quit or crashed), is it kept from them.
    #[test]
    fn a_second_copy_leaves_the_shortcuts_of_a_running_one_alone() {
        let dir = sharex_test_support::temp_dir("hotkey-claims");
        let copy = || HyprIpc {
            cmd_socket: PathBuf::new(),
            event_socket: PathBuf::new(),
            owned_binds: Vec::new(),
            claim_dir: dir.clone(),
            claims: HashMap::new(),
        };
        let spec = |id: &str, key: i32| PortalShortcut {
            id: id.to_string(),
            index: 0,
            info: HotkeyInfo { hotkey: InputKey::new(key, true, false, false), win: false },
            description: "Capture".into(),
            preferred_trigger: String::new(),
        };
        let ids = |own: Vec<PortalShortcut>| own.into_iter().map(|s| s.id).collect::<Vec<_>>();
        let (mut first, mut second) = (copy(), copy());
        assert_eq!(ids(first.claim(&[spec("sharex-A", 122)], Some("app"))), ["sharex-A"]);
        // The same name on other keys, another name on the same keys, and one that is free.
        let wanted = [spec("sharex-A", 120), spec("sharex-B", 122), spec("sharex-C", 121)];
        assert_eq!(ids(second.claim(&wanted, Some("app"))), ["sharex-C"]);
        // Asking again (a changed or re-enabled hotkey) keeps what each already has.
        assert_eq!(ids(first.claim(&[spec("sharex-A", 122)], Some("app"))), ["sharex-A"]);
        drop(first);
        assert_eq!(ids(second.claim(&wanted, Some("app"))), ["sharex-A", "sharex-B", "sharex-C"]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod live_tests {
    use super::*;
    use sharex_core::HotkeyInfo;
    use sharex_core::input_key::InputKey;

    /// Manual live test on a real Hyprland Wayland desktop
    /// (`cargo test -p sharex-app --lib live_portal_and_hyprland_sync -- --ignored --nocapture`).
    #[test]
    #[ignore = "requires a live Hyprland Wayland session with xdg-desktop-portal-hyprland"]
    fn live_portal_and_hyprland_sync() {
        let hypr = HyprIpc::detect().expect("expected Hyprland IPC socket");
        let (handle, events) = PortalHandle::start().expect("expected portal worker");

        let f12 = HotkeyInfo { hotkey: InputKey::new(123, true, true, true), win: false };
        let f11 = HotkeyInfo { hotkey: InputKey::new(122, true, true, true), win: false };
        let modmask = hypr_modmask(&f12);

        // 1. Register Ctrl+Alt+Shift+F12.
        handle.sync(vec![PortalShortcut {
            id: "sharex-test-live".into(),
            index: 0,
            info: f12,
            description: "Live portal test".into(),
            preferred_trigger: "CTRL+ALT+SHIFT+F12".into(),
        }]);

        let evt = futures_lite::future::block_on(events.recv()).expect("status event 1");
        eprintln!("event 1: {evt:?}");
        assert_eq!(evt, PortalEvent::StatusUpdated { registered: vec!["sharex-test-live".into()] });

        let binds = hypr.query_binds();
        let gs = hypr.query_globalshortcuts();
        let target = find_portal_target_name(&gs, "sharex-test-live", None).expect("registered portal shortcut");
        eprintln!("globalshortcuts matching test: {target}");
        assert!(binds.iter().any(|b| b.modmask == modmask && b.key.eq_ignore_ascii_case("F12") && b.dispatcher.contains("global")));

        // 1b. Dispatch the global shortcut through Hyprland -> verify D-Bus Activated signal arrives.
        let reply = hypr
            .send(&format!("/eval hl.dispatch(hl.dsp.global(\"{}\"))", crate::sys::hotkeys_protocol::lua_escape(&target)))
            .or_else(|| hypr.send(&format!("/dispatch global {target}")))
            .expect("dispatch global");
        assert_eq!(reply.trim(), "ok");
        let act = futures_lite::future::block_on(events.recv()).expect("activated event");
        eprintln!("activated: {act:?}");
        assert_eq!(act, PortalEvent::Activated { id: "sharex-test-live".into() });

        // 2. Rebind to Ctrl+Alt+Shift+F11 -> F12 must be unbound, F11 bound.
        handle.sync(vec![PortalShortcut {
            id: "sharex-test-live".into(),
            index: 0,
            info: f11,
            description: "Live portal test".into(),
            preferred_trigger: "CTRL+ALT+SHIFT+F11".into(),
        }]);

        let evt2 = futures_lite::future::block_on(events.recv()).expect("status event 2");
        eprintln!("event 2: {evt2:?}");
        assert_eq!(evt2, PortalEvent::StatusUpdated { registered: vec!["sharex-test-live".into()] });

        let binds2 = hypr.query_binds();
        assert!(!binds2.iter().any(|b| b.modmask == modmask && b.key.eq_ignore_ascii_case("F12") && b.dispatcher.contains("global")));
        assert!(binds2.iter().any(|b| b.modmask == modmask && b.key.eq_ignore_ascii_case("F11") && b.dispatcher.contains("global")));

        // 3. Shutdown -> F11 must be unbound and shortcut removed.
        handle.shutdown();
        let binds3 = hypr.query_binds();
        assert!(!binds3.iter().any(|b| b.modmask == modmask && b.key.eq_ignore_ascii_case("F11") && b.dispatcher.contains("global")));
    }
}
