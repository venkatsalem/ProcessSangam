use std::collections::{HashMap, HashSet, VecDeque};
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(unix)]
use std::os::unix::process::CommandExt;

use once_cell_helper::LazyEnv;
use portable_pty::{native_pty_system, ChildKiller, CommandBuilder, MasterPty, PtySize};
use regex::Regex;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter};

use crate::ansi_parser::{classify_log_level, is_stack_trace_continuation, parse_ansi_line};
use crate::shell_ops::{
    backup_unreadable_file, build_launch_spec, build_terminal_spec, launch_in_terminal,
    load_login_shell_env, write_file_atomic,
};
use crate::types::{
    ActionResult, ConfigStorageState, KillPortResult, LogBatchEvent, LogClearedEvent, LogLevel,
    LogLine, LogStream, ProcessKind, PtyChunk, PtyOutputEvent, RunOverrides, ServiceConfig,
    ServiceRuntimeState, ServiceSnapshot, ServiceStatus, ServiceType, ShellKind, StorageMode,
    UpsertServiceInput, WorkspaceSwitchResult,
};

mod once_cell_helper {
    use std::collections::HashMap;
    use std::sync::OnceLock;

    pub struct LazyEnv(OnceLock<HashMap<String, String>>);

    impl LazyEnv {
        pub const fn new() -> Self {
            Self(OnceLock::new())
        }

        pub fn get(&self, loader: fn() -> HashMap<String, String>) -> &HashMap<String, String> {
            self.0.get_or_init(loader)
        }
    }
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const MAX_LOG_LINES: usize = 25_000;
const MAX_PTY_BYTES: usize = 2 * 1024 * 1024;
const LOG_TRIM_CHUNK: usize = 1_000;
const BATCH_FLUSH_MS: u64 = 60;
const PROCESS_POLL_MS: u64 = 3000;
const WORKSPACE_CONFIG_FILENAME: &str = "processsangam.json";
const LEGACY_WORKSPACE_CONFIG_FILENAME: &str = "multi-service-console.json";
const MAX_RECENT_WORKSPACES: usize = 10;
const PROCESS_TABLE_PS: &str = "Get-CimInstance Win32_Process -Property ProcessId,ParentProcessId | Select-Object ProcessId,ParentProcessId | ConvertTo-Json -Compress";

static NEXT_GLOBAL_LINE_SEQ: AtomicU64 = AtomicU64::new(1);
static SHELL_ENV_CACHE: LazyEnv = LazyEnv::new();

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppSettingsFile {
    mode: StorageMode,
    workspace_root: Option<String>,
    recent_workspaces: Vec<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredConfigFileObject {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    services: Vec<ServiceConfig>,
}

fn default_version() -> u32 {
    1
}

#[derive(Clone)]
struct ExitSignal {
    state: Arc<(Mutex<Option<Option<i32>>>, Condvar)>,
}

impl ExitSignal {
    fn new() -> Self {
        Self {
            state: Arc::new((Mutex::new(None), Condvar::new())),
        }
    }

    fn notify_exit(&self, code: Option<i32>) {
        let (lock, cvar) = &*self.state;
        if let Ok(mut guard) = lock.lock() {
            *guard = Some(code);
            cvar.notify_all();
        }
    }

    fn wait_timeout(&self, timeout: Duration) -> bool {
        let (lock, cvar) = &*self.state;
        let Ok(guard) = lock.lock() else {
            return false;
        };
        if guard.is_some() {
            return true;
        }
        let Ok((after, _)) = cvar.wait_timeout_while(guard, timeout, |st| st.is_none()) else {
            return false;
        };
        after.is_some()
    }
}

struct ManagedService {
    config: ServiceConfig,
    runtime: ServiceRuntimeState,
    generation: u64,
    active_run: bool,
    exit_signal: Option<ExitSignal>,
    logs: Vec<LogLine>,
    next_line_id: u64,
    next_error_block_id: u64,
    active_error_block_id: Option<u64>,
    last_error_at: u64,
    pending_batch: Vec<LogLine>,
    stop_requested: bool,
    ready_regex: Option<Regex>,
    pty_master: Option<Box<dyn MasterPty + Send>>,
    pty_writer: Option<Box<dyn Write + Send>>,
    pty_killer: Option<Box<dyn ChildKiller + Send + Sync>>,
    pty_chunks: VecDeque<PtyChunk>,
    pty_total_bytes: usize,
}

impl ManagedService {
    fn new(config: ServiceConfig) -> Self {
        let id = config.id.clone();
        let ready_regex = compile_ready_regex(config.ready_pattern.as_deref());
        Self {
            config,
            runtime: create_initial_runtime(&id),
            generation: 0,
            active_run: false,
            exit_signal: None,
            logs: Vec::new(),
            next_line_id: 1,
            next_error_block_id: 1,
            active_error_block_id: None,
            last_error_at: 0,
            pending_batch: Vec::new(),
            stop_requested: false,
            ready_regex,
            pty_master: None,
            pty_writer: None,
            pty_killer: None,
            pty_chunks: VecDeque::new(),
            pty_total_bytes: 0,
        }
    }
}

struct ProcessManagerInner {
    services: Vec<ManagedService>,
    config_save_blocked: bool,
    global_config_path: PathBuf,
    settings_path: PathBuf,
    storage_state: ConfigStorageState,
}

pub struct ProcessManager {
    inner: Arc<Mutex<ProcessManagerInner>>,
    app_handle: Arc<Mutex<Option<AppHandle>>>,
    shutdown: Arc<AtomicBool>,
    poll_kick: Arc<(Mutex<bool>, Condvar)>,
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn new_uuid_v4() -> String {
    let b: [u8; 16] = rand::random();
    let b6 = (b[6] & 0x0f) | 0x40;
    let b8 = (b[8] & 0x3f) | 0x80;
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b6, b[7], b8, b[9], b[10], b[11], b[12], b[13], b[14],
        b[15]
    )
}

fn create_initial_runtime(service_id: &str) -> ServiceRuntimeState {
    ServiceRuntimeState {
        service_id: service_id.to_owned(),
        status: ServiceStatus::Stopped,
        pid: None,
        child_pids: Vec::new(),
        detected_ports: Vec::new(),
        started_at: None,
        stopped_at: None,
        exit_code: None,
        error_count: 0,
        warn_count: 0,
        line_count: 0,
    }
}

fn compile_ready_regex(pattern: Option<&str>) -> Option<Regex> {
    let pat = pattern?.trim();
    if pat.is_empty() {
        return None;
    }
    Regex::new(&format!("(?i){}", pat))
        .ok()
        .or_else(|| Regex::new(pat).ok())
}

fn same_path(a: &str, b: &str) -> bool {
    if cfg!(windows) || cfg!(target_os = "macos") {
        a.eq_ignore_ascii_case(b)
    } else {
        a == b
    }
}

fn resolve_abs(p: &Path) -> PathBuf {
    if p.is_absolute() {
        normalize_components(p)
    } else if let Ok(cwd) = std::env::current_dir() {
        normalize_components(&cwd.join(p))
    } else {
        p.to_path_buf()
    }
}

fn normalize_components(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else {
                    out.push(comp);
                }
            }
            _ => out.push(comp),
        }
    }
    out
}

fn relative_path(from: &Path, to: &Path) -> Option<PathBuf> {
    let from_n = normalize_components(from);
    let to_n = normalize_components(to);
    let from_comps: Vec<Component<'_>> = from_n.components().collect();
    let to_comps: Vec<Component<'_>> = to_n.components().collect();

    if let (Some(Component::Prefix(a)), Some(Component::Prefix(b))) =
        (from_comps.first(), to_comps.first())
    {
        if a.as_os_str().to_string_lossy().to_lowercase()
            != b.as_os_str().to_string_lossy().to_lowercase()
        {
            return None;
        }
    }

    let mut common = 0usize;
    while common < from_comps.len() && common < to_comps.len() {
        let eq = if cfg!(windows) || cfg!(target_os = "macos") {
            from_comps[common]
                .as_os_str()
                .to_string_lossy()
                .eq_ignore_ascii_case(&to_comps[common].as_os_str().to_string_lossy())
        } else {
            from_comps[common] == to_comps[common]
        };
        if !eq {
            break;
        }
        common += 1;
    }

    let mut rel = PathBuf::new();
    for _ in common..from_comps.len() {
        rel.push("..");
    }
    for c in &to_comps[common..] {
        rel.push(c.as_os_str());
    }
    Some(rel)
}

fn relativize_cwd(abs_cwd: &str, base_dir: &str) -> String {
    let abs_pb = Path::new(abs_cwd);
    let base_pb = Path::new(base_dir);
    let Some(rel) = relative_path(base_pb, abs_pb) else {
        return abs_cwd.to_owned();
    };
    let s = rel.to_string_lossy().replace('\\', "/");
    if s.is_empty() || s == "." {
        ".".to_owned()
    } else if !s.starts_with("..") && !rel.is_absolute() {
        format!("./{}", s)
    } else {
        abs_cwd.to_owned()
    }
}

fn merge_recent_workspaces(list: &[String], root: &str) -> Vec<String> {
    let mut out = vec![root.to_owned()];
    for item in list {
        if !same_path(item, root) {
            out.push(item.clone());
        }
        if out.len() >= MAX_RECENT_WORKSPACES {
            break;
        }
    }
    out
}

fn legacy_data_dirs() -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(base) = dirs::data_dir() {
        out.push(base.join("com.venkatsalem.multiserviceconsole"));
        out.push(base.join("multi-service-console"));
        out.push(base.join("Multi-Service Console"));
    }
    out
}

fn maybe_migrate_legacy_files(app_data_dir: &Path) {
    let _ = fs::create_dir_all(app_data_dir);
    for file_name in ["services.json", "settings.json"] {
        let dest = app_data_dir.join(file_name);
        if dest.exists() {
            continue;
        }
        for legacy_dir in legacy_data_dirs() {
            let src = legacy_dir.join(file_name);
            if src.is_file() {
                let _ = fs::copy(&src, &dest);
                break;
            }
        }
    }
}

fn parse_config_array(raw: &str) -> Result<Vec<ServiceConfig>, String> {
    let val: serde_json::Value =
        serde_json::from_str(raw).map_err(|e| format!("invalid JSON ({})", e))?;
    if val.is_array() {
        let list: Vec<ServiceConfig> =
            serde_json::from_value(val).map_err(|e| format!("invalid service entry: {}", e))?;
        return Ok(list);
    }
    if let Some(services_val) = val.get("services").filter(|v| v.is_array()) {
        let list: Vec<ServiceConfig> = serde_json::from_value(services_val.clone())
            .map_err(|e| format!("invalid service entry: {}", e))?;
        return Ok(list);
    }
    Err(r#"expected an array of services or { "services": [...] }"#.to_owned())
}

#[derive(Default)]
struct ProcessTable {
    children_by_parent: HashMap<u32, Vec<u32>>,
    parent_of: HashMap<u32, u32>,
}

fn collect_descendants(table: &ProcessTable, root_pid: u32) -> Vec<u32> {
    let mut descendants = Vec::new();
    let mut queue = VecDeque::from([root_pid]);
    let mut visited = HashSet::from([root_pid]);

    while let Some(current) = queue.pop_front() {
        if let Some(kids) = table.children_by_parent.get(&current) {
            for &kid in kids {
                if visited.insert(kid) {
                    descendants.push(kid);
                    queue.push_back(kid);
                }
            }
        }
    }
    descendants
}

#[cfg(windows)]
fn build_hidden_cmd(prog: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(prog);
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(not(windows))]
fn build_hidden_cmd(prog: &str, args: &[&str]) -> Command {
    let mut cmd = Command::new(prog);
    cmd.args(args);
    cmd
}

fn get_process_table() -> Option<ProcessTable> {
    let pairs: Vec<(u32, u32)> = if cfg!(windows) {
        get_windows_process_pairs()?
    } else {
        get_posix_process_pairs()?
    };

    if pairs.is_empty() {
        return None;
    }

    let mut table = ProcessTable::default();
    for (pid, ppid) in pairs {
        table.parent_of.insert(pid, ppid);
        table.children_by_parent.entry(ppid).or_default().push(pid);
    }
    Some(table)
}

fn get_windows_process_pairs() -> Option<Vec<(u32, u32)>> {
    let output = build_hidden_cmd(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", PROCESS_TABLE_PS],
    )
    .output()
    .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "PascalCase")]
    struct WinProc {
        process_id: u32,
        parent_process_id: u32,
    }

    let val: serde_json::Value = serde_json::from_str(trimmed).ok()?;
    let mut pairs = Vec::new();
    match val {
        serde_json::Value::Array(arr) => {
            for item in arr {
                if let Ok(p) = serde_json::from_value::<WinProc>(item) {
                    pairs.push((p.process_id, p.parent_process_id));
                }
            }
        }
        other => {
            if let Ok(p) = serde_json::from_value::<WinProc>(other) {
                pairs.push((p.process_id, p.parent_process_id));
            }
        }
    }
    Some(pairs)
}

