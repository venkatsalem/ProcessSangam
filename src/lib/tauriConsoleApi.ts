import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { open, save } from '@tauri-apps/plugin-dialog';

import type { MultiServiceConsoleApi } from '../../shared/api';
import type {
  AppBootstrapData,
  ConfigStorageState,
  DiscoveredServiceCandidate,
  LogBatchEvent,
  LogClearedEvent,
  LogLine,
  PtyChunk,
  PtyOutputEvent,
  RunOverrides,
  ServiceConfig,
  ServiceRuntimeState,
  ServiceSnapshot,
  WorkspaceSwitchResult,
} from '../../shared/types';

const ZOOM_STORAGE_KEY = 'msc.zoom.v1';
const MIN_ZOOM = 0.5;
const MAX_ZOOM = 2.5;
const ZOOM_STEP = 0.1;

function clampZoom(value: number): number {
  const rounded = Math.round(value * 100) / 100;
  return Math.min(MAX_ZOOM, Math.max(MIN_ZOOM, rounded));
}

function loadSavedZoom(): number {
  try {
    const raw = window.localStorage.getItem(ZOOM_STORAGE_KEY);
    if (!raw) return 1.0;
    const parsed = Number(raw);
    return Number.isFinite(parsed) ? clampZoom(parsed) : 1.0;
  } catch {
    return 1.0;
  }
}

function safeListen<T>(eventName: string, handler: (payload: T) => void): () => void {
  let cancelled = false;
  let unlisten: UnlistenFn | null = null;
  void listen<T>(eventName, (event) => {
    if (!cancelled) {
      handler(event.payload);
    }
  }).then((fn) => {
    if (cancelled) {
      fn();
    } else {
      unlisten = fn;
    }
  });
  return () => {
    cancelled = true;
    if (unlisten) {
      unlisten();
      unlisten = null;
    }
  };
}

let zoomShortcutInstalled = false;

function installZoomShortcuts(): void {
  if (zoomShortcutInstalled) return;
  zoomShortcutInstalled = true;

  let currentZoom = loadSavedZoom();
  if (Math.abs(currentZoom - 1.0) > 0.001) {
    void invoke('set_zoom', { factor: currentZoom }).catch(() => {});
  }

  const applyZoom = (next: number) => {
    currentZoom = clampZoom(next);
    try {
      window.localStorage.setItem(ZOOM_STORAGE_KEY, String(currentZoom));
    } catch {
      // ignore storage errors
    }
    void invoke('set_zoom', { factor: currentZoom }).catch(() => {});
  };

  window.addEventListener(
    'keydown',
    (e: KeyboardEvent) => {
      if (!(e.ctrlKey || e.metaKey) || e.altKey) return;
      if (e.key === '=' || e.key === '+' || e.code === 'NumpadAdd') {
        e.preventDefault();
        applyZoom(currentZoom + ZOOM_STEP);
      } else if (e.key === '-' || e.key === '_' || e.code === 'NumpadSubtract') {
        e.preventDefault();
        applyZoom(currentZoom - ZOOM_STEP);
      } else if (e.key === '0' || e.code === 'Numpad0') {
        e.preventDefault();
        applyZoom(1.0);
      }
    },
    { capture: true }
  );
}

