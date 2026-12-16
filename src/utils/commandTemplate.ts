import type { ServiceConfig, ServiceRuntimeState } from '../../shared/types';

export const PARAM_HISTORY_STORAGE_KEY = 'msc.commandParamHistory.v1';
export const LAST_RUN_STORAGE_KEY = 'msc.commandLastRun.v1';

const PARAM_RE = /\{\{\s*([A-Za-z0-9_.-]+)\s*(?::([^}]*))?\}\}/g;

export interface ParamSpec {
  name: string;
  defaultValue?: string;
}

export interface CommandRunSummary {
  at: number;
  exitCode: number | null;
  durationMs: number;
  status: 'succeeded' | 'failed';
}

export function extractParams(
  sources: Array<string | undefined | Record<string, string>>
): ParamSpec[] {
  const seen = new Map<string, ParamSpec>();
  const scan = (text: string | undefined) => {
    if (!text) return;
    PARAM_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = PARAM_RE.exec(text)) !== null) {
      const name = match[1];
      const defaultValue = match[2] !== undefined ? match[2].trim() : undefined;
      const existing = seen.get(name);
      if (!existing) {
        seen.set(name, { name, defaultValue });
      } else if (existing.defaultValue === undefined && defaultValue !== undefined) {
        existing.defaultValue = defaultValue;
      }
    }
  };

  for (const source of sources) {
    if (!source) continue;
    if (typeof source === 'string') {
      scan(source);
    } else {
      for (const value of Object.values(source)) scan(value);
    }
  }
  return Array.from(seen.values());
}

export function extractConfigParams(
  config: Pick<ServiceConfig, 'command' | 'stdinTemplate' | 'env'>
): ParamSpec[] {
  return extractParams([config.command, config.stdinTemplate, config.env]);
}

export function interpolateTemplate(
  text: string | undefined,
  values: Record<string, string>,
  defaults: Record<string, string | undefined> = {}
): string {
  if (!text) return '';
  return text.replace(PARAM_RE, (_whole, rawName: string, rawDefault?: string) => {
    if (Object.prototype.hasOwnProperty.call(values, rawName)) {
      return values[rawName] ?? '';
    }
    if (rawDefault !== undefined) return rawDefault.trim();
    if (defaults[rawName] !== undefined) return defaults[rawName] ?? '';
    return '';
  });
}

function readStorage<T>(key: string): Record<string, T> {
  try {
    const raw = window.localStorage.getItem(key);
    if (!raw) return {};
    const parsed = JSON.parse(raw);
    return parsed && typeof parsed === 'object' ? (parsed as Record<string, T>) : {};
  } catch {
    return {};
  }
}

function writeStorage<T>(key: string, value: Record<string, T>): void {
  try {
    window.localStorage.setItem(key, JSON.stringify(value));
  } catch {
    // ignore storage errors
  }
}

export function loadParamHistory(commandId: string): Record<string, string> {
  const all = readStorage<Record<string, string>>(PARAM_HISTORY_STORAGE_KEY);
  const entry = all[commandId];
  return entry && typeof entry === 'object' ? entry : {};
}

export function saveParamHistory(
  commandId: string,
  values: Record<string, string>
): void {
  const all = readStorage<Record<string, string>>(PARAM_HISTORY_STORAGE_KEY);
  all[commandId] = values;
  writeStorage(PARAM_HISTORY_STORAGE_KEY, all);
}

export function loadLastRun(commandId: string): CommandRunSummary | null {
  const all = readStorage<CommandRunSummary>(LAST_RUN_STORAGE_KEY);
  const entry = all[commandId];
  return entry && typeof entry === 'object' ? entry : null;
}

export function saveLastRun(
  commandId: string,
  summary: CommandRunSummary
): void {
  const all = readStorage<CommandRunSummary>(LAST_RUN_STORAGE_KEY);
  all[commandId] = summary;
  writeStorage(LAST_RUN_STORAGE_KEY, all);
}

export type TaskDisplayState =
  | 'ready'
  | 'running'
  | 'stopping'
  | 'succeeded'
  | 'failed';

export function getTaskState(runtime: ServiceRuntimeState): TaskDisplayState {
  if (runtime.status === 'running' || runtime.status === 'starting') {
    return 'running';
  }
  if (runtime.status === 'stopping') return 'stopping';
  if (runtime.status === 'crashed') return 'failed';
  if (runtime.exitCode === 0) return 'succeeded';
  if (runtime.exitCode !== null && runtime.exitCode !== undefined) return 'failed';
  return 'ready';
}

export function taskStateLabel(state: TaskDisplayState, runtime: ServiceRuntimeState): string {
  switch (state) {
    case 'ready':
      return 'READY';
    case 'running':
      return 'RUNNING';
    case 'stopping':
      return 'STOPPING';
    case 'succeeded':
      return 'SUCCEEDED';
    case 'failed':
      return runtime.exitCode !== null && runtime.exitCode !== undefined
        ? `FAILED (exit ${runtime.exitCode})`
        : 'FAILED';
  }
}

export function formatDurationMs(ms: number): string {
  if (!Number.isFinite(ms) || ms < 0) return '0s';
  if (ms < 1000) return `${Math.round(ms)}ms`;
  const totalSec = ms / 1000;
  if (totalSec < 60) {
    return `${totalSec.toFixed(totalSec < 10 ? 2 : 1)}s`;
  }
  const whole = Math.floor(totalSec);
  const mins = Math.floor(whole / 60);
  const secs = whole % 60;
  if (mins < 60) return `${mins}m ${secs}s`;
  const hrs = Math.floor(mins / 60);
  return `${hrs}h ${mins % 60}m`;
}

export function formatRelativeTime(ts: number): string {
  const diff = Date.now() - ts;
  if (diff < 45_000) return 'just now';
  const mins = Math.floor(diff / 60_000);
  if (mins < 60) return `${mins}m ago`;
  const hrs = Math.floor(mins / 60);
  if (hrs < 24) return `${hrs}h ago`;
  const days = Math.floor(hrs / 24);
  return `${days}d ago`;
}

export function isTaskConfig(config: Pick<ServiceConfig, 'kind'>): boolean {
  return config.kind === 'task';
}

export function shellBadgeLabel(config: Pick<ServiceConfig, 'shell' | 'scriptPath'>): string {
  const shell = config.shell ?? 'auto';
  if (shell !== 'auto') return shell === 'powershell' ? 'pwsh' : shell;
  if (config.scriptPath) {
    const match = /\.([A-Za-z0-9]+)$/.exec(config.scriptPath);
    if (match) return match[1].toLowerCase();
  }
  return 'auto';
}

export function commandPreview(config: Pick<ServiceConfig, 'command' | 'scriptPath'>): string {
  if (config.scriptPath) {
    const base = config.scriptPath.split(/[/\\]/).filter(Boolean).pop() ?? config.scriptPath;
    const args = config.command.trim();
    return args ? `${base} ${args}` : base;
  }
  return config.command;
}