fn get_posix_process_pairs() -> Option<Vec<(u32, u32)>> {
    let output = build_hidden_cmd("ps", &["-A", "-o", "pid=,ppid="])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let raw = String::from_utf8_lossy(&output.stdout);
    let mut pairs = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let (Some(p_s), Some(pp_s)) = (parts.next(), parts.next()) else {
            continue;
        };
        if let (Ok(pid), Ok(ppid)) = (p_s.parse::<u32>(), pp_s.parse::<u32>()) {
            pairs.push((pid, ppid));
        }
    }
    Some(pairs)
}

fn get_listening_ports_by_pid(only_pids: Option<&[u32]>) -> Option<HashMap<u32, HashSet<u16>>> {
    if cfg!(windows) {
        return get_windows_listening_ports();
    }
    if let Some(map) = get_posix_listening_ports(only_pids) {
        return Some(map);
    }
    if cfg!(target_os = "linux") {
        return get_linux_ss_listening_ports(only_pids);
    }
    None
}

fn get_windows_listening_ports() -> Option<HashMap<u32, HashSet<u16>>> {
    let output = build_hidden_cmd("netstat", &["-ano"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut map: HashMap<u32, HashSet<u16>> = HashMap::new();

    for line in stdout.lines() {
        if !line.contains("LISTENING") {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 || !parts[0].to_uppercase().starts_with("TCP") {
            continue;
        }
        let Ok(pid) = parts[4].parse::<u32>() else {
            continue;
        };
        if pid == 0 {
            continue;
        }
        let Some(colon_idx) = parts[1].rfind(':') else {
            continue;
        };
        let Ok(port) = parts[1][colon_idx + 1..].parse::<u16>() else {
            continue;
        };
        map.entry(pid).or_default().insert(port);
    }
    Some(map)
}

fn get_posix_listening_ports(only_pids: Option<&[u32]>) -> Option<HashMap<u32, HashSet<u16>>> {
    let mut args = vec![
        "-nP".to_owned(),
        "-iTCP".to_owned(),
        "-sTCP:LISTEN".to_owned(),
        "-F".to_owned(),
        "pn".to_owned(),
    ];
    if let Some(pids) = only_pids {
        if !pids.is_empty() {
            let joined: String = pids
                .iter()
                .map(|p| p.to_string())
                .collect::<Vec<_>>()
                .join(",");
            args.push("-a".to_owned());
            args.push("-p".to_owned());
            args.push(joined);
        }
    }
    let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let output = build_hidden_cmd("lsof", &arg_refs).output().ok()?;
    // lsof exits 1 when nothing matches, which is not a tool failure.
    let code = output.status.code();
    if !output.status.success() && code != Some(1) {
        return None;
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut map: HashMap<u32, HashSet<u16>> = HashMap::new();
    let mut current_pid: Option<u32> = None;

    for line in stdout.lines() {
        if let Some(rest) = line.strip_prefix('p') {
            current_pid = rest.parse::<u32>().ok().filter(|&p| p > 0);
        } else if let (Some(pid), Some(_)) = (current_pid, line.strip_prefix('n')) {
            if let Some(colon_idx) = line.rfind(':') {
                if let Ok(port) = line[colon_idx + 1..].parse::<u16>() {
                    map.entry(pid).or_default().insert(port);
                }
            }
        }
    }
    Some(map)
}

fn get_linux_ss_listening_ports(only_pids: Option<&[u32]>) -> Option<HashMap<u32, HashSet<u16>>> {
    let output = build_hidden_cmd("ss", &["-Hltnp"]).output().ok()?;
    if !output.status.success() {
        return None;
    }
    let wanted: Option<HashSet<u32>> =
        only_pids.filter(|s| !s.is_empty()).map(|s| s.iter().copied().collect());
    let pid_re = Regex::new(r"pid=(\d+)").ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut map: HashMap<u32, HashSet<u16>> = HashMap::new();

    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 4 {
            continue;
        }
        let local_addr = parts[3];
        let Some(colon_idx) = local_addr.rfind(':') else {
            continue;
        };
        let Ok(port) = local_addr[colon_idx + 1..].parse::<u16>() else {
            continue;
        };
        for cap in pid_re.captures_iter(line) {
            if let Ok(pid) = cap[1].parse::<u32>() {
                if let Some(ref w) = wanted {
                    if !w.contains(&pid) {
                        continue;
                    }
                }
                map.entry(pid).or_default().insert(port);
            }
        }
    }
    Some(map)
}

#[cfg(unix)]
fn signal_process_group(pid: u32, sig: i32) -> bool {
    if pid == 0 {
        return false;
    }
    unsafe { libc::kill(-(pid as libc::pid_t), sig) == 0 }
}

impl ProcessManager {
    pub fn new(app_data_dir: PathBuf, initial_workspace_root: Option<PathBuf>) -> Arc<Self> {
        maybe_migrate_legacy_files(&app_data_dir);
        let global_config_path = app_data_dir.join("services.json");
        let settings_path = app_data_dir.join("settings.json");

        let storage_state =
            resolve_initial_storage_state(&settings_path, &global_config_path, initial_workspace_root);

        let mut inner = ProcessManagerInner {
            services: Vec::new(),
            config_save_blocked: false,
            global_config_path,
            settings_path,
            storage_state,
        };
        Self::load_configs_locked(&mut inner);

        let manager = Arc::new(Self {
            inner: Arc::new(Mutex::new(inner)),
            app_handle: Arc::new(Mutex::new(None)),
            shutdown: Arc::new(AtomicBool::new(false)),
            poll_kick: Arc::new((Mutex::new(false), Condvar::new())),
        });

        Self::spawn_background_threads(&manager);
        manager
    }

    pub fn attach_app_handle(&self, app: AppHandle) {
        if let Ok(mut guard) = self.app_handle.lock() {
            *guard = Some(app);
        }
    }

    pub fn dispose(&self) {
        self.shutdown.store(true, Ordering::SeqCst);
        let (_, cvar) = &*self.poll_kick;
        cvar.notify_all();
    }

    fn emit_event<T: Serialize + Clone>(&self, event: &str, payload: T) {
        if let Ok(guard) = self.app_handle.lock() {
            if let Some(ref app) = *guard {
                let _ = app.emit(event, payload);
            }
        }
    }

    fn broadcast_runtime(&self, runtime: &ServiceRuntimeState) {
        self.emit_event("process:runtime", runtime.clone());
    }

    fn broadcast_configs_changed(&self, snapshots: &[ServiceSnapshot]) {
        self.emit_event("process:snapshots", snapshots.to_vec());
    }

    fn broadcast_storage_changed(&self, storage: &ConfigStorageState) {
        self.emit_event("process:storage", storage.clone());
    }

    fn spawn_background_threads(manager: &Arc<Self>) {
        // Prewarm POSIX login-shell env in background so initial start is instant.
        thread::spawn(|| {
            let _ = SHELL_ENV_CACHE.get(load_login_shell_env);
        });

        // 60ms batch flusher
        let mgr_flush = Arc::clone(manager);
        thread::spawn(move || {
            while !mgr_flush.shutdown.load(Ordering::SeqCst) {
                thread::sleep(Duration::from_millis(BATCH_FLUSH_MS));
                let mut to_emit: Vec<(LogBatchEvent, ServiceRuntimeState)> = Vec::new();
                if let Ok(mut guard) = mgr_flush.inner.lock() {
                    for svc in &mut guard.services {
                        if !svc.pending_batch.is_empty() {
                            let lines = std::mem::take(&mut svc.pending_batch);
                            to_emit.push((
                                LogBatchEvent {
                                    service_id: svc.config.id.clone(),
                                    lines,
                                },
                                svc.runtime.clone(),
                            ));
                        }
                    }
                }
                for (batch, runtime) in to_emit {
                    mgr_flush.emit_event("process:logBatch", batch);
                    mgr_flush.broadcast_runtime(&runtime);
                }
            }
        });

        // 3000ms process tree & port poller
        let mgr_poll = Arc::clone(manager);
        thread::spawn(move || {
            let (lock, cvar) = &*mgr_poll.poll_kick;
            while !mgr_poll.shutdown.load(Ordering::SeqCst) {
                let _ = mgr_poll.wait_poll_interval(lock, cvar);
                if mgr_poll.shutdown.load(Ordering::SeqCst) {
                    break;
                }
                mgr_poll.refresh_process_tree_and_ports();
            }
        });
    }

    fn wait_poll_interval(&self, lock: &Mutex<bool>, cvar: &Condvar) {
        if let Ok(mut guard) = lock.lock() {
            if !*guard {
                let Ok((g, _)) = cvar.wait_timeout(guard, Duration::from_millis(PROCESS_POLL_MS))
                else {
                    return;
                };
                guard = g;
            }
            *guard = false;
        }
    }

    fn kick_poller_after_delay(&self, delay_ms: u64) {
        let kick = Arc::clone(&self.poll_kick);
        let shutdown = Arc::clone(&self.shutdown);
        thread::spawn(move || {
            thread::sleep(Duration::from_millis(delay_ms));
            if shutdown.load(Ordering::SeqCst) {
                return;
            }
            let (lock, cvar) = &*kick;
            if let Ok(mut guard) = lock.lock() {
                *guard = true;
                cvar.notify_all();
            }
        });
    }

    fn refresh_process_tree_and_ports(&self) {
        let active: Vec<(String, u64, u32, Vec<u32>)> = {
            let Ok(guard) = self.inner.lock() else {
                return;
            };
            guard
                .services
                .iter()
                .filter_map(|s| {
                    if s.config.kind == ProcessKind::Task {
                        return None;
                    }
                    let pid = s.runtime.pid?;
                    if s.active_run
                        && !s.stop_requested
                        && matches!(
                            s.runtime.status,
                            ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
                        )
                    {
                        Some((s.config.id.clone(), s.generation, pid, s.runtime.child_pids.clone()))
                    } else {
                        None
                    }
                })
                .collect()
        };

        if active.is_empty() {
            return;
        }

        let (table, ports_by_pid) = if cfg!(windows) {
            thread::scope(|s| {
                let h_table = s.spawn(get_process_table);
                let h_ports = s.spawn(|| get_listening_ports_by_pid(None));
                (h_table.join().unwrap_or(None), h_ports.join().unwrap_or(None))
            })
        } else {
            let table = get_process_table();
            let mut our_pids: Vec<u32> = Vec::new();
            for (_, _, root_pid, fallback_kids) in &active {
                our_pids.push(*root_pid);
                if let Some(ref tbl) = table {
                    our_pids.extend(collect_descendants(tbl, *root_pid));
                } else {
                    our_pids.extend(fallback_kids.iter().copied());
                }
            }
            let ports = get_listening_ports_by_pid(Some(&our_pids));
            (table, ports)
        };

        let mut updated_runtimes = Vec::new();
        if let Ok(mut guard) = self.inner.lock() {
            for (svc_id, gen, root_pid, fallback_kids) in active {
                let Some(svc) = guard
                    .services
                    .iter_mut()
                    .find(|s| s.config.id == svc_id && s.generation == gen && s.active_run && !s.stop_requested)
                else {
                    continue;
                };

                let descendants = if let Some(ref tbl) = table {
                    collect_descendants(tbl, root_pid)
                } else {
                    fallback_kids
                };

                let detected_ports = if let Some(ref port_map) = ports_by_pid {
                    let mut port_set = HashSet::new();
                    for pid in std::iter::once(root_pid).chain(descendants.iter().copied()) {
                        if let Some(ps) = port_map.get(&pid) {
                            port_set.extend(ps.iter().copied());
                        }
                    }
                    let mut list: Vec<u16> = port_set.into_iter().collect();
                    list.sort_unstable();
                    list
                } else {
                    svc.runtime.detected_ports.clone()
                };

                if descendants != svc.runtime.child_pids || detected_ports != svc.runtime.detected_ports {
                    svc.runtime.child_pids = descendants;
                    svc.runtime.detected_ports = detected_ports;
                    updated_runtimes.push(svc.runtime.clone());
                }
            }
        }

        for rt in updated_runtimes {
            self.broadcast_runtime(&rt);
        }
    }

    fn resolve_loaded_cwd(storage: &ConfigStorageState, raw_cwd: &str) -> String {
        let trimmed = raw_cwd.trim();
        let pb = Path::new(trimmed);
        if storage.mode == StorageMode::Workspace && !pb.is_absolute() {
            if let Some(ref root) = storage.workspace_root {
                return resolve_abs(&Path::new(root).join(pb))
                    .to_string_lossy()
                    .into_owned();
            }
        }
        trimmed.to_owned()
    }

    fn serialize_saved_cwd(storage: &ConfigStorageState, abs_cwd: &str) -> String {
        if storage.mode != StorageMode::Workspace {
            return abs_cwd.to_owned();
        }
        if let Some(ref root) = storage.workspace_root {
            relativize_cwd(abs_cwd, root)
        } else {
            abs_cwd.to_owned()
        }
    }

    fn resolve_loaded_path(storage: &ConfigStorageState, raw_path: &str) -> Option<String> {
        let trimmed = raw_path.trim();
        if trimmed.is_empty() {
            return None;
        }
        let pb = Path::new(trimmed);
        if storage.mode == StorageMode::Workspace && !pb.is_absolute() {
            if let Some(ref root) = storage.workspace_root {
                return Some(
                    resolve_abs(&Path::new(root).join(pb))
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
        Some(trimmed.to_owned())
    }

    fn serialize_saved_path(storage: &ConfigStorageState, abs_path: &str) -> String {
        if storage.mode != StorageMode::Workspace {
            return abs_path.to_owned();
        }
        if let Some(ref root) = storage.workspace_root {
            relativize_cwd(abs_path, root)
        } else {
            abs_path.to_owned()
        }
    }

    fn default_task_cwd(storage: &ConfigStorageState, script_path: Option<&str>) -> String {
        if storage.mode == StorageMode::Workspace {
            if let Some(ref root) = storage.workspace_root {
                if !root.trim().is_empty() {
                    return root.clone();
                }
            }
        }
        if let Some(sp) = script_path {
            if let Some(parent) = Path::new(sp).parent() {
                let parent_str = parent.to_string_lossy();
                if !parent_str.trim().is_empty() {
                    return parent_str.into_owned();
                }
            }
        }
        ".".to_owned()
    }

    fn load_configs_locked(inner: &mut ProcessManagerInner) {
        inner.services.clear();
        inner.storage_state.load_warning = None;
        inner.config_save_blocked = false;

        let file_path = PathBuf::from(&inner.storage_state.config_file_path);
        if !file_path.is_file() {
            return;
        }

        let raw = match fs::read_to_string(&file_path) {
            Ok(s) => s,
            Err(e) => {
                let backup = backup_unreadable_file(&file_path);
                inner.config_save_blocked = backup.is_none();
                inner.storage_state.load_warning = Some(match backup {
                    Some(b) => format!(
                        "Could not read {} ({}). A copy was saved to {}.",
                        file_path.display(),
                        e,
                        b
                    ),
                    None => format!(
                        "Could not read {} ({}). Fix the file before making changes, or they will overwrite it.",
                        file_path.display(),
                        e
                    ),
                });
                return;
            }
        };

        let list = match parse_config_array(&raw) {
            Ok(l) => l,
            Err(reason) => {
                let backup = backup_unreadable_file(&file_path);
                inner.config_save_blocked = backup.is_none();
                inner.storage_state.load_warning = Some(match backup {
                    Some(b) => format!(
                        "Could not read {} ({}). A copy was saved to {}.",
                        file_path.display(),
                        reason,
                        b
                    ),
                    None => format!(
                        "Could not read {} ({}). Fix the file before making changes, or they will overwrite it.",
                        file_path.display(),
                        reason
                    ),
                });
                return;
            }
        };

        for mut cfg in list {
            let has_script = cfg
                .script_path
                .as_deref()
                .map(|sp| !sp.trim().is_empty())
                .unwrap_or(false);
            if cfg.id.is_empty()
                || cfg.name.is_empty()
                || (cfg.command.trim().is_empty() && !has_script)
            {
                continue;
            }
            if let Some(sp) = cfg.script_path.take() {
                cfg.script_path = Self::resolve_loaded_path(&inner.storage_state, &sp);
            }
            if cfg.cwd.trim().is_empty() {
                if cfg.kind == ProcessKind::Task {
                    cfg.cwd = Self::default_task_cwd(
                        &inner.storage_state,
                        cfg.script_path.as_deref(),
                    );
                } else {
                    continue;
                }
            } else {
                cfg.cwd = Self::resolve_loaded_cwd(&inner.storage_state, &cfg.cwd);
            }
            inner.services.push(ManagedService::new(cfg));
        }
    }

    fn save_configs_locked(&self, inner: &mut ProcessManagerInner) {
        if inner.config_save_blocked {
            self.emit_event(
                "app:error",
                "Changes were not saved: the config file could not be read and no backup of it could be made."
                    .to_owned(),
            );
            return;
        }

        for (idx, svc) in inner.services.iter_mut().enumerate() {
            svc.config.order = Some(idx as u32);
        }

        let configs: Vec<ServiceConfig> = inner
            .services
            .iter()
            .map(|s| {
                let mut c = s.config.clone();
                c.cwd = Self::serialize_saved_cwd(&inner.storage_state, &c.cwd);
                if let Some(sp) = c.script_path.take() {
                    let trimmed = sp.trim();
                    if trimmed.is_empty() {
                        c.script_path = None;
                    } else {
                        c.script_path = Some(Self::serialize_saved_path(
                            &inner.storage_state,
                            trimmed,
                        ));
                    }
                }
                c
            })
            .collect();

        let serialized = if inner.storage_state.mode == StorageMode::Workspace {
            serde_json::to_string_pretty(&StoredConfigFileObject {
                version: 1,
                services: configs,
            })
        } else {
            serde_json::to_string_pretty(&configs)
        };

        let content = match serialized {
            Ok(c) => c,
            Err(e) => {
                self.emit_event("app:error", format!("Failed to serialize configs: {}", e));
                return;
            }
        };

        if let Err(reason) =
            write_file_atomic(Path::new(&inner.storage_state.config_file_path), &content)
        {
            self.emit_event(
                "app:error",
                format!(
                    "Could not save {}: {}",
                    inner.storage_state.config_file_path, reason
                ),
            );
        }
    }

    pub fn get_snapshots(&self) -> Vec<ServiceSnapshot> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        guard
            .services
            .iter()
            .map(|s| ServiceSnapshot {
                config: s.config.clone(),
                runtime: s.runtime.clone(),
            })
            .collect()
    }

    pub fn get_storage_state(&self) -> ConfigStorageState {
        let Ok(guard) = self.inner.lock() else {
            return ConfigStorageState {
                mode: StorageMode::Global,
                workspace_root: None,
                config_file_path: String::new(),
                recent_workspaces: Vec::new(),
                load_warning: None,
            };
        };
        guard.storage_state.clone()
    }

    pub fn get_logs(&self, service_id: &str) -> Vec<LogLine> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let Some(svc) = guard.services.iter().find(|s| s.config.id == service_id) else {
            return Vec::new();
        };
        let len = svc.logs.len();
        let start = len.saturating_sub(MAX_LOG_LINES);
        svc.logs[start..].to_vec()
    }

    pub fn get_pty_history(&self, service_id: &str) -> Vec<PtyChunk> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let Some(svc) = guard.services.iter().find(|s| s.config.id == service_id) else {
            return Vec::new();
        };
        svc.pty_chunks.iter().cloned().collect()
    }

    pub fn get_running_count(&self) -> usize {
        let Ok(guard) = self.inner.lock() else {
            return 0;
        };
        guard
            .services
            .iter()
            .filter(|s| {
                matches!(
                    s.runtime.status,
                    ServiceStatus::Running | ServiceStatus::Starting | ServiceStatus::Stopping
                )
            })
            .count()
    }

    pub fn switch_to_global(&self) -> WorkspaceSwitchResult {
        if self.get_running_count() > 0 {
            self.stop_all(false);
        }
        let (storage, snapshots) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.storage_state = ConfigStorageState {
                mode: StorageMode::Global,
                workspace_root: None,
                config_file_path: guard.global_config_path.to_string_lossy().into_owned(),
                recent_workspaces: guard.storage_state.recent_workspaces.clone(),
                load_warning: None,
            };
            save_settings(&guard.settings_path, &guard.storage_state);
            Self::load_configs_locked(&mut guard);
            let snaps: Vec<ServiceSnapshot> = guard
                .services
                .iter()
                .map(|s| ServiceSnapshot {
                    config: s.config.clone(),
                    runtime: s.runtime.clone(),
                })
                .collect();
            (guard.storage_state.clone(), snaps)
        };
        self.broadcast_configs_changed(&snapshots);
        self.broadcast_storage_changed(&storage);
        WorkspaceSwitchResult {
            storage,
            services: snapshots,
            created_new_file: false,
        }
    }

    fn workspace_config_path(root: &Path) -> PathBuf {
        let current = root.join(WORKSPACE_CONFIG_FILENAME);
        if current.exists() {
            return current;
        }
        let legacy = root.join(LEGACY_WORKSPACE_CONFIG_FILENAME);
        if legacy.exists() {
            return legacy;
        }
        current
    }

    pub fn open_workspace(&self, folder_path: &str) -> Result<WorkspaceSwitchResult, String> {
        let resolved_root = resolve_abs(Path::new(folder_path));
        if !resolved_root.exists() {
            return Err(format!(
                "Workspace folder does not exist: {}",
                resolved_root.display()
            ));
        }
        if self.get_running_count() > 0 {
            self.stop_all(false);
        }

        let root_str = resolved_root.to_string_lossy().into_owned();
        let config_file_path = Self::workspace_config_path(&resolved_root);
        let created_new_file = !config_file_path.exists();

        let (storage, snapshots) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let recent = merge_recent_workspaces(&guard.storage_state.recent_workspaces, &root_str);
            guard.storage_state = ConfigStorageState {
                mode: StorageMode::Workspace,
                workspace_root: Some(root_str),
                config_file_path: config_file_path.to_string_lossy().into_owned(),
                recent_workspaces: recent,
                load_warning: None,
            };
            save_settings(&guard.settings_path, &guard.storage_state);

            if created_new_file {
                guard.services.clear();
                guard.config_save_blocked = false;
                self.save_configs_locked(&mut guard);
            } else {
                Self::load_configs_locked(&mut guard);
            }
            let snaps: Vec<ServiceSnapshot> = guard
                .services
                .iter()
                .map(|s| ServiceSnapshot {
                    config: s.config.clone(),
                    runtime: s.runtime.clone(),
                })
                .collect();
            (guard.storage_state.clone(), snaps)
        };

        self.broadcast_configs_changed(&snapshots);
        self.broadcast_storage_changed(&storage);
        Ok(WorkspaceSwitchResult {
            storage,
            services: snapshots,
            created_new_file,
        })
    }

    pub fn save_copy_to_workspace(&self, folder_path: &str) -> Result<WorkspaceSwitchResult, String> {
        let resolved_root = resolve_abs(Path::new(folder_path));
        if !resolved_root.exists() {
            return Err(format!(
                "Workspace folder does not exist: {}",
                resolved_root.display()
            ));
        }
        if self.get_running_count() > 0 {
            self.stop_all(false);
        }

        let root_str = resolved_root.to_string_lossy().into_owned();
        let config_file_path = Self::workspace_config_path(&resolved_root);

        let (storage, snapshots) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let current_configs: Vec<ServiceConfig> =
                guard.services.iter().map(|s| s.config.clone()).collect();
            let recent = merge_recent_workspaces(&guard.storage_state.recent_workspaces, &root_str);
            guard.storage_state = ConfigStorageState {
                mode: StorageMode::Workspace,
                workspace_root: Some(root_str),
                config_file_path: config_file_path.to_string_lossy().into_owned(),
                recent_workspaces: recent,
                load_warning: None,
            };
            save_settings(&guard.settings_path, &guard.storage_state);

            guard.services.clear();
            for cfg in current_configs {
                guard.services.push(ManagedService::new(cfg));
            }
            guard.config_save_blocked = false;
            self.save_configs_locked(&mut guard);
            let snaps: Vec<ServiceSnapshot> = guard
                .services
                .iter()
                .map(|s| ServiceSnapshot {
                    config: s.config.clone(),
                    runtime: s.runtime.clone(),
                })
                .collect();
            (guard.storage_state.clone(), snaps)
        };

        self.broadcast_configs_changed(&snapshots);
        self.broadcast_storage_changed(&storage);
        Ok(WorkspaceSwitchResult {
            storage,
            services: snapshots,
            created_new_file: false,
        })
    }

    pub fn remove_recent_workspace(&self, folder_path: &str) -> ConfigStorageState {
        let resolved = resolve_abs(Path::new(folder_path))
            .to_string_lossy()
            .into_owned();
        let storage = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .storage_state
                .recent_workspaces
                .retain(|p| !same_path(p, &resolved));
            save_settings(&guard.settings_path, &guard.storage_state);
            guard.storage_state.clone()
        };
        self.broadcast_storage_changed(&storage);
        storage
    }

    pub fn upsert_service(&self, input: UpsertServiceInput) -> ServiceSnapshot {
        let (snap, runtime_opt, snaps) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let existing_idx = input
                .id
                .as_ref()
                .and_then(|id| guard.services.iter().position(|s| &s.config.id == id));

            let id = existing_idx
                .map(|i| guard.services[i].config.id.clone())
                .unwrap_or_else(new_uuid_v4);

            let fallback_order = existing_idx
                .and_then(|i| guard.services[i].config.order)
                .unwrap_or(guard.services.len() as u32);
            let existing_kind = existing_idx
                .map(|i| guard.services[i].config.kind)
                .unwrap_or(ProcessKind::Service);
            let existing_shell = existing_idx
                .map(|i| guard.services[i].config.shell)
                .unwrap_or(ShellKind::Auto);
            let kind = input.kind.unwrap_or(existing_kind);
            let mut cwd = input.cwd.trim().to_owned();
            let script_path = input
                .script_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|sp| {
                    let pb = Path::new(sp);
                    if pb.is_absolute() {
                        normalize_components(pb).to_string_lossy().into_owned()
                    } else if guard.storage_state.mode == StorageMode::Workspace {
                        if let Some(ref root) = guard.storage_state.workspace_root {
                            return resolve_abs(&Path::new(root).join(pb))
                                .to_string_lossy()
                                .into_owned();
                        }
                        sp.to_owned()
                    } else if !cwd.is_empty() {
                        resolve_abs(&Path::new(&cwd).join(pb))
                            .to_string_lossy()
                            .into_owned()
                    } else {
                        sp.to_owned()
                    }
                });
            if cwd.is_empty() && kind == ProcessKind::Task {
                cwd = Self::default_task_cwd(&guard.storage_state, script_path.as_deref());
            }

            let cfg = ServiceConfig {
                id,
                name: input.name.trim().to_owned(),
                group: input
                    .group
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Default")
                    .to_owned(),
                service_type: input.service_type.unwrap_or(ServiceType::Shell),
                command: input.command.trim().to_owned(),
                cwd,
                env: input.env.filter(|m| !m.is_empty()),
                ports: input.ports.filter(|p| !p.is_empty()),
                ready_pattern: input
                    .ready_pattern
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                startup_delay_ms: input.startup_delay_ms,
                auto_scroll_default: Some(input.auto_scroll_default.unwrap_or(true)),
                order: Some(input.order.unwrap_or(fallback_order)),
                kind,
                description: input
                    .description
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned),
                shell: input.shell.unwrap_or(existing_shell),
                script_path,
                stdin_template: input
                    .stdin_template
                    .filter(|s| !s.trim().is_empty()),
                confirm_before_run: input.confirm_before_run,
                dangerous: input.dangerous,
                clear_logs_on_run: input.clear_logs_on_run,
            };

            let (snap, rt_opt) = if let Some(idx) = existing_idx {
                let svc = &mut guard.services[idx];
                svc.config = cfg;
                svc.ready_regex = compile_ready_regex(svc.config.ready_pattern.as_deref());
                (
                    ServiceSnapshot {
                        config: svc.config.clone(),
                        runtime: svc.runtime.clone(),
                    },
                    Some(svc.runtime.clone()),
                )
            } else {
                let managed = ManagedService::new(cfg);
                let snap = ServiceSnapshot {
                    config: managed.config.clone(),
                    runtime: managed.runtime.clone(),
                };
                guard.services.push(managed);
                (snap, None)
            };

            self.save_configs_locked(&mut guard);
            let snaps: Vec<ServiceSnapshot> = guard
                .services
                .iter()
                .map(|s| ServiceSnapshot {
                    config: s.config.clone(),
                    runtime: s.runtime.clone(),
                })
                .collect();
            (snap, rt_opt, snaps)
        };

        if let Some(rt) = runtime_opt {
            self.broadcast_runtime(&rt);
        }
        self.broadcast_configs_changed(&snaps);
        snap
    }

    pub fn delete_service(&self, service_id: &str) {
        let active = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .services
                .iter()
                .find(|s| s.config.id == service_id)
                .map(|s| s.active_run)
                .unwrap_or(false)
        };
        if active {
            self.stop_service(service_id, true);
        }
        let snaps = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard.services.retain(|s| s.config.id != service_id);
            self.save_configs_locked(&mut guard);
            guard
                .services
                .iter()
                .map(|s| ServiceSnapshot {
                    config: s.config.clone(),
                    runtime: s.runtime.clone(),
                })
                .collect::<Vec<_>>()
        };
        self.broadcast_configs_changed(&snaps);
    }

    pub fn reorder_service(
        &self,
        dragged_id: &str,
        target_id: &str,
        position: &str,
    ) -> Vec<ServiceSnapshot> {
        if dragged_id == target_id {
            return self.get_snapshots();
        }
        let snaps = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(from_idx) = guard.services.iter().position(|s| s.config.id == dragged_id)
            else {
                return guard
                    .services
                    .iter()
                    .map(|s| ServiceSnapshot {
                        config: s.config.clone(),
                        runtime: s.runtime.clone(),
                    })
                    .collect();
            };
            if !guard.services.iter().any(|s| s.config.id == target_id) {
                return guard
                    .services
                    .iter()
                    .map(|s| ServiceSnapshot {
                        config: s.config.clone(),
                        runtime: s.runtime.clone(),
                    })
                    .collect();
            }

            let mut dragged = guard.services.remove(from_idx);
            let Some(target_new_idx) = guard.services.iter().position(|s| s.config.id == target_id)
            else {
                guard.services.insert(from_idx, dragged);
                return guard
                    .services
                    .iter()
                    .map(|s| ServiceSnapshot {
                        config: s.config.clone(),
                        runtime: s.runtime.clone(),
                    })
                    .collect();
            };

            dragged.config.group = guard.services[target_new_idx].config.group.clone();
            let insert_idx = if position == "before" {
                target_new_idx
            } else {
                target_new_idx + 1
            };
            guard.services.insert(insert_idx, dragged);

            self.save_configs_locked(&mut guard);
            guard
                .services
                .iter()
                .map(|s| ServiceSnapshot {
                    config: s.config.clone(),
                    runtime: s.runtime.clone(),
                })
                .collect::<Vec<_>>()
        };
        self.broadcast_configs_changed(&snaps);
        snaps
    }

    pub fn import_configs(
        &self,
        configs: Vec<ServiceConfig>,
        replace_all: bool,
    ) -> Vec<ServiceSnapshot> {
        if replace_all {
            let snaps = {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                guard.services.retain(|s| s.active_run);
                self.save_configs_locked(&mut guard);
                guard
                    .services
                    .iter()
                    .map(|s| ServiceSnapshot {
                        config: s.config.clone(),
                        runtime: s.runtime.clone(),
                    })
                    .collect::<Vec<_>>()
            };
            self.broadcast_configs_changed(&snaps);
        }

        for raw in configs {
            let has_script = raw
                .script_path
                .as_deref()
                .map(|sp| !sp.trim().is_empty())
                .unwrap_or(false);
            if raw.name.trim().is_empty()
                || (raw.command.trim().is_empty() && !has_script)
                || (raw.cwd.trim().is_empty() && raw.kind != ProcessKind::Task)
            {
                continue;
            }
            let ports = raw
                .ports
                .map(|ps| ps.into_iter().filter(|&p| p > 0).collect::<Vec<_>>())
                .filter(|ps| !ps.is_empty());
            self.upsert_service(UpsertServiceInput {
                id: if replace_all { Some(raw.id) } else { None },
                name: raw.name,
                group: Some(raw.group),
                service_type: Some(raw.service_type),
                command: raw.command,
                cwd: raw.cwd,
                env: raw.env,
                ports,
                ready_pattern: raw.ready_pattern,
                startup_delay_ms: raw.startup_delay_ms,
                auto_scroll_default: raw.auto_scroll_default,
                order: None,
                kind: Some(raw.kind),
                description: raw.description,
                shell: Some(raw.shell),
                script_path: raw.script_path,
                stdin_template: raw.stdin_template,
                confirm_before_run: raw.confirm_before_run,
                dangerous: raw.dangerous,
                clear_logs_on_run: raw.clear_logs_on_run,
            });
        }
        self.get_snapshots()
    }

    pub fn export_configs_to_file(&self, file_path: &str) -> Result<bool, String> {
        let base_dir = Path::new(file_path)
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .to_string_lossy()
            .into_owned();

        let content = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let list: Vec<ServiceConfig> = guard
                .services
                .iter()
                .map(|s| {
                    let mut c = s.config.clone();
                    c.cwd = relativize_cwd(&c.cwd, &base_dir);
                    if let Some(sp) = c.script_path.as_deref() {
                        c.script_path = Some(relativize_cwd(sp, &base_dir));
                    }
                    c
                })
                .collect();
            if guard.storage_state.mode == StorageMode::Workspace {
                serde_json::to_string_pretty(&StoredConfigFileObject {
                    version: 1,
                    services: list,
                })
            } else {
                serde_json::to_string_pretty(&list)
            }
            .map_err(|e| format!("Failed to serialize configurations: {}", e))?
        };

        write_file_atomic(Path::new(file_path), &content)?;
        Ok(true)
    }

    pub fn import_configs_from_file(&self, file_path: &str) -> Result<Vec<ServiceSnapshot>, String> {
        let raw = fs::read_to_string(file_path)
            .map_err(|e| format!("Could not read {}: {}", file_path, e))?;
        let mut list = parse_config_array(&raw)
            .map_err(|_| "Selected JSON file is not a valid service configuration.".to_owned())?;

        let base_dir = Path::new(file_path).parent().unwrap_or_else(|| Path::new("."));
        for item in &mut list {
            let pb = Path::new(&item.cwd);
            if !item.cwd.is_empty() && !pb.is_absolute() {
                item.cwd = resolve_abs(&base_dir.join(pb))
                    .to_string_lossy()
                    .into_owned();
            }
            if let Some(sp) = item.script_path.as_ref() {
                let spb = Path::new(sp);
                if !sp.trim().is_empty() && !spb.is_absolute() {
                    item.script_path = Some(
                        resolve_abs(&base_dir.join(spb))
                            .to_string_lossy()
                            .into_owned(),
                    );
                }
            }
        }
        Ok(self.import_configs(list, false))
    }

    pub fn clear_logs(&self, service_id: &str) {
        let runtime = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(svc) = guard.services.iter_mut().find(|s| s.config.id == service_id) else {
                return;
            };
            svc.logs.clear();
            svc.pending_batch.clear();
            svc.pty_chunks.clear();
            svc.pty_total_bytes = 0;
            svc.active_error_block_id = None;
            svc.runtime.error_count = 0;
            svc.runtime.warn_count = 0;
            svc.runtime.line_count = 0;
            svc.runtime.clone()
        };
        self.emit_event(
            "process:logCleared",
            LogClearedEvent {
                service_id: service_id.to_owned(),
            },
        );
        self.broadcast_runtime(&runtime);
    }

    fn append_pty_text_locked(svc: &mut ManagedService, text: &str) -> PtyChunk {
        let chunk = PtyChunk {
            seq: NEXT_GLOBAL_LINE_SEQ.fetch_add(1, Ordering::SeqCst),
            data: text.to_owned(),
        };
        svc.pty_total_bytes += chunk.data.len();
        svc.pty_chunks.push_back(chunk.clone());
        while svc.pty_total_bytes > MAX_PTY_BYTES && svc.pty_chunks.len() > 1 {
            if let Some(dropped) = svc.pty_chunks.pop_front() {
                svc.pty_total_bytes = svc.pty_total_bytes.saturating_sub(dropped.data.len());
            }
        }
        chunk
    }

    fn emit_pty_chunk(&self, service_id: &str, chunk: PtyChunk) {
        self.emit_event(
            "process:ptyOutput",
            PtyOutputEvent {
                service_id: service_id.to_owned(),
                chunks: vec![chunk],
            },
        );
    }

    pub fn start_service(
        self: &Arc<Self>,
        service_id: &str,
        overrides: Option<RunOverrides>,
    ) -> Option<ServiceRuntimeState> {
        let overrides = overrides.unwrap_or_default();
        let mut emit_log_cleared = false;
        let (cfg, effective_command, effective_stdin, gen, exit_sig) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let svc = guard.services.iter_mut().find(|s| s.config.id == service_id)?;

            if svc.active_run
                && matches!(
                    svc.runtime.status,
                    ServiceStatus::Running | ServiceStatus::Starting
                )
            {
                return Some(svc.runtime.clone());
            }

            if svc.active_run && svc.runtime.status == ServiceStatus::Stopping {
                Self::append_system_line_locked(
                    svc,
                    "[processsangam] Still stopping the previous instance; start it again once it has stopped.",
                    false,
                );
                return Some(svc.runtime.clone());
            }

            if !Path::new(&svc.config.cwd).exists() {
                svc.runtime.status = ServiceStatus::Crashed;
                svc.runtime.exit_code = Some(-1);
                let msg = format!(
                    "[processsangam] Working directory does not exist: {}",
                    svc.config.cwd
                );
                let pty_chunk = if svc.config.kind == ProcessKind::Task {
                    Some(Self::append_pty_text_locked(
                        svc,
                        &format!("\x1b[31m{}\x1b[0m\r\n", msg),
                    ))
                } else {
                    Self::append_system_line_locked(svc, &msg, true);
                    None
                };
                let rt = svc.runtime.clone();
                drop(guard);
                if let Some(chunk) = pty_chunk {
                    self.emit_pty_chunk(service_id, chunk);
                }
                self.broadcast_runtime(&rt);
                return Some(rt);
            }

            let should_clear = svc
                .config
                .clear_logs_on_run
                .unwrap_or(svc.config.kind == ProcessKind::Task);
            if should_clear {
                svc.logs.clear();
                svc.pending_batch.clear();
                svc.pty_chunks.clear();
                svc.pty_total_bytes = 0;
                svc.active_error_block_id = None;
                svc.runtime.error_count = 0;
                svc.runtime.warn_count = 0;
                svc.runtime.line_count = 0;
                emit_log_cleared = true;
            }

            svc.generation = svc.generation.wrapping_add(1);
            let gen = svc.generation;
            let exit_sig = ExitSignal::new();
            svc.stop_requested = false;
            let wants_ready = svc.config.kind != ProcessKind::Task && svc.config.ready_pattern.is_some();
            svc.runtime.status = if wants_ready {
                ServiceStatus::Starting
            } else {
                ServiceStatus::Running
            };
            svc.runtime.started_at = Some(now_ms());
            svc.runtime.stopped_at = None;
            svc.runtime.exit_code = None;
            svc.runtime.child_pids.clear();
            svc.runtime.detected_ports.clear();
            svc.exit_signal = Some(exit_sig.clone());

            let effective_command = overrides
                .command
                .clone()
                .unwrap_or_else(|| svc.config.command.clone());
            let effective_stdin = overrides
                .stdin_input
                .clone()
                .or_else(|| svc.config.stdin_template.clone());
            (
                svc.config.clone(),
                effective_command,
                effective_stdin,
                gen,
                exit_sig,
            )
        };

        if emit_log_cleared {
            self.emit_event(
                "process:logCleared",
                LogClearedEvent {
                    service_id: service_id.to_owned(),
                },
            );
        }

        let script_path = cfg
            .script_path
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let display_cmd = match script_path {
            Some(sp) if effective_command.trim().is_empty() => sp.to_owned(),
            Some(sp) => format!("{} {}", sp, effective_command),
            None => effective_command.clone(),
        };

        let banner_chunk = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(svc) = guard
                .services
                .iter_mut()
                .find(|s| s.config.id == cfg.id && s.generation == gen)
            {
                let verb = if cfg.kind == ProcessKind::Task {
                    "Running"
                } else {
                    "Starting"
                };
                if cfg.kind == ProcessKind::Task {
                    let prefix = if svc.pty_chunks.is_empty() { "" } else { "\r\n" };
                    let banner = format!(
                        "{}\x1b[?25h\x1b[36m[processsangam] {} \"{}\" in {}\r\n> {}\x1b[0m\r\n",
                        prefix, verb, cfg.name, cfg.cwd, display_cmd
                    );
                    Some(Self::append_pty_text_locked(svc, &banner))
                } else {
                    let banner = format!(
                        "[processsangam] {} \"{}\" in {}\n> {}",
                        verb, cfg.name, cfg.cwd, display_cmd
                    );
                    Self::append_system_line_locked(svc, &banner, false);
                    None
                }
            } else {
                None
            }
        };
        if let Some(chunk) = banner_chunk {
            self.emit_pty_chunk(&cfg.id, chunk);
        }

        let spec = match build_launch_spec(&cfg, &effective_command) {
            Ok(spec) => spec,
            Err(err) => {
                let (rt_opt, err_chunk) = {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(svc) = guard
                        .services
                        .iter_mut()
                        .find(|s| s.config.id == cfg.id && s.generation == gen)
                    {
                        let msg = format!("[processsangam] Launch error: {}", err);
                        let chunk = if cfg.kind == ProcessKind::Task {
                            Some(Self::append_pty_text_locked(
                                svc,
                                &format!("\x1b[31m{}\x1b[0m\r\n", msg),
                            ))
                        } else {
                            Self::append_system_line_locked(svc, &msg, true);
                            None
                        };
                        svc.runtime.status = ServiceStatus::Crashed;
                        svc.runtime.exit_code = Some(-1);
                        svc.runtime.pid = None;
                        svc.runtime.child_pids.clear();
                        svc.runtime.detected_ports.clear();
                        svc.runtime.stopped_at = Some(now_ms());
                        svc.active_run = false;
                        svc.exit_signal = None;
                        (Some(svc.runtime.clone()), chunk)
                    } else {
                        (None, None)
                    }
                };
                if let Some(chunk) = err_chunk {
                    self.emit_pty_chunk(&cfg.id, chunk);
                }
                if let Some(ref r) = rt_opt {
                    self.broadcast_runtime(r);
                }
                return rt_opt;
            }
        };

        let base_env = SHELL_ENV_CACHE.get(load_login_shell_env);
        let stdin_payload = effective_stdin.filter(|s| !s.is_empty());

        if cfg.kind == ProcessKind::Task && stdin_payload.is_none() {
            return self.start_task_pty(&cfg, &spec, base_env, &overrides, gen, exit_sig);
        }

        let mut cmd = Command::new(&spec.program);
        cmd.args(&spec.args);
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);
        #[cfg(unix)]
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }

        cmd.current_dir(&cfg.cwd)
            .env_clear()
            .envs(base_env)
            .env("FORCE_COLOR", "1")
            .stdin(if stdin_payload.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        if let Some(ref extra_env) = cfg.env {
            cmd.envs(extra_env);
        }
        if let Some(ref extra_env) = overrides.env {
            cmd.envs(extra_env);
        }

        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(err) => {
                let (rt_opt, err_chunk) = {
                    let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                    if let Some(svc) = guard
                        .services
                        .iter_mut()
                        .find(|s| s.config.id == cfg.id && s.generation == gen)
                    {
                        let msg = format!("[processsangam] Spawn error: {}", err);
                        let chunk = if cfg.kind == ProcessKind::Task {
                            Some(Self::append_pty_text_locked(
                                svc,
                                &format!("\x1b[31m{}\x1b[0m\r\n", msg),
                            ))
                        } else {
                            Self::append_system_line_locked(svc, &msg, true);
                            None
                        };
                        svc.runtime.status = ServiceStatus::Crashed;
                        svc.runtime.pid = None;
                        svc.runtime.child_pids.clear();
                        svc.runtime.detected_ports.clear();
                        svc.runtime.stopped_at = Some(now_ms());
                        svc.active_run = false;
                        svc.exit_signal = None;
                        (Some(svc.runtime.clone()), chunk)
                    } else {
                        (None, None)
                    }
                };
                if let Some(chunk) = err_chunk {
                    self.emit_pty_chunk(&cfg.id, chunk);
                }
                if let Some(ref r) = rt_opt {
                    self.broadcast_runtime(r);
                }
                return rt_opt;
            }
        };

        let pid = child.id();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        if let Some(payload) = stdin_payload {
            if let Some(mut stdin_writer) = child.stdin.take() {
                thread::spawn(move || {
                    let data = if payload.ends_with('\n') {
                        payload
                    } else {
                        format!("{}\n", payload)
                    };
                    let _ = stdin_writer.write_all(data.as_bytes());
                    let _ = stdin_writer.flush();
                });
            }
        }

        let rt = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(svc) = guard
                .services
                .iter_mut()
                .find(|s| s.config.id == cfg.id && s.generation == gen)
            else {
                return None;
            };
            svc.active_run = true;
            svc.runtime.pid = Some(pid);
            svc.runtime.clone()
        };
        self.broadcast_runtime(&rt);

        if cfg.kind == ProcessKind::Task {
            if let Some(out) = stdout {
                self.spawn_piped_pty_reader(cfg.id.clone(), gen, out);
            }
            if let Some(err) = stderr {
                self.spawn_piped_pty_reader(cfg.id.clone(), gen, err);
            }
        } else {
            if let Some(out) = stdout {
                self.spawn_stream_reader(cfg.id.clone(), gen, out, LogStream::Stdout);
            }
            if let Some(err) = stderr {
                self.spawn_stream_reader(cfg.id.clone(), gen, err, LogStream::Stderr);
            }
        }
        self.spawn_exit_waiter(cfg.id.clone(), gen, child, exit_sig);
        if cfg.kind == ProcessKind::Service {
            self.kick_poller_after_delay(1200);
        }

        Some(rt)
    }

    fn start_task_pty(
        self: &Arc<Self>,
        cfg: &ServiceConfig,
        spec: &crate::shell_ops::LaunchSpec,
        base_env: &HashMap<String, String>,
        overrides: &RunOverrides,
        gen: u64,
        exit_sig: ExitSignal,
    ) -> Option<ServiceRuntimeState> {
        let pty_system = native_pty_system();
        let cols = overrides.cols.unwrap_or(120).max(2);
        let rows = overrides.rows.unwrap_or(32).max(2);

        let fail_launch = |msg: String| -> Option<ServiceRuntimeState> {
            let (rt_opt, err_chunk) = {
                let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(svc) = guard
                    .services
                    .iter_mut()
                    .find(|s| s.config.id == cfg.id && s.generation == gen)
                {
                    let chunk = Self::append_pty_text_locked(
                        svc,
                        &format!("\x1b[31m[processsangam] {}\x1b[0m\r\n", msg),
                    );
                    svc.runtime.status = ServiceStatus::Crashed;
                    svc.runtime.exit_code = Some(-1);
                    svc.runtime.pid = None;
                    svc.runtime.child_pids.clear();
                    svc.runtime.detected_ports.clear();
                    svc.runtime.stopped_at = Some(now_ms());
                    svc.active_run = false;
                    svc.exit_signal = None;
                    svc.pty_master = None;
                    svc.pty_writer = None;
                    svc.pty_killer = None;
                    (Some(svc.runtime.clone()), Some(chunk))
                } else {
                    (None, None)
                }
            };
            if let Some(chunk) = err_chunk {
                self.emit_pty_chunk(&cfg.id, chunk);
            }
            if let Some(ref r) = rt_opt {
                self.broadcast_runtime(r);
            }
            rt_opt
        };

        let pair = match pty_system.openpty(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        }) {
            Ok(p) => p,
            Err(e) => return fail_launch(format!("Failed to open PTY: {}", e)),
        };

        let mut cmd = CommandBuilder::new(&spec.program);
        cmd.args(&spec.args);
        cmd.cwd(&cfg.cwd);
        cmd.env_clear();
        for (k, v) in base_env {
            cmd.env(k, v);
        }
        cmd.env("FORCE_COLOR", "1");
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        if let Some(ref extra_env) = cfg.env {
            for (k, v) in extra_env {
                cmd.env(k, v);
            }
        }
        if let Some(ref extra_env) = overrides.env {
            for (k, v) in extra_env {
                cmd.env(k, v);
            }
        }

        let child = match pair.slave.spawn_command(cmd) {
            Ok(c) => c,
            Err(e) => return fail_launch(format!("Spawn error: {}", e)),
        };
        drop(pair.slave);

        let reader = match pair.master.try_clone_reader() {
            Ok(r) => r,
            Err(e) => return fail_launch(format!("Failed to attach PTY reader: {}", e)),
        };
        let writer = match pair.master.take_writer() {
            Ok(w) => w,
            Err(e) => return fail_launch(format!("Failed to attach PTY writer: {}", e)),
        };

        let pid = child.process_id();
        let killer = child.clone_killer();

        let rt = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(svc) = guard
                .services
                .iter_mut()
                .find(|s| s.config.id == cfg.id && s.generation == gen)
            else {
                return None;
            };
            svc.active_run = true;
            svc.runtime.pid = pid;
            svc.pty_master = Some(pair.master);
            svc.pty_writer = Some(writer);
            svc.pty_killer = Some(killer);
            svc.runtime.clone()
        };
        self.broadcast_runtime(&rt);

        self.spawn_pty_reader(cfg.id.clone(), gen, reader, false);
        self.spawn_pty_exit_waiter(cfg.id.clone(), gen, child, exit_sig);
        Some(rt)
    }

    fn spawn_piped_pty_reader<R: Read + Send + 'static>(
        self: &Arc<Self>,
        service_id: String,
        gen: u64,
        reader: R,
    ) {
        self.spawn_pty_reader(service_id, gen, reader, true);
    }

    fn spawn_pty_reader<R: Read + Send + 'static>(
        self: &Arc<Self>,
        service_id: String,
        gen: u64,
        mut reader: R,
        normalize_lf: bool,
    ) {
        let mgr = Arc::clone(self);
        thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut pending_utf8: Vec<u8> = Vec::new();
            let mut prev_was_cr = false;

            while !mgr.shutdown.load(Ordering::SeqCst) {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let mut text = decode_utf8_stream(&mut pending_utf8, &buf[..n]);
                        if text.is_empty() {
                            continue;
                        }
                        if normalize_lf {
                            text = normalize_crlf_for_xterm(&text, &mut prev_was_cr);
                        }
                        let chunk_opt = {
                            if let Ok(mut guard) = mgr.inner.lock() {
                                guard
                                    .services
                                    .iter_mut()
                                    .find(|s| s.config.id == service_id && s.generation == gen)
                                    .map(|svc| Self::append_pty_text_locked(svc, &text))
                            } else {
                                None
                            }
                        };
                        if let Some(chunk) = chunk_opt {
                            mgr.emit_pty_chunk(&service_id, chunk);
                        }
                    }
                }
            }

            if !pending_utf8.is_empty() {
                let mut text = String::from_utf8_lossy(&pending_utf8).into_owned();
                if normalize_lf {
                    text = normalize_crlf_for_xterm(&text, &mut prev_was_cr);
                }
                let chunk_opt = {
                    if let Ok(mut guard) = mgr.inner.lock() {
                        guard
                            .services
                            .iter_mut()
                            .find(|s| s.config.id == service_id && s.generation == gen)
                            .map(|svc| Self::append_pty_text_locked(svc, &text))
                    } else {
                        None
                    }
                };
                if let Some(chunk) = chunk_opt {
                    mgr.emit_pty_chunk(&service_id, chunk);
                }
            }
        });
    }

    fn spawn_pty_exit_waiter(
        self: &Arc<Self>,
        service_id: String,
        gen: u64,
        mut child: Box<dyn portable_pty::Child + Send + Sync>,
        exit_sig: ExitSignal,
    ) {
        let mgr = Arc::clone(self);
        thread::spawn(move || {
            let status = child.wait().ok();
            let code = status.as_ref().map(|s| {
                let c = s.exit_code() as i32;
                if c == 0 && !s.success() {
                    1
                } else {
                    c
                }
            });
            exit_sig.notify_exit(code);
            mgr.finalize_child_exit(&service_id, gen, code, None);
        });
    }

    fn spawn_stream_reader<R: std::io::Read + Send + 'static>(
        self: &Arc<Self>,
        service_id: String,
        gen: u64,
        reader: R,
        stream: LogStream,
    ) {
        let mgr = Arc::clone(self);
        thread::spawn(move || {
            let mut buf_reader = BufReader::new(reader);
            let mut buf = Vec::with_capacity(512);
            while !mgr.shutdown.load(Ordering::SeqCst) {
                buf.clear();
                match buf_reader.read_until(b'\n', &mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let raw_s = String::from_utf8_lossy(&buf);
                        for part in raw_s.split(&['\r', '\n'][..]) {
                            if part.is_empty() {
                                continue;
                            }
                            let mut ready_rt = None;
                            if let Ok(mut guard) = mgr.inner.lock() {
                                if let Some(svc) = guard
                                    .services
                                    .iter_mut()
                                    .find(|s| s.config.id == service_id && s.generation == gen)
                                {
                                    ready_rt = Self::ingest_line_locked(svc, part, stream, None);
                                }
                            }
                            if let Some(rt) = ready_rt {
                                mgr.broadcast_runtime(&rt);
                            }
                        }
                    }
                }
            }
        });
    }

    fn spawn_exit_waiter(
        self: &Arc<Self>,
        service_id: String,
        gen: u64,
        mut child: Child,
        exit_sig: ExitSignal,
    ) {
        let mgr = Arc::clone(self);
        thread::spawn(move || {
            let status = child.wait().ok();
            let code = status.as_ref().and_then(|s| s.code());
            let sig_str = status_signal_name(status.as_ref());
            exit_sig.notify_exit(code);
            mgr.finalize_child_exit(&service_id, gen, code, sig_str);
        });
    }

    fn finalize_child_exit(
        &self,
        service_id: &str,
        gen: u64,
        code: Option<i32>,
        signal_name: Option<String>,
    ) {
        let (batch_opt, pty_exit_chunk, rt_opt) = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(svc) = guard
                .services
                .iter_mut()
                .find(|s| s.config.id == service_id && s.generation == gen && s.active_run)
            else {
                return;
            };

            let was_stopped = svc.stop_requested;
            let stopped_at = now_ms();
            svc.active_run = false;
            svc.exit_signal = None;
            svc.pty_master = None;
            svc.pty_writer = None;
            svc.pty_killer = None;
            svc.runtime.pid = None;
            svc.runtime.child_pids.clear();
            svc.runtime.detected_ports.clear();
            svc.runtime.stopped_at = Some(stopped_at);
            svc.runtime.exit_code = Some(code.unwrap_or(if was_stopped { 0 } else { -1 }));
            svc.runtime.status = if was_stopped || code == Some(0) {
                ServiceStatus::Stopped
            } else {
                ServiceStatus::Crashed
            };

            let code_label = code
                .map(|c| c.to_string())
                .unwrap_or_else(|| "null".to_owned());
            let sig_label = signal_name
                .map(|s| format!(", signal={}", s))
                .unwrap_or_default();
            let dur_label = svc
                .runtime
                .started_at
                .map(|st| format!(", {:.2}s", stopped_at.saturating_sub(st) as f64 / 1000.0))
                .unwrap_or_default();
            let exit_msg = format!(
                "[processsangam] Process exited (code={}{}{})",
                code_label, sig_label, dur_label
            );

            let pty_chunk = if svc.config.kind == ProcessKind::Task {
                let rule = "────────────────────────────────────────────────────────────";
                let formatted = if svc.runtime.status == ServiceStatus::Crashed {
                    format!(
                        "\r\n\x1b[2;31m{}\x1b[0m\r\n\x1b[1;31m✗ Failed\x1b[0m\x1b[31m (exit {}{}{})\x1b[0m\x1b[?25l\r\n",
                        rule, code_label, sig_label, dur_label
                    )
                } else if was_stopped {
                    format!(
                        "\r\n\x1b[2;33m{}\x1b[0m\r\n\x1b[1;33m■ Stopped\x1b[0m\x1b[33m (exit {}{}{})\x1b[0m\x1b[?25l\r\n",
                        rule, code_label, sig_label, dur_label
                    )
                } else {
                    format!(
                        "\r\n\x1b[2;32m{}\x1b[0m\r\n\x1b[1;32m✓ Succeeded\x1b[0m\x1b[32m (exit {}{})\x1b[0m\x1b[?25l\r\n",
                        rule, code_label, dur_label
                    )
                };
                Some(Self::append_pty_text_locked(svc, &formatted))
            } else {
                Self::append_system_line_locked(
                    svc,
                    &exit_msg,
                    svc.runtime.status == ServiceStatus::Crashed,
                );
                None
            };

            let batch = if svc.pending_batch.is_empty() {
                None
            } else {
                Some(LogBatchEvent {
                    service_id: svc.config.id.clone(),
                    lines: std::mem::take(&mut svc.pending_batch),
                })
            };
            (batch, pty_chunk, Some(svc.runtime.clone()))
        };

        if let Some(chunk) = pty_exit_chunk {
            self.emit_pty_chunk(service_id, chunk);
        }
        if let Some(batch) = batch_opt {
            self.emit_event("process:logBatch", batch);
        }
        if let Some(rt) = rt_opt {
            self.broadcast_runtime(&rt);
        }
    }

    pub fn stop_service(&self, service_id: &str, force: bool) {
        let snap = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(svc) = guard.services.iter_mut().find(|s| s.config.id == service_id) else {
                return;
            };

            let root_pid = svc.runtime.pid;
            if !svc.active_run && root_pid.is_none() && svc.runtime.child_pids.is_empty() {
                if svc.runtime.status != ServiceStatus::Stopped {
                    svc.runtime.status = ServiceStatus::Stopped;
                    let rt = svc.runtime.clone();
                    drop(guard);
                    self.broadcast_runtime(&rt);
                }
                return;
            }

            svc.stop_requested = true;
            svc.runtime.status = ServiceStatus::Stopping;
            let pid_label = root_pid
                .map(|p| format!(" (PID {})", p))
                .unwrap_or_default();
            let force_label = if force { " [force]" } else { "" };
            let stop_msg = format!(
                "[processsangam] Stopping process{}{}...",
                pid_label, force_label
            );
            let pty_stop_chunk = if svc.config.kind == ProcessKind::Task {
                Some(Self::append_pty_text_locked(
                    svc,
                    &format!("\r\n\x1b[33m{}\x1b[0m\r\n", stop_msg),
                ))
            } else {
                Self::append_system_line_locked(svc, &stop_msg, false);
                None
            };
            let pty_killer = svc.pty_killer.as_ref().map(|k| k.clone_killer());

            let rt = svc.runtime.clone();
            let info = (
                svc.generation,
                svc.active_run,
                root_pid,
                svc.runtime.child_pids.clone(),
                svc.runtime.detected_ports.clone(),
                svc.exit_signal.clone(),
                pty_killer,
                pty_stop_chunk,
                rt.clone(),
            );
            drop(guard);
            if let Some(chunk) = info.7 {
                self.emit_pty_chunk(service_id, chunk);
            }
            self.broadcast_runtime(&rt);
            (info.0, info.1, info.2, info.3, info.4, info.5, info.6)
        };

        let (gen, active_run, root_pid, child_pids, ports, exit_signal, mut pty_killer) = snap;

        if cfg!(windows) {
            let mut known_pids: HashSet<u32> = child_pids.into_iter().filter(|&p| p > 0).collect();
            if let Some(rp) = root_pid.filter(|&p| p > 0) {
                known_pids.insert(rp);
            }

            let (table, ports_by_pid) = thread::scope(|s| {
                let h_table = s.spawn(get_process_table);
                let h_ports = s.spawn(|| {
                    if !ports.is_empty() {
                        get_listening_ports_by_pid(None)
                    } else {
                        None
                    }
                });
                let _h_kill = s.spawn(move || {
                    if let Some(ref mut k) = pty_killer {
                        let _ = k.kill();
                    }
                    if let Some(rp) = root_pid.filter(|&p| active_run && p > 0) {
                        let pid_str = rp.to_string();
                        let _ = build_hidden_cmd("taskkill", &["/PID", &pid_str, "/T", "/F"])
                            .output();
                    }
                });
                (h_table.join().unwrap_or(None), h_ports.join().unwrap_or(None))
            });

            if let Some(ref tbl) = table {
                let mut tree = known_pids;
                if let Some(rp) = root_pid.filter(|&p| p > 0) {
                    tree.extend(collect_descendants(tbl, rp));
                }
                let is_in_tree = |pid: u32| -> bool {
                    tbl.parent_of
                        .get(&pid)
                        .map(|parent| tree.contains(parent))
                        .unwrap_or(false)
                };

                let mut extra_pids: HashSet<u32> = HashSet::new();
                for &pid in &tree {
                    if Some(pid) != root_pid && is_in_tree(pid) {
                        extra_pids.insert(pid);
                    }
                }
                if let Some(ref pmap) = ports_by_pid {
                    for (&pid, pid_ports) in pmap {
                        if Some(pid) != root_pid
                            && ports.iter().any(|p| pid_ports.contains(p))
                            && is_in_tree(pid)
                        {
                            extra_pids.insert(pid);
                        }
                    }
                }
                if !extra_pids.is_empty() {
                    thread::scope(|s| {
                        for pid in extra_pids {
                            s.spawn(move || {
                                let pid_str = pid.to_string();
                                let _ =
                                    build_hidden_cmd("taskkill", &["/PID", &pid_str, "/T", "/F"])
                                        .output();
                            });
                        }
                    });
                }
            }

            if let Some(sig) = exit_signal {
                if !sig.wait_timeout(Duration::from_millis(900)) {
                    self.finalize_child_exit(service_id, gen, Some(0), None);
                }
            } else {
                self.mark_stopped_no_child(service_id, gen);
            }
            return;
        }

        // POSIX: process runs in its own session/process group.
        if !active_run {
            self.mark_stopped_no_child(service_id, gen);
            return;
        }

        #[cfg(unix)]
        {
            if force {
                if let Some(ref mut k) = pty_killer {
                    let _ = k.kill();
                }
            }
            if let Some(rp) = root_pid.filter(|&p| p > 0) {
                let first_sig = if force { libc::SIGKILL } else { libc::SIGTERM };
                if !signal_process_group(rp, first_sig) {
                    unsafe {
                        libc::kill(rp as libc::pid_t, first_sig);
                    }
                }
            }
            if let Some(sig) = exit_signal {
                let wait_ms = if force { 500 } else { 4000 };
                if !sig.wait_timeout(Duration::from_millis(wait_ms)) {
                    if let Some(ref mut k) = pty_killer {
                        let _ = k.kill();
                    }
                    if let Some(rp) = root_pid.filter(|&p| p > 0) {
                        if !signal_process_group(rp, libc::SIGKILL) {
                            unsafe {
                                libc::kill(rp as libc::pid_t, libc::SIGKILL);
                            }
                        }
                    }
                    if !sig.wait_timeout(Duration::from_millis(600)) {
                        self.finalize_child_exit(
                            service_id,
                            gen,
                            None,
                            Some("SIGKILL".to_owned()),
                        );
                    }
                }
            }
        }
    }

    fn mark_stopped_no_child(&self, service_id: &str, gen: u64) {
        let rt = {
            let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            let Some(svc) = guard
                .services
                .iter_mut()
                .find(|s| s.config.id == service_id && s.generation == gen)
            else {
                return;
            };
            svc.active_run = false;
            svc.pty_master = None;
            svc.pty_writer = None;
            svc.pty_killer = None;
            svc.runtime.pid = None;
            svc.runtime.child_pids.clear();
            svc.runtime.detected_ports.clear();
            svc.runtime.stopped_at = Some(now_ms());
            svc.runtime.status = ServiceStatus::Stopped;
            svc.runtime.clone()
        };
        self.broadcast_runtime(&rt);
    }

    pub fn kill_all_process_groups_sync(&self) {
        let (pids, killers): (Vec<u32>, Vec<Box<dyn ChildKiller + Send + Sync>>) = {
            let Ok(guard) = self.inner.lock() else {
                return;
            };
            let pids = guard
                .services
                .iter()
                .filter(|s| s.active_run)
                .filter_map(|s| s.runtime.pid)
                .collect();
            let killers = guard
                .services
                .iter()
                .filter(|s| s.active_run)
                .filter_map(|s| s.pty_killer.as_ref().map(|k| k.clone_killer()))
                .collect();
            (pids, killers)
        };
        for mut killer in killers {
            let _ = killer.kill();
        }
        if cfg!(windows) {
            for pid in pids {
                let pid_str = pid.to_string();
                let _ = build_hidden_cmd("taskkill", &["/PID", &pid_str, "/T", "/F"]).output();
            }
            return;
        }
        #[cfg(unix)]
        {
            for pid in pids {
                signal_process_group(pid, libc::SIGKILL);
            }
        }
    }

    pub fn restart_service(self: &Arc<Self>, service_id: &str) {
        self.stop_service(service_id, true);
        thread::sleep(Duration::from_millis(150));
        let _ = self.start_service(service_id, None);
    }

    pub fn pty_write(&self, service_id: &str, data: &str) -> Result<(), String> {
        if data.is_empty() {
            return Ok(());
        }
        let mut guard = self
            .inner
            .lock()
            .map_err(|_| "Process manager lock failed.".to_owned())?;
        let Some(svc) = guard.services.iter_mut().find(|s| s.config.id == service_id) else {
            return Err("Command not found.".to_owned());
        };
        if !svc.active_run {
            return Err("Process is not running.".to_owned());
        }
        let writer = svc
            .pty_writer
            .as_mut()
            .ok_or_else(|| "This process does not have an interactive terminal.".to_owned())?;
        writer
            .write_all(data.as_bytes())
            .map_err(|e| format!("Failed to write to terminal: {}", e))?;
        writer
            .flush()
            .map_err(|e| format!("Failed to flush terminal: {}", e))?;
        Ok(())
    }

    pub fn pty_resize(&self, service_id: &str, cols: u16, rows: u16) -> Result<(), String> {
        let guard = self
            .inner
            .lock()
            .map_err(|_| "Process manager lock failed.".to_owned())?;
        let Some(svc) = guard.services.iter().find(|s| s.config.id == service_id) else {
            return Ok(());
        };
        if let Some(ref master) = svc.pty_master {
            master
                .resize(PtySize {
                    rows: rows.max(2),
                    cols: cols.max(2),
                    pixel_width: 0,
                    pixel_height: 0,
                })
                .map_err(|e| format!("Failed to resize terminal: {}", e))?;
        }
        Ok(())
    }

    pub fn run_in_terminal(
        &self,
        service_id: &str,
        overrides: Option<RunOverrides>,
    ) -> ActionResult {
        let overrides = overrides.unwrap_or_default();
        let cfg = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            match guard.services.iter().find(|s| s.config.id == service_id) {
                Some(s) => s.config.clone(),
                None => {
                    return ActionResult {
                        ok: false,
                        error: Some("Command or service not found.".to_owned()),
                    }
                }
            }
        };
        let effective_command = overrides
            .command
            .clone()
            .unwrap_or_else(|| cfg.command.clone());
        let spec = match build_terminal_spec(&cfg, &effective_command) {
            Ok(spec) => spec,
            Err(err) => {
                return ActionResult {
                    ok: false,
                    error: Some(err),
                }
            }
        };
        let base_env = SHELL_ENV_CACHE.get(load_login_shell_env);
        let mut env_map = base_env.clone();
        if let Some(ref extra) = cfg.env {
            env_map.extend(extra.clone());
        }
        if let Some(ref extra) = overrides.env {
            env_map.extend(extra.clone());
        }
        launch_in_terminal(&cfg.cwd, &spec, &env_map)
    }

    pub fn start_group(self: &Arc<Self>, group_name: &str) {
        let items: Vec<(String, Option<u64>)> = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .services
                .iter()
                .filter(|s| {
                    s.config.group == group_name && s.config.kind == ProcessKind::Service
                })
                .map(|s| (s.config.id.clone(), s.config.startup_delay_ms))
                .collect()
        };

        for (id, delay) in items {
            let _ = self.start_service(&id, None);
            if let Some(ms) = delay.filter(|&d| d > 0) {
                thread::sleep(Duration::from_millis(ms));
            }
        }
    }

    pub fn stop_group(&self, group_name: &str) {
        let ids: Vec<String> = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .services
                .iter()
                .filter(|s| {
                    s.config.group == group_name
                        && s.config.kind == ProcessKind::Service
                        && s.active_run
                })
                .map(|s| s.config.id.clone())
                .collect()
        };
        thread::scope(|s| {
            for id in &ids {
                s.spawn(move || self.stop_service(id, false));
            }
        });
    }

    pub fn start_all(self: &Arc<Self>) {
        let items: Vec<(String, Option<u64>)> = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .services
                .iter()
                .filter(|s| s.config.kind == ProcessKind::Service)
                .map(|s| (s.config.id.clone(), s.config.startup_delay_ms))
                .collect()
        };

        for (id, delay) in items {
            let _ = self.start_service(&id, None);
            if let Some(ms) = delay.filter(|&d| d > 0) {
                thread::sleep(Duration::from_millis(ms));
            }
        }
    }

    pub fn stop_all(&self, force: bool) {
        self.stop_all_scoped(force, false);
    }

    pub fn stop_all_including_tasks(&self, force: bool) {
        self.stop_all_scoped(force, true);
    }

    fn stop_all_scoped(&self, force: bool, include_tasks: bool) {
        let ids: Vec<String> = {
            let guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
            guard
                .services
                .iter()
                .filter(|s| {
                    s.active_run
                        && (include_tasks || s.config.kind == ProcessKind::Service)
                })
                .map(|s| s.config.id.clone())
                .collect()
        };
        thread::scope(|s| {
            for id in &ids {
                s.spawn(move || self.stop_service(id, force));
            }
        });
    }

    pub fn kill_port(&self, port: u16) -> KillPortResult {
        if port == 0 {
            return KillPortResult {
                killed_pids: Vec::new(),
                error: None,
            };
        }
        let Some(ports_by_pid) = get_listening_ports_by_pid(None) else {
            return KillPortResult {
                killed_pids: Vec::new(),
                error: Some(if cfg!(windows) {
                    "Could not list listening ports (netstat failed).".to_owned()
                } else {
                    "Could not list listening ports: install lsof (or ss on Linux).".to_owned()
                }),
            };
        };

        let self_pid = std::process::id();
        let mut pids: HashSet<u32> = HashSet::new();
        for (pid, ports) in ports_by_pid {
            if pid <= 4 || pid == self_pid {
                continue;
            }
            if ports.contains(&port) {
                pids.insert(pid);
            }
        }

        let mut killed_pids = Vec::new();
        for pid in pids {
            if cfg!(windows) {
                let pid_str = pid.to_string();
                if let Ok(out) =
                    build_hidden_cmd("taskkill", &["/PID", &pid_str, "/T", "/F"]).output()
                {
                    if out.status.success() {
                        killed_pids.push(pid);
                    }
                }
            } else {
                #[cfg(unix)]
                {
                    let res = unsafe { libc::kill(pid as libc::pid_t, libc::SIGKILL) };
                    if res == 0 {
                        killed_pids.push(pid);
                    }
                }
            }
        }
        KillPortResult {
            killed_pids,
            error: None,
        }
    }

    fn append_system_line_locked(svc: &mut ManagedService, text: &str, is_error: bool) {
        let forced = if is_error {
            Some(LogLevel::Error)
        } else {
            Some(LogLevel::System)
        };
        for part in text.split('\n') {
            let clean = part.strip_suffix('\r').unwrap_or(part);
            let _ = Self::ingest_line_locked(svc, clean, LogStream::System, forced);
        }
    }

    fn ingest_line_locked(
        svc: &mut ManagedService,
        raw_input: &str,
        stream: LogStream,
        forced_level: Option<LogLevel>,
    ) -> Option<ServiceRuntimeState> {
        let now = now_ms();
        let parsed = parse_ansi_line(raw_input);
        let level = forced_level.unwrap_or_else(|| classify_log_level(&parsed.raw, stream));

        let mut is_error_start = false;
        let mut error_block_id: Option<u64> = None;

        if level == LogLevel::Error {
            let continuation = svc.active_error_block_id.is_some()
                && now.saturating_sub(svc.last_error_at) < 1500
                && (is_stack_trace_continuation(&parsed.raw) || stream == LogStream::Stderr);

            if continuation {
                error_block_id = svc.active_error_block_id;
            } else {
                is_error_start = true;
                let id = svc.next_error_block_id;
                svc.next_error_block_id += 1;
                svc.active_error_block_id = Some(id);
                svc.runtime.error_count += 1;
                error_block_id = Some(id);
            }
            svc.last_error_at = now;
        } else if svc.active_error_block_id.is_some()
            && now.saturating_sub(svc.last_error_at) < 1500
            && is_stack_trace_continuation(&parsed.raw)
        {
            error_block_id = svc.active_error_block_id;
            svc.last_error_at = now;
        } else {
            svc.active_error_block_id = None;
        }

        if level == LogLevel::Warn {
            svc.runtime.warn_count += 1;
        }

        let mut became_running = None;
        if svc.runtime.status == ServiceStatus::Starting {
            if let Some(ref re) = svc.ready_regex {
                if re.is_match(&parsed.raw) {
                    svc.runtime.status = ServiceStatus::Running;
                    became_running = Some(svc.runtime.clone());
                }
            }
        }

        let id = svc.next_line_id;
        svc.next_line_id += 1;
        let seq = NEXT_GLOBAL_LINE_SEQ.fetch_add(1, Ordering::Relaxed);

        let line = LogLine {
            id,
            seq,
            service_id: svc.config.id.clone(),
            timestamp: now,
            stream,
            level,
            raw: parsed.raw,
            spans: parsed.spans,
            is_error_start: if is_error_start { Some(true) } else { None },
            error_block_id,
        };

        svc.logs.push(line.clone());
        if svc.logs.len() > MAX_LOG_LINES + LOG_TRIM_CHUNK {
            let excess = svc.logs.len() - MAX_LOG_LINES;
            svc.logs.drain(0..excess);
        }
        svc.runtime.line_count = svc.logs.len();
        svc.pending_batch.push(line);

        became_running
    }
}