export async function createTauriConsoleApi(): Promise<MultiServiceConsoleApi> {
  const platform = await invoke<string>('get_platform');
  installZoomShortcuts();

  return {
    platform,

    bootstrap() {
      return invoke<AppBootstrapData>('app_bootstrap');
    },

    switchToGlobal() {
      return invoke<WorkspaceSwitchResult>('switch_to_global');
    },

    async openWorkspace(folderPath?: string) {
      let target = folderPath;
      if (!target) {
        const chosen = await open({
          directory: true,
          title: 'Open Workspace Folder (processsangam.json)',
        });
        if (!chosen || Array.isArray(chosen)) return null;
        target = chosen;
      }
      return invoke<WorkspaceSwitchResult>('open_workspace', {
        folderPath: target,
      });
    },

    async saveCopyToWorkspace() {
      const chosen = await open({
        directory: true,
        title: 'Select Workspace Folder to Save Services Into',
      });
      if (!chosen || Array.isArray(chosen)) return null;
      return invoke<WorkspaceSwitchResult>('save_copy_to_workspace', {
        folderPath: chosen,
      });
    },

    removeRecentWorkspace(folderPath: string) {
      return invoke<ConfigStorageState>('remove_recent_workspace', {
        folderPath,
      });
    },

    getLogs(serviceId: string) {
      return invoke<LogLine[]>('get_logs', { serviceId });
    },

    getPtyHistory(serviceId: string) {
      return invoke<PtyChunk[]>('get_pty_history', { serviceId });
    },

    upsertService(input) {
      return invoke<ServiceSnapshot>('upsert_service', { input });
    },

    deleteService(serviceId: string) {
      return invoke<void>('delete_service', { serviceId });
    },

    reorderService(draggedId: string, targetId: string, position: 'before' | 'after') {
      return invoke<ServiceSnapshot[]>('reorder_service', {
        draggedId,
        targetId,
        position,
      });
    },

    startService(serviceId: string, overrides?: RunOverrides) {
      return invoke<ServiceRuntimeState | null>('start_service', {
        serviceId,
        overrides,
      });
    },

    runInTerminal(serviceId: string, overrides?: RunOverrides) {
      return invoke<{ ok: boolean; error?: string }>('run_in_terminal', {
        serviceId,
        overrides,
      });
    },

    ptyWrite(serviceId: string, data: string) {
      return invoke<void>('pty_write', { serviceId, data });
    },

    ptyResize(serviceId: string, cols: number, rows: number) {
      return invoke<void>('pty_resize', { serviceId, cols, rows });
    },

    stopService(serviceId: string, force?: boolean) {
      return invoke<void>('stop_service', { serviceId, force });
    },

    restartService(serviceId: string) {
      return invoke<void>('restart_service', { serviceId });
    },

    clearLogs(serviceId: string) {
      return invoke<void>('clear_logs', { serviceId });
    },

    startGroup(groupName: string) {
      return invoke<void>('start_group', { groupName });
    },

    stopGroup(groupName: string) {
      return invoke<void>('stop_group', { groupName });
    },

    startAll() {
      return invoke<void>('start_all');
    },

    stopAll(force?: boolean) {
      return invoke<void>('stop_all', { force });
    },

    killPort(port: number) {
      return invoke<{ killedPids: number[]; error?: string }>('kill_port', {
        port,
      });
    },

    openPopout(serviceId: string, serviceName?: string) {
      return invoke<void>('open_popout', { serviceId, serviceName });
    },

    showInExplorer(folderPath: string) {
      return invoke<{ ok: boolean; error?: string }>('show_in_explorer', {
        folderPath,
      });
    },

    openTerminal(folderPath: string) {
      return invoke<{ ok: boolean; error?: string }>('open_terminal', {
        folderPath,
      });
    },

    async pickFolder() {
      const chosen = await open({
        directory: true,
        title: 'Select Folder',
      });
      return typeof chosen === 'string' ? chosen : null;
    },

    async pickScriptFile() {
      const chosen = await open({
        directory: false,
        multiple: false,
        title: 'Select Script File',
        filters: [
          {
            name: 'Scripts',
            extensions: ['ps1', 'sh', 'zsh', 'bat', 'cmd', 'py', 'js', 'mjs', 'cjs'],
          },
          { name: 'All Files', extensions: ['*'] },
        ],
      });
      return typeof chosen === 'string' ? chosen : null;
    },

    scanFolder(folderPath: string) {
      return invoke<DiscoveredServiceCandidate[]>('scan_folder', {
        folderPath,
      });
    },

    importMany(configs: ServiceConfig[], replaceAll?: boolean) {
      return invoke<ServiceSnapshot[]>('import_many', { configs, replaceAll });
    },

    async exportConfigs() {
      const chosen = await save({
        title: 'Export Service Configurations',
        defaultPath: 'processsangam.json',
        filters: [{ name: 'JSON', extensions: ['json'] }],
      });
      if (!chosen) return false;
      return invoke<boolean>('export_configs_to_file', { filePath: chosen });
    },

    async importConfigs() {
      const chosen = await open({
        title: 'Import Service Configurations',
        filters: [{ name: 'JSON', extensions: ['json'] }],
      });
      if (!chosen || Array.isArray(chosen)) return null;
      return invoke<ServiceSnapshot[]>('import_configs_from_file', {
        filePath: chosen,
      });
    },

    async saveLogText(defaultName: string, content: string) {
      const chosen = await save({
        title: 'Save Console Log',
        defaultPath: defaultName,
        filters: [
          { name: 'Log Files', extensions: ['log', 'txt'] },
          { name: 'All Files', extensions: ['*'] },
        ],
      });
      if (!chosen) return false;
      return invoke<boolean>('save_log_text_to_file', {
        filePath: chosen,
        content,
      });
    },

    writeClipboard(text: string) {
      return invoke<void>('write_clipboard', { text });
    },

    setThemeSource(source: 'system' | 'light' | 'dark') {
      return invoke<void>('set_theme_source', { source });
    },

    onLogBatch(callback: (event: LogBatchEvent) => void) {
      return safeListen<LogBatchEvent>('process:logBatch', callback);
    },

    onPtyOutput(callback: (event: PtyOutputEvent) => void) {
      return safeListen<PtyOutputEvent>('process:ptyOutput', callback);
    },

    onLogCleared(callback: (event: LogClearedEvent) => void) {
      return safeListen<LogClearedEvent>('process:logCleared', callback);
    },

    onRuntimeUpdate(callback: (runtime: ServiceRuntimeState) => void) {
      return safeListen<ServiceRuntimeState>('process:runtime', callback);
    },

    onSnapshotsUpdate(callback: (snapshots: ServiceSnapshot[]) => void) {
      return safeListen<ServiceSnapshot[]>('process:snapshots', callback);
    },

    onStorageUpdate(callback: (storage: ConfigStorageState) => void) {
      return safeListen<ConfigStorageState>('process:storage', callback);
    },

    onAppError(callback: (message: string) => void) {
      return safeListen<string>('app:error', callback);
    },
  };
}
