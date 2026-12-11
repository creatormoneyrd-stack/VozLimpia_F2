#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod audio;
mod cable;
mod engine;

use audio::{Running, Shared};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::atomic::Ordering::Relaxed;
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent, Wry};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_updater::UpdaterExt;

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
struct Config {
    enabled: bool,
    input: String,  // "" = predeterminado
    engine: u8,     // 0 ligero, 1 calidad
    strength: f32,  // 0..1
    gate_on: bool,
    gate_db: f32,   // -70..-20
    monitor: bool,
    autostart: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self { enabled: true, input: String::new(), engine: 0, strength: 1.0,
               gate_on: false, gate_db: -45.0, monitor: false, autostart: true }
    }
}

struct AppState {
    shared: Arc<Shared>,
    running: Mutex<Option<Running>>,
    cfg: Mutex<Config>,
    cfg_path: PathBuf,
    tray_item: Mutex<Option<MenuItem<Wry>>>,
    update_item: Mutex<Option<MenuItem<Wry>>>,
}

#[derive(Clone, Serialize)]
struct Meter {
    running: bool, enabled: bool, level_db: f32, gate_open: bool,
    cpu: f32, latency_ms: f32, engine: u8, error: String,
}

#[derive(Serialize)]
struct Devices { inputs: Vec<String>, cable: bool }

fn push_atomics(sh: &Shared, c: &Config) {
    sh.enabled.store(c.enabled, Relaxed);
    sh.engine.store(c.engine, Relaxed);
    sh.strength.set(c.strength);
    sh.gate_on.store(c.gate_on, Relaxed);
    sh.gate_db.set(c.gate_db);
}

fn restart(st: &AppState) {
    let c = st.cfg.lock().unwrap().clone();
    let mut r = st.running.lock().unwrap();
    *r = None; // detiene el anterior
    std::thread::sleep(std::time::Duration::from_millis(150));
    let input = if c.input.is_empty() { None } else { Some(c.input.clone()) };
    match audio::start(st.shared.clone(), input, c.monitor) {
        Ok(run) => *r = Some(run),
        Err(e) => st.shared.set_error(e),
    }
}

fn save(st: &AppState) {
    let c = st.cfg.lock().unwrap().clone();
    if let Some(p) = st.cfg_path.parent() { let _ = std::fs::create_dir_all(p); }
    let _ = std::fs::write(&st.cfg_path, serde_json::to_string_pretty(&c).unwrap());
}

fn refresh_tray(app: &AppHandle) {
    let st = app.state::<AppState>();
    let on = st.cfg.lock().unwrap().enabled;
    if let Some(it) = st.tray_item.lock().unwrap().as_ref() {
        let _ = it.set_text(if on { "Desactivar filtro" } else { "Activar filtro" });
    }
    if let Some(t) = app.tray_by_id("main") {
        let _ = t.set_tooltip(Some(if on { "VozLimpia: filtro ACTIVADO" } else { "VozLimpia: filtro DESACTIVADO" }));
    }
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show(); let _ = w.unminimize(); let _ = w.set_focus();
    }
}

// ---------------- comandos para la interfaz ----------------
#[tauri::command]
fn get_devices() -> Devices { Devices { inputs: audio::list_inputs(), cable: audio::cable_present() } }

#[tauri::command]
fn get_config(st: tauri::State<AppState>) -> Config { st.cfg.lock().unwrap().clone() }

#[tauri::command]
fn set_config(app: AppHandle, st: tauri::State<AppState>, cfg: Config) -> Result<(), String> {
    let old = st.cfg.lock().unwrap().clone();
    *st.cfg.lock().unwrap() = cfg.clone();
    push_atomics(&st.shared, &cfg);
    if old.input != cfg.input || old.monitor != cfg.monitor || st.running.lock().unwrap().is_none() {
        restart(&st);
    }
    if old.autostart != cfg.autostart {
        let al = app.autolaunch();
        let _ = if cfg.autostart { al.enable() } else { al.disable() };
    }
    save(&st);
    refresh_tray(&app);
    Ok(())
}

#[tauri::command]
fn reconnect(st: tauri::State<AppState>) { restart(&st); }

#[derive(Clone, Serialize)]
struct UpdateInfo { current: String, available: Option<String>, notes: Option<String> }

/// Busca actualización en GitHub (no instala).
async fn find_update(app: &AppHandle) -> Result<UpdateInfo, String> {
    let current = app.package_info().version.to_string();
    let up = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?;
    let info = UpdateInfo { current, available: up.as_ref().map(|u| u.version.clone()), notes: up.and_then(|u| u.body) };
    if info.available.is_some() {
        let _ = app.emit("update", info.clone());
        if let Some(it) = app.state::<AppState>().update_item.lock().unwrap().as_ref() {
            let _ = it.set_text(format!("Instalar actualización v{}", info.available.clone().unwrap()));
            let _ = it.set_enabled(true);
        }
    }
    Ok(info)
}