#[cfg(unix)]
fn status_signal_name(status: Option<&std::process::ExitStatus>) -> Option<String> {
    use std::os::unix::process::ExitStatusExt;
    status.and_then(|s| s.signal()).map(|sig| match sig {
        libc::SIGKILL => "SIGKILL".to_owned(),
        libc::SIGTERM => "SIGTERM".to_owned(),
        libc::SIGINT => "SIGINT".to_owned(),
        other => format!("SIG{}", other),
    })
}

#[cfg(not(unix))]
fn status_signal_name(_status: Option<&std::process::ExitStatus>) -> Option<String> {
    None
}

fn load_settings(settings_path: &Path) -> AppSettingsFile {
    let default = AppSettingsFile {
        mode: StorageMode::Global,
        workspace_root: None,
        recent_workspaces: Vec::new(),
    };
    let Ok(raw) = fs::read_to_string(settings_path) else {
        return default;
    };
    let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&raw) else {
        return default;
    };
    let mode = if parsed.get("mode").and_then(|v| v.as_str()) == Some("workspace") {
        StorageMode::Workspace
    } else {
        StorageMode::Global
    };
    let workspace_root = parsed
        .get("workspaceRoot")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(|s| resolve_abs(Path::new(s)).to_string_lossy().into_owned());
    let recent_workspaces = parsed
        .get("recentWorkspaces")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| resolve_abs(Path::new(s)).to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();

    AppSettingsFile {
        mode,
        workspace_root,
        recent_workspaces,
    }
}

