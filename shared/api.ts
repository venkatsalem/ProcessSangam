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
} from './types';

export interface MultiServiceConsoleApi {
  /** Platform identifier: 'win32' | 'darwin' | 'linux' */
  platform: string;
  bootstrap: () => Promise<AppBootstrapData>;
  switchToGlobal: () => Promise<WorkspaceSwitchResult>;
  openWorkspace: (folderPath?: string) => Promise<WorkspaceSwitchResult | null>;
  saveCopyToWorkspace: () => Promise<WorkspaceSwitchResult | null>;
  removeRecentWorkspace: (folderPath: string) => Promise<ConfigStorageState>;
  getLogs: (serviceId: string) => Promise<LogLine[]>;
  getPtyHistory: (serviceId: string) => Promise<PtyChunk[]>;
  upsertService: (
    input: Partial<ServiceConfig> & {
      name: string;
      command: string;
      cwd: string;
    }
  ) => Promise<ServiceSnapshot>;
  deleteService: (serviceId: string) => Promise<void>;
  reorderService: (
    draggedId: string,
    targetId: string,
    position: 'before' | 'after'
  ) => Promise<ServiceSnapshot[]>;
  startService: (
    serviceId: string,
    overrides?: RunOverrides
  ) => Promise<ServiceRuntimeState | null>;
  runInTerminal: (
    serviceId: string,
    overrides?: RunOverrides
  ) => Promise<{ ok: boolean; error?: string }>;
  ptyWrite: (serviceId: string, data: string) => Promise<void>;
  ptyResize: (serviceId: string, cols: number, rows: number) => Promise<void>;
  stopService: (serviceId: string, force?: boolean) => Promise<void>;
  restartService: (serviceId: string) => Promise<void>;
  clearLogs: (serviceId: string) => Promise<void>;
  startGroup: (groupName: string) => Promise<void>;
  stopGroup: (groupName: string) => Promise<void>;
  startAll: () => Promise<void>;
  stopAll: (force?: boolean) => Promise<void>;
  killPort: (port: number) => Promise<{ killedPids: number[]; error?: string }>;
  openPopout: (serviceId: string, serviceName?: string) => Promise<void>;
  showInExplorer: (
    folderPath: string
  ) => Promise<{ ok: boolean; error?: string }>;
  openTerminal: (
    folderPath: string
  ) => Promise<{ ok: boolean; error?: string }>;
  pickFolder: () => Promise<string | null>;
  pickScriptFile: () => Promise<string | null>;
  scanFolder: (folderPath: string) => Promise<DiscoveredServiceCandidate[]>;
  importMany: (
    configs: ServiceConfig[],
    replaceAll?: boolean
  ) => Promise<ServiceSnapshot[]>;
  exportConfigs: () => Promise<boolean>;
  importConfigs: () => Promise<ServiceSnapshot[] | null>;
  saveLogText: (defaultName: string, content: string) => Promise<boolean>;
  writeClipboard: (text: string) => Promise<void>;
  setThemeSource: (source: 'system' | 'light' | 'dark') => Promise<void>;
  onLogBatch: (callback: (event: LogBatchEvent) => void) => () => void;
  onPtyOutput: (callback: (event: PtyOutputEvent) => void) => () => void;
  onLogCleared: (callback: (event: LogClearedEvent) => void) => () => void;
  onRuntimeUpdate: (
    callback: (runtime: ServiceRuntimeState) => void
  ) => () => void;
  onSnapshotsUpdate: (
    callback: (snapshots: ServiceSnapshot[]) => void
  ) => () => void;
  onStorageUpdate: (callback: (storage: ConfigStorageState) => void) => () => void;
  onAppError: (callback: (message: string) => void) => () => void;
}
