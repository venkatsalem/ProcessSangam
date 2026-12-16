use std::collections::HashMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceType {
    Java,
    Node,
    Kafka,
    Docker,
    Python,
    Shell,
}

impl Default for ServiceType {
    fn default() -> Self {
        Self::Shell
    }
}


#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ProcessKind {
    Service,
    Task,
}

impl Default for ProcessKind {
    fn default() -> Self {
        Self::Service
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ShellKind {
    Auto,
    Powershell,
    Cmd,
    Bash,
    Zsh,
    Sh,
}

impl Default for ShellKind {
    fn default() -> Self {
        Self::Auto
    }
}

fn is_default_kind(kind: &ProcessKind) -> bool {
    *kind == ProcessKind::Service
}

fn is_default_shell(shell: &ShellKind) -> bool {
    *shell == ShellKind::Auto
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ServiceStatus {
    Stopped,
    Starting,
    Running,
    Stopping,
    Crashed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
    Debug,
    System,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LogStream {
    Stdout,
    Stderr,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct AnsiSpan {
    pub text: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bg: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub bold: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dim: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogLine {
    pub id: u64,
    pub seq: u64,
    pub service_id: String,
    pub timestamp: u64,
    pub stream: LogStream,
    pub level: LogLevel,
    pub raw: String,
    pub spans: Vec<AnsiSpan>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_error_start: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error_block_id: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceConfig {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub group: String,
    #[serde(rename = "type", default)]
    pub service_type: ServiceType,
    pub command: String,
    pub cwd: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub env: Option<HashMap<String, String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<u16>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready_pattern: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub startup_delay_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_scroll_default: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub order: Option<u32>,
    #[serde(default, skip_serializing_if = "is_default_kind")]
    pub kind: ProcessKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "is_default_shell")]
    pub shell: ShellKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stdin_template: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confirm_before_run: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dangerous: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clear_logs_on_run: Option<bool>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertServiceInput {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(rename = "type", default)]
    pub service_type: Option<ServiceType>,
    #[serde(default)]
    pub command: String,
    #[serde(default)]
    pub cwd: String,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub ports: Option<Vec<u16>>,
    #[serde(default)]
    pub ready_pattern: Option<String>,
    #[serde(default)]
    pub startup_delay_ms: Option<u64>,
    #[serde(default)]
    pub auto_scroll_default: Option<bool>,
    #[serde(default)]
    pub order: Option<u32>,
    #[serde(default)]
    pub kind: Option<ProcessKind>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub shell: Option<ShellKind>,
    #[serde(default)]
    pub script_path: Option<String>,
    #[serde(default)]
    pub stdin_template: Option<String>,
    #[serde(default)]
    pub confirm_before_run: Option<bool>,
    #[serde(default)]
    pub dangerous: Option<bool>,
    #[serde(default)]
    pub clear_logs_on_run: Option<bool>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunOverrides {
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub stdin_input: Option<String>,
    #[serde(default)]
    pub env: Option<HashMap<String, String>>,
    #[serde(default)]
    pub cols: Option<u16>,
    #[serde(default)]
    pub rows: Option<u16>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyChunk {
    pub seq: u64,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PtyOutputEvent {
    pub service_id: String,
    pub chunks: Vec<PtyChunk>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceRuntimeState {
    pub service_id: String,
    pub status: ServiceStatus,
    pub pid: Option<u32>,
    pub child_pids: Vec<u32>,
    pub detected_ports: Vec<u16>,
    pub started_at: Option<u64>,
    pub stopped_at: Option<u64>,
    pub exit_code: Option<i32>,
    pub error_count: u32,
    pub warn_count: u32,
    pub line_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceSnapshot {
    pub config: ServiceConfig,
    pub runtime: ServiceRuntimeState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscoveredServiceCandidate {
    pub temp_id: String,
    pub name: String,
    pub group: String,
    #[serde(rename = "type")]
    pub service_type: ServiceType,
    pub command: String,
    pub cwd: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ports: Option<Vec<u16>>,
    pub source_file: String,
    #[serde(default)]
    pub kind: ProcessKind,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub script_path: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogBatchEvent {
    pub service_id: String,
    pub lines: Vec<LogLine>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogClearedEvent {
    pub service_id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageMode {
    Global,
    Workspace,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigStorageState {
    pub mode: StorageMode,
    pub workspace_root: Option<String>,
    pub config_file_path: String,
    pub recent_workspaces: Vec<String>,
    pub load_warning: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceSwitchResult {
    pub storage: ConfigStorageState,
    pub services: Vec<ServiceSnapshot>,
    pub created_new_file: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppBootstrapData {
    pub services: Vec<ServiceSnapshot>,
    pub popout_service_id: Option<String>,
    pub storage: ConfigStorageState,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KillPortResult {
    pub killed_pids: Vec<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActionResult {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