fn save_settings(settings_path: &Path, state: &ConfigStorageState) {
    let payload = AppSettingsFile {
        mode: state.mode,
        workspace_root: state.workspace_root.clone(),
        recent_workspaces: state.recent_workspaces.clone(),
    };
    if let Ok(json) = serde_json::to_string_pretty(&payload) {
        let _ = write_file_atomic(settings_path, &json);
    }
}

fn resolve_initial_storage_state(
    settings_path: &Path,
    global_config_path: &Path,
    initial_workspace_root: Option<PathBuf>,
) -> ConfigStorageState {
    let settings = load_settings(settings_path);
    let mut mode = settings.mode;
    let mut workspace_root = settings.workspace_root;
    let mut recent_workspaces = settings.recent_workspaces;

    if let Some(init_root) = initial_workspace_root {
        if init_root.exists() {
            let resolved = resolve_abs(&init_root).to_string_lossy().into_owned();
            mode = StorageMode::Workspace;
            workspace_root = Some(resolved.clone());
            recent_workspaces = merge_recent_workspaces(&recent_workspaces, &resolved);
        }
    } else if mode == StorageMode::Workspace {
        let valid = workspace_root
            .as_ref()
            .map(|r| Path::new(r).exists())
            .unwrap_or(false);
        if !valid {
            mode = StorageMode::Global;
            workspace_root = None;
        }
    }

    let config_file_path = if mode == StorageMode::Workspace {
        if let Some(ref root) = workspace_root {
            ProcessManager::workspace_config_path(Path::new(root))
                .to_string_lossy()
                .into_owned()
        } else {
            global_config_path.to_string_lossy().into_owned()
        }
    } else {
        global_config_path.to_string_lossy().into_owned()
    };

    let state = ConfigStorageState {
        mode,
        workspace_root,
        config_file_path,
        recent_workspaces,
        load_warning: None,
    };
    save_settings(settings_path, &state);
    state
}