#[tauri::command]
async fn check_update(app: AppHandle) -> Result<UpdateInfo, String> { find_update(&app).await }

/// Descarga, verifica firma, instala y reinicia.
#[tauri::command]
async fn install_update(app: AppHandle) -> Result<(), String> { do_install(app).await }

async fn do_install(app: AppHandle) -> Result<(), String> {
    let up = app.updater().map_err(|e| e.to_string())?.check().await.map_err(|e| e.to_string())?
        .ok_or("No hay actualización disponible")?;
    let bytes = up.download(|_, _| {}, || {}).await.map_err(|e| e.to_string())?; // firma verificada aquí
    *app.state::<AppState>().running.lock().unwrap() = None; // liberar audio
    up.install(bytes).map_err(|e| e.to_string())?;
    app.restart();
}

#[tauri::command]
fn app_version(app: AppHandle) -> String { app.package_info().version.to_string() }

#[tauri::command]
async fn install_cable() -> Result<String, String> {
    tauri::async_runtime::spawn_blocking(cable::install).await.map_err(|e| e.to_string())?
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| show_main(app)))
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--minimizado"])))
        .invoke_handler(tauri::generate_handler![get_devices, get_config, set_config, reconnect, install_cable, check_update, install_update, app_version])
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close(); // cerrar = ocultar en la bandeja
                let _ = w.hide();
            }
        })
        .setup(|app| {
            let h = app.handle().clone();
            let cfg_path = app.path().app_config_dir()?.join("config.json");
            let first_run = !cfg_path.exists();
            let cfg: Config = std::fs::read_to_string(&cfg_path).ok()
                .and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
            let shared = Arc::new(Shared::default());
            push_atomics(&shared, &cfg);
            app.manage(AppState { shared: shared.clone(), running: Mutex::new(None), cfg: Mutex::new(cfg.clone()),
                                  cfg_path, tray_item: Mutex::new(None), update_item: Mutex::new(None) });
            if first_run && cfg.autostart { let _ = h.autolaunch().enable(); }

            // ---- bandeja ----
            let toggle = MenuItem::with_id(app, "toggle", "Desactivar filtro", true, None::<&str>)?;
            let open = MenuItem::with_id(app, "open", "Abrir panel", true, None::<&str>)?;
            let upd = MenuItem::with_id(app, "update", "Sin actualizaciones", false, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Salir", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&toggle, &open, &PredefinedMenuItem::separator(app)?, &upd, &quit])?;
            *app.state::<AppState>().tray_item.lock().unwrap() = Some(toggle);
            *app.state::<AppState>().update_item.lock().unwrap() = Some(upd);
            TrayIconBuilder::with_id("main")
                .icon(app.default_window_icon().unwrap().clone())
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, ev| match ev.id().as_ref() {
                    "toggle" => {
                        let st = app.state::<AppState>();
                        let on = { let mut c = st.cfg.lock().unwrap(); c.enabled = !c.enabled; c.enabled };
                        st.shared.enabled.store(on, Relaxed);
                        save(&st);
                        refresh_tray(app);
                        let _ = app.emit("config", st.cfg.lock().unwrap().clone());
                    }
                    "open" => show_main(app),
                    "update" => {
                        let a = app.clone();
                        tauri::async_runtime::spawn(async move {
                            if let Err(e) = do_install(a.clone()).await { a.state::<AppState>().shared.set_error(format!("Actualización: {e}")); }
                        });
                    }
                    "quit" => { *app.state::<AppState>().running.lock().unwrap() = None; app.exit(0); }
                    _ => {}
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                        show_main(tray.app_handle());
                    }
                })
                .build(app)?;
            refresh_tray(&h);

            // ---- audio ----
            restart(&app.state::<AppState>());

            // ---- medidores hacia la interfaz (10/s) ----
            let h2 = h.clone();
            std::thread::spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_millis(100));
                let st = h2.state::<AppState>();
                let s = &st.shared;
                let m = Meter {
                    running: s.running.load(Relaxed), enabled: s.enabled.load(Relaxed),
                    level_db: s.level_db.get(), gate_open: s.gate_open.load(Relaxed),
                    cpu: s.cpu.get(), latency_ms: s.latency_ms.get(),
                    engine: s.engine_active.load(Relaxed), error: s.error.lock().unwrap().clone(),
                };
                let _ = h2.emit("meter", m);
            });

            // ---- buscar actualizaciones: a los 20 s y cada 6 h ----
            let h3 = h.clone();
            tauri::async_runtime::spawn(async move {
                tokio_sleep(20).await;
                loop {
                    let _ = find_update(&h3).await;
                    tokio_sleep(6 * 3600).await;
                }
            });

            if !std::env::args().any(|a| a == "--minimizado") { show_main(&h); }
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error al iniciar VozLimpia");
}

async fn tokio_sleep(secs: u64) {
    let _ = tauri::async_runtime::spawn_blocking(move || std::thread::sleep(std::time::Duration::from_secs(secs))).await;
}
