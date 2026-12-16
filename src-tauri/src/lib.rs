mod ansi_parser;
mod process_manager;
mod shell_ops;
mod types;
mod workspace_scanner;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use tauri::{
    AppHandle, Manager, RunEvent, State, Theme, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};
use tauri_plugin_dialog::{DialogExt, MessageDialogButtons, MessageDialogKind};

use crate::process_manager::ProcessManager;
use crate::shell_ops::write_file_atomic;
use crate::types::{
    ActionResult, AppBootstrapData, ConfigStorageState, DiscoveredServiceCandidate, KillPortResult,
    LogLine, PtyChunk, RunOverrides, ServiceConfig, ServiceRuntimeState, ServiceSnapshot,
    UpsertServiceInput, WorkspaceSwitchResult,
};
use crate::workspace_scanner::scan_folder_for_services;

struct AppRuntimeState {
    manager: Arc<ProcessManager>,
    popout_services: Mutex<HashMap<String, String>>,
    is_quitting: Arc<AtomicBool>,
    quit_prompt_open: Arc<AtomicBool>,
}

fn collect_cli_workspace_root() -> Option<PathBuf> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    for arg in std::env::args_os().skip(1) {
        let s = arg.to_string_lossy();
        if s.starts_with('-') || s.is_empty() {
            continue;
        }
        let pb = PathBuf::from(&arg);
        let resolved = if pb.is_absolute() { pb } else { cwd.join(pb) };
        if resolved.is_dir() {
            return Some(resolved);
        }
    }
    None
}

fn resolve_app_data_dir(app: &AppHandle) -> PathBuf {
    app.path().app_data_dir().unwrap_or_else(|_| {
        dirs::data_dir()
            .unwrap_or_else(|| PathBuf::from("."))
            .join("com.venkatsalem.processsangam")
    })
}

fn popout_label_for(service_id: &str) -> String {
    let mut safe: String = service_id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        safe = "service".to_owned();
    }
    format!("popout-{}", safe)
}

#[tauri::command]
fn get_platform() -> &'static str {
    if cfg!(target_os = "windows") {
        "win32"
    } else if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    }
}

#[tauri::command]
fn app_bootstrap(window: WebviewWindow, state: State<'_, AppRuntimeState>) -> AppBootstrapData {
    let popout_service_id = state
        .popout_services
        .lock()
        .ok()
        .and_then(|map| map.get(window.label()).cloned());

    AppBootstrapData {
        services: state.manager.get_snapshots(),
        popout_service_id,
        storage: state.manager.get_storage_state(),
    }
}

#[tauri::command]
async fn switch_to_global(state: State<'_, AppRuntimeState>) -> Result<WorkspaceSwitchResult, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.switch_to_global())
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn open_workspace(
    state: State<'_, AppRuntimeState>,
    folder_path: String,
) -> Result<WorkspaceSwitchResult, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.open_workspace(&folder_path))
        .await
        .map_err(|e| format!("Task failed: {}", e))?
}

#[tauri::command]
async fn save_copy_to_workspace(
    state: State<'_, AppRuntimeState>,
    folder_path: String,
) -> Result<WorkspaceSwitchResult, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.save_copy_to_workspace(&folder_path))
        .await
        .map_err(|e| format!("Task failed: {}", e))?
}

#[tauri::command]
fn remove_recent_workspace(
    state: State<'_, AppRuntimeState>,
    folder_path: String,
) -> ConfigStorageState {
    state.manager.remove_recent_workspace(&folder_path)
}

#[tauri::command]
fn get_logs(state: State<'_, AppRuntimeState>, service_id: String) -> Vec<LogLine> {
    state.manager.get_logs(&service_id)
}

#[tauri::command]
fn get_pty_history(state: State<'_, AppRuntimeState>, service_id: String) -> Vec<PtyChunk> {
    state.manager.get_pty_history(&service_id)
}

#[tauri::command]
fn upsert_service(
    state: State<'_, AppRuntimeState>,
    input: UpsertServiceInput,
) -> ServiceSnapshot {
    state.manager.upsert_service(input)
}