fn decode_utf8_stream(pending: &mut Vec<u8>, chunk: &[u8]) -> String {
    pending.extend_from_slice(chunk);
    let mut out = String::new();
    loop {
        match std::str::from_utf8(pending) {
            Ok(valid) => {
                out.push_str(valid);
                pending.clear();
                break;
            }
            Err(e) => {
                let valid_up_to = e.valid_up_to();
                if valid_up_to > 0 {
                    if let Ok(prefix) = std::str::from_utf8(&pending[..valid_up_to]) {
                        out.push_str(prefix);
                    }
                }
                if let Some(err_len) = e.error_len() {
                    out.push('\u{FFFD}');
                    pending.drain(..valid_up_to + err_len);
                    if pending.is_empty() {
                        break;
                    }
                } else {
                    pending.drain(..valid_up_to);
                    break;
                }
            }
        }
    }
    out
}

fn normalize_crlf_for_xterm(text: &str, prev_was_cr: &mut bool) -> String {
    let mut out = String::with_capacity(text.len() + 8);
    for ch in text.chars() {
        if ch == '\n' {
            if !*prev_was_cr {
                out.push('\r');
            }
            out.push('\n');
            *prev_was_cr = false;
        } else {
            out.push(ch);
            *prev_was_cr = ch == '\r';
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "processsangam-test-{}-{}-{}",
            label,
            std::process::id(),
            rand::random::<u32>()
        ));
        fs::create_dir_all(&dir).unwrap();
        fs::write(
            dir.join("settings.json"),
            r#"{"mode":"global","workspaceRoot":null,"recentWorkspaces":[]}"#,
        )
        .unwrap();
        dir
    }

    #[test]
    fn legacy_configs_default_to_service_kind_and_auto_shell() {
        let raw = r#"[
            {"id":"svc","name":"Legacy","group":"Default","type":"java","command":"echo hi","cwd":"C:/tmp"},
            {"id":"task","name":"Task","group":"Ops","type":"shell","command":"","cwd":"C:/tmp","kind":"task","shell":"powershell","scriptPath":"C:/tmp/reset.ps1","stdinTemplate":"hello","confirmBeforeRun":true,"dangerous":true,"clearLogsOnRun":true}
        ]"#;
        let list = parse_config_array(raw).unwrap();
        assert_eq!(list[0].kind, ProcessKind::Service);
        assert_eq!(list[0].shell, ShellKind::Auto);
        assert!(list[0].script_path.is_none());
        assert_eq!(list[1].kind, ProcessKind::Task);
        assert_eq!(list[1].shell, ShellKind::Powershell);
        assert_eq!(list[1].script_path.as_deref(), Some("C:/tmp/reset.ps1"));
        assert_eq!(list[1].stdin_template.as_deref(), Some("hello"));
        assert_eq!(list[1].confirm_before_run, Some(true));
        assert_eq!(list[1].dangerous, Some(true));
        assert_eq!(list[1].clear_logs_on_run, Some(true));
    }

    #[test]
    fn task_applies_clear_logs_and_pipes_stdin_until_eof() {
        let dir = temp_test_dir("stdin");
        let cwd = dir.to_string_lossy().into_owned();
        let command = if cfg!(windows) { "more" } else { "cat" };
        let payload = serde_json::json!([
            {
                "id": "task1",
                "name": "Pipe stdin",
                "group": "Test",
                "type": "shell",
                "command": command,
                "cwd": cwd,
                "kind": "task",
                "shell": "auto",
                "clearLogsOnRun": true
            }
        ]);
        fs::write(
            dir.join("services.json"),
            serde_json::to_string_pretty(&payload).unwrap(),
        )
        .unwrap();

        let manager = ProcessManager::new(dir.clone(), None);
        let started = manager.start_service(
            "task1",
            Some(RunOverrides {
                command: None,
                stdin_input: Some("hello-from-stdin".to_owned()),
                env: None,
                cols: None,
                rows: None,
            }),
        );
        assert!(started.is_some());

        let mut finished = None;
        for _ in 0..120 {
            thread::sleep(Duration::from_millis(50));
            if let Some(snap) = manager
                .get_snapshots()
                .into_iter()
                .find(|s| s.config.id == "task1")
            {
                if matches!(
                    snap.runtime.status,
                    ServiceStatus::Stopped | ServiceStatus::Crashed
                ) {
                    finished = Some(snap);
                    break;
                }
            }
        }
        let snap = finished.expect("task did not finish in time");
        assert_eq!(snap.runtime.exit_code, Some(0));
        let history = manager.get_pty_history("task1");
        let joined = history
            .iter()
            .map(|c| c.data.as_str())
            .collect::<Vec<_>>()
            .join("");
        assert!(
            joined.contains("hello-from-stdin"),
            "expected piped stdin in PTY output, got:\n{}",
            joined
        );
        manager.dispose();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn start_all_skips_task_commands() {
        let dir = temp_test_dir("skip-all");
        let cwd = dir.to_string_lossy().into_owned();
        let marker = if cfg!(windows) {
            "marker-ran.txt"
        } else {
            "marker-ran.txt"
        };
        let command = format!("echo ran > {}", marker);
        let payload = serde_json::json!([
            {
                "id": "task2",
                "name": "Should Not Run",
                "group": "Test",
                "type": "shell",
                "command": command,
                "cwd": cwd,
                "kind": "task",
                "shell": "auto"
            }
        ]);
        fs::write(
            dir.join("services.json"),
            serde_json::to_string_pretty(&payload).unwrap(),
        )
        .unwrap();

        let manager = ProcessManager::new(dir.clone(), None);
        manager.start_all();
        thread::sleep(Duration::from_millis(250));
        assert!(
            !dir.join(marker).exists(),
            "start_all must not execute task commands"
        );
        let snap = manager
            .get_snapshots()
            .into_iter()
            .find(|s| s.config.id == "task2")
            .unwrap();
        assert_eq!(snap.runtime.status, ServiceStatus::Stopped);
        assert!(snap.runtime.started_at.is_none());
        manager.dispose();
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn task_roundtrips_in_workspace_with_relative_script_path() {
        let app_dir = temp_test_dir("ws-app");
        let ws_dir = temp_test_dir("ws-root");
        let script_abs = ws_dir.join("scripts").join("reset.sh");
        let script_abs_str = script_abs.to_string_lossy().into_owned();

        let manager = ProcessManager::new(app_dir.clone(), Some(ws_dir.clone()));
        assert_eq!(manager.get_storage_state().mode, StorageMode::Workspace);

        let snap = manager.upsert_service(UpsertServiceInput {
            id: None,
            name: "Reset DB".to_owned(),
            group: Some("Ops".to_owned()),
            service_type: Some(ServiceType::Shell),
            command: "--force".to_owned(),
            cwd: String::new(),
            env: None,
            ports: None,
            ready_pattern: None,
            startup_delay_ms: None,
            auto_scroll_default: None,
            order: None,
            kind: Some(ProcessKind::Task),
            description: Some("Reset local database".to_owned()),
            shell: Some(ShellKind::Bash),
            script_path: Some(script_abs_str.clone()),
            stdin_template: Some("yes".to_owned()),
            confirm_before_run: Some(true),
            dangerous: Some(true),
            clear_logs_on_run: Some(true),
        });
        assert_eq!(snap.config.kind, ProcessKind::Task);
        assert_eq!(snap.config.script_path.as_deref(), Some(script_abs_str.as_str()));
        assert!(same_path(
            &snap.config.cwd,
            &ws_dir.to_string_lossy()
        ));

        let raw = fs::read_to_string(ws_dir.join(WORKSPACE_CONFIG_FILENAME)).unwrap();
        assert!(raw.contains("scripts/reset.sh"), "expected relative script path in {}", raw);
        assert!(!raw.contains(&script_abs_str.replace('\\', "\\\\")), "script path should be relativized");
        manager.dispose();

        let manager2 = ProcessManager::new(app_dir.clone(), Some(ws_dir.clone()));
        let reloaded = manager2
            .get_snapshots()
            .into_iter()
            .find(|s| s.config.id == snap.config.id)
            .expect("task should reload");
        assert_eq!(reloaded.config.kind, ProcessKind::Task);
        assert_eq!(
            reloaded.config.script_path.as_deref(),
            Some(script_abs_str.as_str())
        );
        assert_eq!(reloaded.config.stdin_template.as_deref(), Some("yes"));
        assert_eq!(reloaded.config.confirm_before_run, Some(true));
        assert_eq!(reloaded.config.dangerous, Some(true));
        assert_eq!(reloaded.config.clear_logs_on_run, Some(true));
        assert_eq!(reloaded.config.description.as_deref(), Some("Reset local database"));
        manager2.dispose();
        let _ = fs::remove_dir_all(&app_dir);
        let _ = fs::remove_dir_all(&ws_dir);
    }

    #[test]
    fn task_pty_streams_partial_prompt_and_accepts_inline_input() {
        let dir = temp_test_dir("pty-inline");
        let cwd = dir.to_string_lossy().into_owned();
        let (shell, command) = if cfg!(windows) {
            (
                "powershell",
                "$p = Read-Host 'Enter DB secret'; Write-Output \"GOT:$p\"",
            )
        } else {
            (
                "sh",
                "printf 'Enter DB secret: '; IFS= read -r p; printf '\\nGOT:%s\\n' \"$p\"",
            )
        };
        let payload = serde_json::json!([
            {
                "id": "task3",
                "name": "Interactive PTY",
                "group": "Test",
                "type": "shell",
                "command": command,
                "cwd": cwd,
                "kind": "task",
                "shell": shell
            }
        ]);
        fs::write(
            dir.join("services.json"),
            serde_json::to_string_pretty(&payload).unwrap(),
        )
        .unwrap();
        let manager = ProcessManager::new(dir.clone(), None);
        let started = manager
            .start_service(
                "task3",
                Some(RunOverrides {
                    cols: Some(100),
                    rows: Some(30),
                    ..Default::default()
                }),
            )
            .expect("task should start");
        assert_eq!(started.status, ServiceStatus::Running);

        // Wait until the partial prompt arrives (no trailing newline required!).
        let mut saw_prompt = false;
        for _ in 0..120 {
            thread::sleep(Duration::from_millis(50));
            let text: String = manager
                .get_pty_history("task3")
                .into_iter()
                .map(|c| c.data)
                .collect();
            if text.contains("Enter DB secret") {
                saw_prompt = true;
                break;
            }
        }
        assert!(saw_prompt, "expected inline prompt before EOF/newline");

        manager.pty_resize("task3", 120, 40).expect("pty resize");
        manager
            .pty_write("task3", "s3cr3t-pw\r")
            .expect("write inline input");

        let mut finished = None;
        for _ in 0..160 {
            thread::sleep(Duration::from_millis(50));
            if let Some(snap) = manager
                .get_snapshots()
                .into_iter()
                .find(|s| s.config.id == "task3")
            {
                if matches!(
                    snap.runtime.status,
                    ServiceStatus::Stopped | ServiceStatus::Crashed
                ) {
                    finished = Some(snap);
                    break;
                }
            }
        }
        let snap = finished.expect("task did not finish after inline input");
        assert_eq!(snap.runtime.exit_code, Some(0));
        let joined: String = manager
            .get_pty_history("task3")
            .into_iter()
            .map(|c| c.data)
            .collect();
        assert!(
            joined.contains("GOT:s3cr3t-pw"),
            "expected echoed result in PTY history, got:\n{}",
            joined
        );
        assert!(manager.pty_write("task3", "too late\r").is_err());
        manager.dispose();
        let _ = fs::remove_dir_all(&dir);
    }
}
