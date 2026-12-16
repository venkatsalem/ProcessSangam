export type ServiceType =
  | 'java'
  | 'node'
  | 'kafka'
  | 'docker'
  | 'python'
  | 'shell';

export type ServiceStatus =
  | 'stopped'
  | 'starting'
  | 'running'
  | 'stopping'
  | 'crashed';

export type LogLevel = 'info' | 'warn' | 'error' | 'debug' | 'system';

export type ProcessKind = 'service' | 'task';

export type ShellKind = 'auto' | 'powershell' | 'cmd' | 'bash' | 'zsh' | 'sh';

export interface AnsiSpan {
  text: string;
  fg?: string;
  bg?: string;
  bold?: boolean;
  dim?: boolean;
}

export interface LogLine {
  /** Per-service line number shown in the console gutter. */
  id: number;
  /** Globally unique, monotonically increasing sequence used for de-duplication and React keys. */
  seq: number;
  serviceId: string;
  timestamp: number;
  stream: 'stdout' | 'stderr' | 'system';
  level: LogLevel;
  raw: string;
  spans: AnsiSpan[];
  isErrorStart?: boolean;
  errorBlockId?: number;
}

export interface ServiceConfig {
  id: string;
  name: string;
  group: string;
  type: ServiceType;
  command: string;
  cwd: string;
  env?: Record<string, string>;
  ports?: number[];
  readyPattern?: string;
  startupDelayMs?: number;
  autoScrollDefault?: boolean;
  order?: number;
  kind?: ProcessKind;
  description?: string;
  shell?: ShellKind;
  scriptPath?: string;
  stdinTemplate?: string;
  confirmBeforeRun?: boolean;
  dangerous?: boolean;
  clearLogsOnRun?: boolean;
}

export interface RunOverrides {
  command?: string;
  stdinInput?: string;
  env?: Record<string, string>;
  cols?: number;
  rows?: number;
}

export interface PtyChunk {
  seq: number;
  data: string;
}

export interface PtyOutputEvent {
  serviceId: string;
  chunks: PtyChunk[];
}

export interface ServiceRuntimeState {
  serviceId: string;
  status: ServiceStatus;
  pid: number | null;
  childPids: number[];
  detectedPorts: number[];
  startedAt: number | null;
  stoppedAt: number | null;
  exitCode: number | null;
  errorCount: number;
  warnCount: number;
  lineCount: number;
}

export interface ServiceSnapshot {
  config: ServiceConfig;
  runtime: ServiceRuntimeState;
}

export interface DiscoveredServiceCandidate {
  tempId: string;
  name: string;
  group: string;
  type: ServiceType;
  command: string;
  cwd: string;
  ports?: number[];
  sourceFile: string;
  kind?: ProcessKind;
  scriptPath?: string;
}

export interface LogBatchEvent {
  serviceId: string;
  lines: LogLine[];
}

export interface LogClearedEvent {
  serviceId: string;
}

export interface ConfigStorageState {
  mode: 'global' | 'workspace';
  workspaceRoot: string | null;
  configFilePath: string;
  recentWorkspaces: string[];
  /** Set when the config file could not be read and a backup of it was made. */
  loadWarning: string | null;
}

export interface WorkspaceSwitchResult {
  storage: ConfigStorageState;
  services: ServiceSnapshot[];
  createdNewFile: boolean;
}

export interface AppBootstrapData {
  services: ServiceSnapshot[];
  popoutServiceId: string | null;
  storage: ConfigStorageState;
}