#[tauri::command]
async fn delete_service(state: State<'_, AppRuntimeState>, service_id: String) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.delete_service(&service_id))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
fn reorder_service(
    state: State<'_, AppRuntimeState>,
    dragged_id: String,
    target_id: String,
    position: String,
) -> Vec<ServiceSnapshot> {
    state
        .manager
        .reorder_service(&dragged_id, &target_id, &position)
}

#[tauri::command]
fn start_service(
    state: State<'_, AppRuntimeState>,
    service_id: String,
    overrides: Option<RunOverrides>,
) -> Option<ServiceRuntimeState> {
    state.manager.start_service(&service_id, overrides)
}

#[tauri::command]
fn run_in_terminal(
    state: State<'_, AppRuntimeState>,
    service_id: String,
    overrides: Option<RunOverrides>,
) -> ActionResult {
    state.manager.run_in_terminal(&service_id, overrides)
}

#[tauri::command]
fn pty_write(
    state: State<'_, AppRuntimeState>,
    service_id: String,
    data: String,
) -> Result<(), String> {
    state.manager.pty_write(&service_id, &data)
}

#[tauri::command]
fn pty_resize(
    state: State<'_, AppRuntimeState>,
    service_id: String,
    cols: u16,
    rows: u16,
) -> Result<(), String> {
    state.manager.pty_resize(&service_id, cols, rows)
}

#[tauri::command]
async fn stop_service(
    state: State<'_, AppRuntimeState>,
    service_id: String,
    force: Option<bool>,
) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    let force_flag = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || mgr.stop_service(&service_id, force_flag))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn restart_service(
    state: State<'_, AppRuntimeState>,
    service_id: String,
) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.restart_service(&service_id))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
fn clear_logs(state: State<'_, AppRuntimeState>, service_id: String) {
    state.manager.clear_logs(&service_id);
}

#[tauri::command]
async fn start_group(state: State<'_, AppRuntimeState>, group_name: String) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.start_group(&group_name))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn stop_group(state: State<'_, AppRuntimeState>, group_name: String) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.stop_group(&group_name))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn start_all(state: State<'_, AppRuntimeState>) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.start_all())
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn stop_all(state: State<'_, AppRuntimeState>, force: Option<bool>) -> Result<(), String> {
    let mgr = Arc::clone(&state.manager);
    let force_flag = force.unwrap_or(false);
    tauri::async_runtime::spawn_blocking(move || mgr.stop_all(force_flag))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn kill_port(state: State<'_, AppRuntimeState>, port: u16) -> Result<KillPortResult, String> {
    let mgr = Arc::clone(&state.manager);
    tauri::async_runtime::spawn_blocking(move || mgr.kill_port(port))
        .await
        .map_err(|e| format!("Task failed: {}", e))
}

#[tauri::command]
async fn open_popout(
    app: AppHandle,
    state: State<'_, AppRuntimeState>,
    service_id: String,
    service_name: Option<String>,
) -> Result<(), String> {
    let label = popout_label_for(&service_id);
    if let Some(existing) = app.get_webview_window(&label) {
        let _ = existing.unminimize();
        let _ = existing.set_focus();
        return Ok(());
    }

    if let Ok(mut map) = state.popout_services.lock() {
        map.insert(label.clone(), service_id);
    }

    let title = match service_name.filter(|s| !s.trim().is_empty()) {
        Some(name) => format!("{} — Console", name),
        None => "Service Console — Popout".to_owned(),
    };

    let win = WebviewWindowBuilder::new(&app, &label, WebviewUrl::App("index.html".into()))
        .title(title)
        .inner_size(1240.0, 840.0)
        .min_inner_size(760.0, 500.0)
        .resizable(true)
        .center()
        .build()
        .map_err(|e| format!("Failed to open popout window: {}", e))?;

    let _ = win.set_focus();
    Ok(())
}

#[tauri::command]
async fn scan_folder(folder_path: String) -> Result<Vec<DiscoveredServiceCandidate>, String> {
    tauri::async_runtime::spawn_blocking(move || scan_folder_for_services(Path::new(&folder_path)))
        .await
        .map_err(|e| format!("Scan failed: {}", e))
}

#[tauri::command]
fn import_many(
    state: State<'_, AppRuntimeState>,
    configs: Vec<ServiceConfig>,
    replace_all: Option<bool>,
) -> Vec<ServiceSnapshot> {
    state
        .manager
        .import_configs(configs, replace_all.unwrap_or(false))
}

#[tauri::command]
fn export_configs_to_file(
    state: State<'_, AppRuntimeState>,
    file_path: String,
) -> Result<bool, String> {
    state.manager.export_configs_to_file(&file_path)
}

#[tauri::command]
fn import_configs_from_file(
    state: State<'_, AppRuntimeState>,
    file_path: String,
) -> Result<Vec<ServiceSnapshot>, String> {
    state.manager.import_configs_from_file(&file_path)
}

#[tauri::command]
fn save_log_text_to_file(file_path: String, content: String) -> Result<bool, String> {
    write_file_atomic(Path::new(&file_path), &content)?;
    Ok(true)
}

#[tauri::command]
fn set_theme_source(app: AppHandle, source: String) -> Result<(), String> {
    let theme = match source.as_str() {
        "light" => Some(Theme::Light),
        "dark" => Some(Theme::Dark),
        _ => None,
    };
    for (_, win) in app.webview_windows() {
        let _ = win.set_theme(theme);
    }
    Ok(())
}

#[tauri::command]
fn set_zoom(window: WebviewWindow, factor: f64) -> Result<(), String> {
    let clamped = factor.clamp(0.5, 2.5);
    window
        .set_zoom(clamped)
        .map_err(|e| format!("Failed to set zoom factor: {}", e))
}

fn confirm_stop_and_quit(app: AppHandle) {
    let Some(state) = app.try_state::<AppRuntimeState>() else {
        app.exit(0);
        return;
    };
    if state.quit_prompt_open.swap(true, Ordering::SeqCst) {
        return;
    }

    let mgr = Arc::clone(&state.manager);
    let is_quitting = Arc::clone(&state.is_quitting);
    let prompt_open = Arc::clone(&state.quit_prompt_open);

    std::thread::spawn(move || {
        let running = mgr.get_running_count();
        if running > 0 {
            let noun = if running == 1 {
                "is"
            } else {
                "are"
            };
            let msg = format!(
                "{} service process{} {} still running.\n\nClosing ProcessSangam will stop all running child process trees before exiting.",
                running,
                if running == 1 { "" } else { "es" },
                noun
            );

            let confirmed = app
                .dialog()
                .message(msg)
                .title("Processes Still Running")
                .kind(MessageDialogKind::Warning)
                .buttons(MessageDialogButtons::OkCancelCustom(
                    "Stop All & Quit".to_owned(),
                    "Cancel".to_owned(),
                ))
                .blocking_show();

            if !confirmed {
                prompt_open.store(false, Ordering::SeqCst);
                return;
            }

            is_quitting.store(true, Ordering::SeqCst);
            mgr.stop_all_including_tasks(true);
        } else {
            is_quitting.store(true, Ordering::SeqCst);
        }

        mgr.dispose();
        for (_, win) in app.webview_windows() {
            let _ = win.destroy();
        }
        prompt_open.store(false, Ordering::SeqCst);
        app.exit(0);
    });
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let cli_workspace = collect_cli_workspace_root();

    let app = tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .setup(move |app| {
            let handle = app.handle().clone();
            let app_data_dir = resolve_app_data_dir(&handle);
            let manager = ProcessManager::new(app_data_dir, cli_workspace);
            manager.attach_app_handle(handle.clone());

            app.manage(AppRuntimeState {
                manager,
                popout_services: Mutex::new(HashMap::new()),
                is_quitting: Arc::new(AtomicBool::new(false)),
                quit_prompt_open: Arc::new(AtomicBool::new(false)),
            });
            Ok(())
        })
        .on_window_event(|window, event| match event {
            WindowEvent::CloseRequested { api, .. } => {
                if window.label() == "main" {
                    let app = window.app_handle().clone();
                    if let Some(state) = app.try_state::<AppRuntimeState>() {
                        if !state.is_quitting.load(Ordering::SeqCst)
                            && state.manager.get_running_count() > 0
                        {
                            api.prevent_close();
                            confirm_stop_and_quit(app);
                            return;
                        }
                        state.is_quitting.store(true, Ordering::SeqCst);
                        state.manager.dispose();
                        for (lbl, w) in app.webview_windows() {
                            if lbl != "main" {
                                let _ = w.destroy();
                            }
                        }
                    }
                }
            }
            WindowEvent::Destroyed => {
                let app = window.app_handle();
                if let Some(state) = app.try_state::<AppRuntimeState>() {
                    if let Ok(mut map) = state.popout_services.lock() {
                        map.remove(window.label());
                    }
                }
            }
            _ => {}
        })
        .invoke_handler(tauri::generate_handler![
            get_platform,
            app_bootstrap,
            switch_to_global,
            open_workspace,
            save_copy_to_workspace,
            remove_recent_workspace,
            get_logs,
            get_pty_history,
            upsert_service,
            delete_service,
            reorder_service,
            start_service,
            run_in_terminal,
            pty_write,
            pty_resize,
            stop_service,
            restart_service,
            clear_logs,
            start_group,
            stop_group,
            start_all,
            stop_all,
            kill_port,
            open_popout,
            scan_folder,
            import_many,
            export_configs_to_file,
            import_configs_from_file,
            save_log_text_to_file,
            set_theme_source,
            set_zoom,
            shell_ops::show_in_explorer,
            shell_ops::open_terminal,
            shell_ops::write_clipboard,
        ])
        .build(tauri::generate_context!())
        .expect("error while building ProcessSangam Tauri application");

    app.run(|app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppRuntimeState>() {
                state.manager.kill_all_process_groups_sync();
                state.manager.dispose();
            }
        }
    });
}
