import React, {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState
} from 'react';
import {
  Check,
  CheckSquare,
  ChevronDown,
  Download,
  FolderOpen,
  Globe,
  PanelLeftClose,
  PanelLeftOpen,
  Play,
  Save,
  Settings,
  Square,
  Terminal,
  Upload,
  X,
  Zap
} from 'lucide-react';
import {
  ConfigStorageState,
  LogLine,
  PtyChunk,
  RunOverrides,
  ServiceConfig,
  ServiceSnapshot,
  WorkspaceSwitchResult
} from '../shared/types';
import { BatchStartModal } from './components/BatchStartModal';
import { CommandFormModal } from './components/CommandFormModal';
import { CommandPaletteModal } from './components/CommandPaletteModal';
import { ConfirmActionModal } from './components/ConfirmActionModal';
import { ConsolePane } from './components/ConsolePane';
import { ProcessSidebar, SidebarTab } from './components/ProcessSidebar';
import { RunCommandModal } from './components/RunCommandModal';
import { ScanWorkspaceModal } from './components/ScanWorkspaceModal';
import { ServiceFormModal } from './components/ServiceFormModal';
import { SettingsModal, ThemePreference } from './components/SettingsModal';
import {
  FONT_PREFERENCES_STORAGE_KEY,
  FontPreferences,
  applyFontPreferences,
  loadFontPreferences,
  saveAndApplyFontPreferences
} from './utils/fontPreferences';
import { fileManagerName, pathsEqual } from './utils/platform';
import {
  extractConfigParams,
  formatDurationMs,
  isTaskConfig,
  saveLastRun,
  saveParamHistory
} from './utils/commandTemplate';

const MAX_RENDERER_LINES = 25_000;
const MAX_RENDERER_PTY_CHARS = 2 * 1024 * 1024;

function capPtyChunks(chunks: PtyChunk[]): PtyChunk[] {
  let total = 0;
  for (const c of chunks) total += c.data.length;
  if (total <= MAX_RENDERER_PTY_CHARS || chunks.length <= 1) return chunks;
  let start = 0;
  while (start < chunks.length - 1 && total > MAX_RENDERER_PTY_CHARS) {
    total -= chunks[start].data.length;
    start += 1;
  }
  return chunks.slice(start);
}

function appendPtyChunks(existing: PtyChunk[], incoming: PtyChunk[]): PtyChunk[] {
  const lastSeq = existing.length > 0 ? existing[existing.length - 1].seq : 0;
  let start = 0;
  while (start < incoming.length && incoming[start].seq <= lastSeq) start += 1;
  if (start === incoming.length) return existing;
  return capPtyChunks(existing.concat(start === 0 ? incoming : incoming.slice(start)));
}

function mergePtyHistory(history: PtyChunk[], live: PtyChunk[]): PtyChunk[] {
  return appendPtyChunks(capPtyChunks(history), live);
}

function capLines(lines: LogLine[]): LogLine[] {
  return lines.length > MAX_RENDERER_LINES
    ? lines.slice(lines.length - MAX_RENDERER_LINES)
    : lines;
}

/** Append live lines, skipping any already present (lines are ordered by `seq`). */
function appendLogLines(existing: LogLine[], incoming: LogLine[]): LogLine[] {
  const lastSeq = existing.length > 0 ? existing[existing.length - 1].seq : 0;
  let start = 0;
  while (start < incoming.length && incoming[start].seq <= lastSeq) start += 1;
  if (start === incoming.length) return existing;
  return capLines(existing.concat(start === 0 ? incoming : incoming.slice(start)));
}

/**
 * Combine a fetched history snapshot with lines that arrived live while it was in flight.
 * The history is authoritative up to its last line; live lines after that are kept.
 */
function mergeHistory(history: LogLine[], live: LogLine[]): LogLine[] {
  return appendLogLines(capLines(history), live);
}

interface ToastState {
  kind: 'success' | 'error';
  message: string;
}

export const App: React.FC = () => {
  const [themePreference, setThemePreference] = useState<ThemePreference>(() => {
    const saved = localStorage.getItem('msc.themePreference');
    if (saved === 'light' || saved === 'dark' || saved === 'system') return saved;
    return 'system';
  });
  const [systemIsDark, setSystemIsDark] = useState<boolean>(() =>
    window.matchMedia('(prefers-color-scheme: dark)').matches
  );

  const [services, setServices] = useState<ServiceSnapshot[]>([]);
  const [storage, setStorage] = useState<ConfigStorageState | null>(null);
  const [storageMenuOpen, setStorageMenuOpen] = useState(false);
  const [popoutServiceId, setPopoutServiceId] = useState<string | null>(null);
  const [selectedServiceId, setSelectedServiceId] = useState<string | null>(
    null
  );
  const [logsByService, setLogsByService] = useState<Record<string, LogLine[]>>(
    {}
  );
  const [ptyByService, setPtyByService] = useState<Record<string, PtyChunk[]>>(
    {}
  );
  const [clearCounterByService, setClearCounterByService] = useState<
    Record<string, number>
  >({});

  const [sidebarOpen, setSidebarOpen] = useState(true);
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    const raw = Number(localStorage.getItem('msc.sidebarWidth'));
    return Number.isFinite(raw) && raw >= 240 && raw <= 560 ? raw : 340;
  });

  const [formModalState, setFormModalState] = useState<{
    open: boolean;
    editing: ServiceConfig | null;
  }>({ open: false, editing: null });
  const [sidebarTab, setSidebarTab] = useState<SidebarTab>('services');
  const [commandFormModalState, setCommandFormModalState] = useState<{
    open: boolean;
    editing: ServiceConfig | null;
  }>({ open: false, editing: null });
  const [runModalCommand, setRunModalCommand] = useState<ServiceConfig | null>(
    null
  );
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [scanModalOpen, setScanModalOpen] = useState(false);
  const [batchStartModalOpen, setBatchStartModalOpen] = useState(false);
  const [settingsModalOpen, setSettingsModalOpen] = useState(false);
  const [pendingSwitchAction, setPendingSwitchAction] = useState<
    | { kind: 'global' }
    | { kind: 'workspace'; folderPath?: string }
    | { kind: 'save-copy' }
    | null
  >(null);
  const [fontPreferences, setFontPreferences] = useState<FontPreferences>(() =>
    loadFontPreferences()
  );
  const [toast, setToast] = useState<ToastState | null>(null);

  const toastTimerRef = useRef<number | null>(null);
  const fetchedLogIdsRef = useRef<Set<string>>(new Set());
  const fetchedPtyIdsRef = useRef<Set<string>>(new Set());
  const terminalSizeRef = useRef<{ cols: number; rows: number }>({
    cols: 120,
    rows: 32
  });
  const storageMenuRef = useRef<HTMLDivElement | null>(null);
  const prevTaskStatusRef = useRef<Map<string, string>>(new Map());

  const showToast = useCallback(
    (message: string, kind: ToastState['kind'] = 'success') => {
      setToast({ message, kind });
      if (toastTimerRef.current) {
        window.clearTimeout(toastTimerRef.current);
      }
      // Errors stay up longer so there is time to read file paths in them.
      toastTimerRef.current = window.setTimeout(
        () => {
          setToast(null);
        },
        kind === 'error' ? 8000 : 2800
      );
    },
    []
  );

  // Theme management
  useEffect(() => {
    const mq = window.matchMedia('(prefers-color-scheme: dark)');
    const onChange = (e: MediaQueryListEvent) => setSystemIsDark(e.matches);
    mq.addEventListener('change', onChange);
    return () => mq.removeEventListener('change', onChange);
  }, []);

  const effectiveDark =
    themePreference === 'dark' ||
    (themePreference === 'system' && systemIsDark);

  useEffect(() => {
    document.documentElement.setAttribute(
      'data-theme',
      effectiveDark ? 'dark' : 'light'
    );
    localStorage.setItem('msc.themePreference', themePreference);
    void window.serviceConsole.setThemeSource(themePreference);
  }, [effectiveDark, themePreference]);

  useLayoutEffect(() => {
    applyFontPreferences(fontPreferences);
  }, [fontPreferences]);

  const handleChangeFonts = useCallback((next: FontPreferences) => {
    saveAndApplyFontPreferences(next);
    setFontPreferences(next);
  }, []);

  useEffect(() => {
    const onStorage = (e: StorageEvent) => {
      if (e.key === FONT_PREFERENCES_STORAGE_KEY) {
        const next = loadFontPreferences();
        setFontPreferences(next);
        applyFontPreferences(next);
      } else if (
        e.key === 'msc.themePreference' &&
        (e.newValue === 'system' ||
          e.newValue === 'light' ||
          e.newValue === 'dark')
      ) {
        setThemePreference(e.newValue);
      }
    };
    window.addEventListener('storage', onStorage);
    return () => window.removeEventListener('storage', onStorage);
  }, []);

  // Bootstrap & live IPC subscriptions
  useEffect(() => {
    let mounted = true;

    void window.serviceConsole.bootstrap().then(async (data) => {
      if (!mounted) return;
      setServices(data.services);
      setStorage(data.storage);
      setPopoutServiceId(data.popoutServiceId);

      const initialId =
        data.popoutServiceId ?? data.services[0]?.config.id ?? null;
      setSelectedServiceId(initialId);

      if (initialId) {
        const initialSnap = data.services.find((s) => s.config.id === initialId);
        if (initialSnap && isTaskConfig(initialSnap.config)) {
          fetchedPtyIdsRef.current.add(initialId);
          const history = await window.serviceConsole.getPtyHistory(initialId);
          if (!mounted) return;
          setPtyByService((prev) => ({
            ...prev,
            [initialId]: mergePtyHistory(history, prev[initialId] ?? [])
          }));
        } else {
          fetchedLogIdsRef.current.add(initialId);
          const initialLogs = await window.serviceConsole.getLogs(initialId);
          if (!mounted) return;
          setLogsByService((prev) => ({
            ...prev,
            [initialId]: mergeHistory(initialLogs, prev[initialId] ?? [])
          }));
        }
      }
    });

    const offSnapshots = window.serviceConsole.onSnapshotsUpdate((snapshots) => {
      setServices(snapshots);
      setSelectedServiceId((cur) => {
        if (cur && snapshots.some((s) => s.config.id === cur)) return cur;
        return snapshots[0]?.config.id ?? null;
      });
    });

    const offStorage = window.serviceConsole.onStorageUpdate((nextStorage) => {
      setStorage(nextStorage);
    });

    const offRuntime = window.serviceConsole.onRuntimeUpdate((runtime) => {
      setServices((prev) =>
        prev.map((s) =>
          s.config.id === runtime.serviceId ? { ...s, runtime } : s
        )
      );
    });

    const offLogBatch = window.serviceConsole.onLogBatch((batch) => {
      setLogsByService((prev) => {
        const existing = prev[batch.serviceId] ?? [];
        const next = appendLogLines(existing, batch.lines);
        return next === existing ? prev : { ...prev, [batch.serviceId]: next };
      });
    });

    const offPtyOutput = window.serviceConsole.onPtyOutput((evt) => {
      setPtyByService((prev) => {
        const existing = prev[evt.serviceId] ?? [];
        const next = appendPtyChunks(existing, evt.chunks);
        return next === existing ? prev : { ...prev, [evt.serviceId]: next };
      });
    });

    const offCleared = window.serviceConsole.onLogCleared(({ serviceId }) => {
      setLogsByService((prev) => ({ ...prev, [serviceId]: [] }));
      setPtyByService((prev) => ({ ...prev, [serviceId]: [] }));
      setClearCounterByService((prev) => ({
        ...prev,
        [serviceId]: (prev[serviceId] ?? 0) + 1
      }));
    });

    const offAppError = window.serviceConsole.onAppError((message) => {
      showToast(message, 'error');
    });

    return () => {
      mounted = false;
      offSnapshots();
      offStorage();
      offRuntime();
      offLogBatch();
      offPtyOutput();
      offCleared();
      offAppError();
    };
  }, [showToast]);

  // Tell the user when their config file could not be read (a backup was made).
  useEffect(() => {
    if (storage?.loadWarning) showToast(storage.loadWarning, 'error');
  }, [storage?.loadWarning, showToast]);

  // Close workspace dropdown when clicking outside
  useEffect(() => {
    if (!storageMenuOpen) return;
    const onPointerDown = (e: MouseEvent) => {
      if (
        storageMenuRef.current &&
        !storageMenuRef.current.contains(e.target as Node)
      ) {
        setStorageMenuOpen(false);
      }
    };
    window.addEventListener('mousedown', onPointerDown);
    return () => window.removeEventListener('mousedown', onPointerDown);
  }, [storageMenuOpen]);

  // Load log / PTY history on demand when selecting a service or command
  const handleSelectService = useCallback(
    async (id: string) => {
      setSelectedServiceId(id);
      const snap = services.find((s) => s.config.id === id);
      if (snap && isTaskConfig(snap.config)) {
        if (!fetchedPtyIdsRef.current.has(id)) {
          fetchedPtyIdsRef.current.add(id);
          try {
            const history = await window.serviceConsole.getPtyHistory(id);
            setPtyByService((prev) => ({
              ...prev,
              [id]: mergePtyHistory(history, prev[id] ?? [])
            }));
          } catch {
            fetchedPtyIdsRef.current.delete(id);
          }
        }
        return;
      }

      if (!fetchedLogIdsRef.current.has(id)) {
        fetchedLogIdsRef.current.add(id);
        try {
          const history = await window.serviceConsole.getLogs(id);
          setLogsByService((prev) => ({
            ...prev,
            [id]: mergeHistory(history, prev[id] ?? [])
          }));
        } catch {
          // Allow a retry next time the service is selected
          fetchedLogIdsRef.current.delete(id);
        }
      }
    },
    [services]
  );

  const handleCopyText = useCallback(
    async (text: string, label: string) => {
      await window.serviceConsole.writeClipboard(text);
      showToast(`Copied ${label} to clipboard`);
    },
    [showToast]
  );

  const handleSaveLog = useCallback(
    async (serviceName: string, content: string) => {
      const safe = serviceName.replace(/[^a-zA-Z0-9._-]+/g, '-');
      const saved = await window.serviceConsole.saveLogText(
        `${safe}.log`,
        content
      );
      if (saved) showToast(`Saved ${safe}.log`);
    },
    [showToast]
  );

  const handleKillPort = useCallback(
    async (port: number) => {
      const res = await window.serviceConsole.killPort(port);
      if (res.error) {
        showToast(res.error, 'error');
      } else if (res.killedPids.length > 0) {
        showToast(
          `Killed PID ${res.killedPids.join(', ')} on port ${port}`
        );
      } else {
        showToast(`No listening process found on port ${port}`, 'error');
      }
    },
    [showToast]
  );

  const handleDeleteService = useCallback(
    async (id: string): Promise<boolean> => {
      const target = services.find((s) => s.config.id === id);
      if (!target) return false;
      if (
        !window.confirm(
          `Remove "${target.config.name}" from configured processes?`
        )
      ) {
        return false;
      }
      await window.serviceConsole.deleteService(id);
      fetchedLogIdsRef.current.delete(id);
      fetchedPtyIdsRef.current.delete(id);
      setLogsByService((prev) => {
        if (!(id in prev)) return prev;
        const next = { ...prev };
        delete next[id];
        return next;
      });
      setPtyByService((prev) => {
        if (!(id in prev)) return prev;
        const next = { ...prev };
        delete next[id];
        return next;
      });
      showToast(`Removed ${target.config.name}`);
      return true;
    },
    [services, showToast]
  );

  const handleSidebarResizeStart = (e: React.MouseEvent) => {
    e.preventDefault();
    const startX = e.clientX;
    const startWidth = sidebarWidth;

    const onMove = (ev: MouseEvent) => {
      const next = Math.min(560, Math.max(240, startWidth + ev.clientX - startX));
      setSidebarWidth(next);
      localStorage.setItem('msc.sidebarWidth', String(next));
    };

    const onUp = () => {
      window.removeEventListener('mousemove', onMove);
      window.removeEventListener('mouseup', onUp);
    };

    window.addEventListener('mousemove', onMove);
    window.addEventListener('mouseup', onUp);
  };

  const activeServiceId = popoutServiceId ?? selectedServiceId;
  const activeSnapshot = useMemo(
    () => services.find((s) => s.config.id === activeServiceId) ?? null,
    [services, activeServiceId]
  );
  const activeLogs = activeServiceId
    ? logsByService[activeServiceId] ?? []
    : [];
  const activePtyChunks = activeServiceId
    ? ptyByService[activeServiceId] ?? []
    : [];
  const activePtyClearCounter = activeServiceId
    ? clearCounterByService[activeServiceId] ?? 0
    : 0;

  const serviceItems = useMemo(
    () => services.filter((s) => !isTaskConfig(s.config)),
    [services]
  );
  const commandItems = useMemo(
    () => services.filter((s) => isTaskConfig(s.config)),
    [services]
  );

  const existingGroups = useMemo(() => {
    const set = new Set<string>(['Default']);
    for (const s of serviceItems) {
      if (s.config.group) set.add(s.config.group);
    }
    return Array.from(set);
  }, [serviceItems]);

  const existingCommandGroups = useMemo(() => {
    const set = new Set<string>(['Default']);
    for (const s of commandItems) {
      if (s.config.group) set.add(s.config.group);
    }
    return Array.from(set);
  }, [commandItems]);

  const runningServices = useMemo(
    () =>
      services.filter(
        (s) =>
          s.runtime.status === 'running' || s.runtime.status === 'starting'
      ),
    [services]
  );
  const runningCount = runningServices.length;
  const runningServiceCount = useMemo(
    () => runningServices.filter((s) => !isTaskConfig(s.config)).length,
    [runningServices]
  );

  // Persist last-run summaries for one-off commands in localStorage and notify if finished in background.
  useEffect(() => {
    const prev = prevTaskStatusRef.current;
    for (const snap of services) {
      if (!isTaskConfig(snap.config)) continue;
      const status = snap.runtime.status;
      const prevStatus = prev.get(snap.config.id);
      if (
        (prevStatus === 'running' || prevStatus === 'starting') &&
        (status === 'stopped' || status === 'crashed') &&
        snap.runtime.startedAt !== null &&
        snap.runtime.stoppedAt !== null
      ) {
        const exitCode = snap.runtime.exitCode ?? null;
        const durationMs = Math.max(
          0,
          snap.runtime.stoppedAt - snap.runtime.startedAt
        );
        const succeeded = exitCode === 0;
        saveLastRun(snap.config.id, {
          at: snap.runtime.stoppedAt,
          exitCode,
          durationMs,
          status: succeeded ? 'succeeded' : 'failed'
        });
        if (activeServiceId !== snap.config.id) {
          showToast(
            succeeded
              ? `"${snap.config.name}" succeeded (${formatDurationMs(durationMs)})`
              : `"${snap.config.name}" failed (exit ${exitCode ?? -1})`,
            succeeded ? 'success' : 'error'
          );
        }
      }
      prev.set(snap.config.id, status);
    }
  }, [services, activeServiceId, showToast]);

  const applySwitchResult = useCallback(
    (res: WorkspaceSwitchResult | null) => {
      if (!res) return;
      fetchedLogIdsRef.current.clear();
      fetchedPtyIdsRef.current.clear();
      setLogsByService({});
      setPtyByService({});
      setClearCounterByService({});
      setStorage(res.storage);
      setServices(res.services);
      setSelectedServiceId(res.services[0]?.config.id ?? null);
      setStorageMenuOpen(false);
      setRunModalCommand(null);
      setPaletteOpen(false);
      if (res.storage.mode === 'global') {
        showToast('Switched to Global profile');
      } else if (res.createdNewFile) {
        showToast(
          `Created workspace config at ${res.storage.configFilePath}`
        );
      } else {
        showToast(
          `Opened workspace (${res.services.length} service${res.services.length === 1 ? '' : 's'})`
        );
      }
    },
    [showToast]
  );

  const executeSwitchGlobal = async () => {
    const res = await window.serviceConsole.switchToGlobal();
    applySwitchResult(res);
  };

  const executeOpenWorkspace = async (folderPath?: string) => {
    try {
      const res = await window.serviceConsole.openWorkspace(folderPath);
      applySwitchResult(res);
    } catch (err) {
      showToast(
        err instanceof Error ? err.message : 'Failed to open workspace',
        'error'
      );
    }
  };

  const executeSaveCopyToWorkspace = async () => {
    try {
      const res = await window.serviceConsole.saveCopyToWorkspace();
      applySwitchResult(res);
    } catch (err) {
      showToast(
        err instanceof Error ? err.message : 'Failed to save workspace copy',
        'error'
      );
    }
  };

  const handleSwitchGlobal = async () => {
    if (runningCount > 0) {
      setStorageMenuOpen(false);
      setPendingSwitchAction({ kind: 'global' });
      return;
    }
    await executeSwitchGlobal();
  };

  const handleOpenWorkspace = async (folderPath?: string) => {
    if (runningCount > 0) {
      setStorageMenuOpen(false);
      setPendingSwitchAction({ kind: 'workspace', folderPath });
      return;
    }
    await executeOpenWorkspace(folderPath);
  };

  const handleSaveCopyToWorkspace = async () => {
    if (runningCount > 0) {
      setStorageMenuOpen(false);
      setPendingSwitchAction({ kind: 'save-copy' });
      return;
    }
    await executeSaveCopyToWorkspace();
  };

  const handleStartSelectedServices = async (serviceIds: string[]) => {
    const toStart = serviceIds.filter((id) => {
      const snap = serviceItems.find((s) => s.config.id === id);
      return (
        snap &&
        snap.runtime.status !== 'running' &&
        snap.runtime.status !== 'starting' &&
        snap.runtime.status !== 'stopping'
      );
    });
    if (toStart.length === 0) {
      showToast('All selected services are already running');
      return;
    }
    await Promise.all(
      toStart.map((id) => window.serviceConsole.startService(id))
    );
    showToast(`Started ${toStart.length} selected service(s)`);
  };

  const executeRunCommand = useCallback(
    async (
      cfg: ServiceConfig,
      overrides?: RunOverrides,
      values?: Record<string, string>
    ) => {
      setSidebarTab('commands');
      void handleSelectService(cfg.id);
      if (values) saveParamHistory(cfg.id, values);
      const runOverrides: RunOverrides = {
        ...overrides,
        cols: overrides?.cols ?? terminalSizeRef.current.cols,
        rows: overrides?.rows ?? terminalSizeRef.current.rows
      };
      try {
        const rt = await window.serviceConsole.startService(
          cfg.id,
          runOverrides
        );
        if (!rt) {
          showToast(`Command "${cfg.name}" was not found`, 'error');
        }
      } catch (err) {
        showToast(
          err instanceof Error ? err.message : 'Failed to run command',
          'error'
        );
      }
    },
    [handleSelectService, showToast]
  );

  const runCommandInTerminal = useCallback(
    async (cfg: ServiceConfig, overrides?: RunOverrides) => {
      setSidebarTab('commands');
      void handleSelectService(cfg.id);
      try {
        const res = await window.serviceConsole.runInTerminal(
          cfg.id,
          overrides
        );
        if (!res.ok) {
          showToast(res.error || 'Failed to open external terminal', 'error');
        } else {
          showToast('Opened command in external terminal');
        }
      } catch (err) {
        showToast(
          err instanceof Error ? err.message : 'Failed to open external terminal',
          'error'
        );
      }
    },
    [handleSelectService, showToast]
  );

  const requestRunCommand = useCallback(
    (snap: ServiceSnapshot, withEdits = false) => {
      const cfg = snap.config;
      const params = extractConfigParams(cfg);
      const needsPrompt =
        withEdits ||
        params.length > 0 ||
        Boolean(cfg.stdinTemplate && cfg.stdinTemplate.trim()) ||
        Boolean(cfg.confirmBeforeRun) ||
        Boolean(cfg.dangerous);
      if (needsPrompt) {
        setSidebarTab('commands');
        void handleSelectService(cfg.id);
        setRunModalCommand(cfg);
      } else {
        void executeRunCommand(cfg);
      }
    },
    [executeRunCommand, handleSelectService]
  );

  const handleRunCommandNow = useCallback(
    (snap: ServiceSnapshot) => requestRunCommand(snap, false),
    [requestRunCommand]
  );

  const handleRunCommandWithEdits = useCallback(
    (snap: ServiceSnapshot) => requestRunCommand(snap, true),
    [requestRunCommand]
  );

  const handleRunInTerminal = useCallback(
    (snap: ServiceSnapshot) => {
      const cfg = snap.config;
      const params = extractConfigParams(cfg);
      const needsPrompt =
        params.length > 0 ||
        Boolean(cfg.stdinTemplate && cfg.stdinTemplate.trim()) ||
        Boolean(cfg.confirmBeforeRun) ||
        Boolean(cfg.dangerous);
      if (needsPrompt) {
        setSidebarTab('commands');
        void handleSelectService(cfg.id);
        setRunModalCommand(cfg);
      } else {
        void runCommandInTerminal(cfg);
      }
    },
    [handleSelectService, runCommandInTerminal]
  );

  const handleConsoleStart = useCallback(
    (id: string) => {
      const snap = services.find((s) => s.config.id === id);
      if (snap && isTaskConfig(snap.config)) {
        requestRunCommand(snap, false);
      } else {
        void window.serviceConsole.startService(id);
      }
    },
    [requestRunCommand, services]
  );

  const handleDuplicateCommand = useCallback(
    async (cfg: ServiceConfig) => {
      try {
        const snap = await window.serviceConsole.upsertService({
          ...cfg,
          id: undefined,
          name: `${cfg.name} (copy)`,
          order: undefined
        });
        setSidebarTab('commands');
        setSelectedServiceId(snap.config.id);
        showToast(`Duplicated ${cfg.name}`);
      } catch (err) {
        showToast(
          err instanceof Error ? err.message : 'Failed to duplicate command',
          'error'
        );
      }
    },
    [showToast]
  );

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (
        (e.ctrlKey || e.metaKey) &&
        !e.altKey &&
        e.key.toLowerCase() === 'k'
      ) {
        e.preventDefault();
        setPaletteOpen((open) => !open);
      }
    };
    window.addEventListener('keydown', onKeyDown, { capture: true });
    return () => window.removeEventListener('keydown', onKeyDown, { capture: true });
  }, []);

  const workspaceFolderLabel = storage?.workspaceRoot
    ? storage.workspaceRoot.split(/[/\\]/).filter(Boolean).pop() ||
      storage.workspaceRoot
    : null;

  // Pop-out Dedicated Console Window Mode
  if (popoutServiceId) {
    return (
      <div className="app-shell">
        <header className="top-bar">
          <div className="top-bar-left">
            <div className="app-title">
              <span
                title="ProcessSangam"
                style={{ display: 'inline-flex', alignItems: 'center' }}
              >
                <Terminal size={16} className="app-logo-icon" />
              </span>
              <span>{activeSnapshot?.config.name || 'Service Console'}</span>
              <span className="popout-badge">Pop-Out Window</span>
            </div>
          </div>
          <div className="top-bar-right">
            <button
              type="button"
              className="icon-btn"
              onClick={() => setSettingsModalOpen(true)}
              title="Settings (Theme & Fonts)"
            >
              <Settings size={15} />
            </button>
          </div>
        </header>

        <div className="workspace-body">
          <ConsolePane
            snapshot={activeSnapshot}
            logs={activeLogs}
            ptyChunks={activePtyChunks}
            ptyClearCounter={activePtyClearCounter}
            isDark={effectiveDark}
            isPopout
            consoleFont={fontPreferences.consoleFont}
            consoleFontSize={fontPreferences.consoleFontSize}
            onTerminalDimensionsChange={(cols, rows) => {
              terminalSizeRef.current = { cols, rows };
            }}
            onStart={handleConsoleStart}
            onStop={(id, force) =>
              void window.serviceConsole.stopService(id, force)
            }
            onRestart={(id) => void window.serviceConsole.restartService(id)}
            onClear={(id) => void window.serviceConsole.clearLogs(id)}
            onKillPort={(port) => void handleKillPort(port)}
            onCopyText={(text, label) => void handleCopyText(text, label)}
            onSaveLog={(name, content) => void handleSaveLog(name, content)}
            onRunWithEdits={(id) => {
              const snap = services.find((s) => s.config.id === id);
              if (snap) requestRunCommand(snap, true);
            }}
            onRunInTerminal={(id) => {
              const snap = services.find((s) => s.config.id === id);
              if (snap) handleRunInTerminal(snap);
            }}
            onEditCommand={(cfg) =>
              setCommandFormModalState({ open: true, editing: cfg })
            }
          />
        </div>

        {settingsModalOpen && (
          <SettingsModal
            themePreference={themePreference}
            onChangeTheme={setThemePreference}
            fontPreferences={fontPreferences}
            onChangeFonts={handleChangeFonts}
            onClose={() => {
              setSettingsModalOpen(false);
            }}
          />
        )}

        {toast && (
          <div className={`toast toast-${toast.kind}`}>
            <span>{toast.message}</span>
            <button
              type="button"
              className="icon-btn-xs"
              onClick={() => setToast(null)}
            >
              <X size={12} />
            </button>
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="app-shell">
      <header className="top-bar">
        <div className="top-bar-left">
          <button
            type="button"
            className="icon-btn"
            onClick={() => setSidebarOpen((o) => !o)}
            title={sidebarOpen ? 'Hide sidebar' : 'Show sidebar'}
          >
            {sidebarOpen ? (
              <PanelLeftClose size={16} />
            ) : (
              <PanelLeftOpen size={16} />
            )}
          </button>

          <span
            title="ProcessSangam"
            style={{ display: 'inline-flex', alignItems: 'center' }}
          >
            <Terminal size={16} className="app-logo-icon" />
          </span>

          <div className="storage-switcher" ref={storageMenuRef}>
            <button
              type="button"
              className={`storage-pill ${storage?.mode === 'workspace' ? 'is-workspace' : ''}`}
              onClick={() => setStorageMenuOpen((o) => !o)}
              title={
                storage
                  ? `Config file: ${storage.configFilePath}`
                  : 'Config storage'
              }
            >
              {storage?.mode === 'workspace' ? (
                <FolderOpen size={13} />
              ) : (
                <Globe size={13} />
              )}
              <span className="storage-pill-label">
                {storage?.mode === 'workspace'
                  ? `Workspace: ${workspaceFolderLabel}`
                  : 'Global Profile'}
              </span>
              <ChevronDown size={13} />
            </button>

            {storageMenuOpen && (
              <div className="storage-menu">
                <div className="storage-menu-section-title">Config Source</div>
                <button
                  type="button"
                  className={`storage-menu-item ${storage?.mode === 'global' ? 'active' : ''}`}
                  onClick={() => void handleSwitchGlobal()}
                >
                  <Globe size={14} />
                  <div className="storage-menu-item-text">
                    <span>Global Profile</span>
                    <small>User AppData (services.json)</small>
                  </div>
                  {storage?.mode === 'global' && <Check size={14} />}
                </button>

                <button
                  type="button"
                  className="storage-menu-item"
                  onClick={() => void handleOpenWorkspace()}
                >
                  <FolderOpen size={14} />
                  <div className="storage-menu-item-text">
                    <span>Open Workspace Folder...</span>
                    <small>Load or create processsangam.json</small>
                  </div>
                </button>

                <button
                  type="button"
                  className="storage-menu-item"
                  disabled={services.length === 0}
                  onClick={() => void handleSaveCopyToWorkspace()}
                >
                  <Save size={14} />
                  <div className="storage-menu-item-text">
                    <span>Save Current List to Workspace...</span>
                    <small>Copy services with relative paths</small>
                  </div>
                </button>

                <div className="storage-menu-divider" />

                <button
                  type="button"
                  className="storage-menu-item"
                  onClick={async () => {
                    setStorageMenuOpen(false);
                    try {
                      const imported =
                        await window.serviceConsole.importConfigs();
                      if (imported) {
                        showToast('Imported service configurations');
                      }
                    } catch (err) {
                      showToast(
                        err instanceof Error ? err.message : 'Import failed',
                        'error'
                      );
                    }
                  }}
                >
                  <Upload size={14} />
                  <div className="storage-menu-item-text">
                    <span>Import JSON...</span>
                    <small>Add services from a JSON file</small>
                  </div>
                </button>

                <button
                  type="button"
                  className="storage-menu-item"
                  disabled={services.length === 0}
                  onClick={async () => {
                    setStorageMenuOpen(false);
                    const ok = await window.serviceConsole.exportConfigs();
                    if (ok) showToast('Exported service configurations');
                  }}
                >
                  <Download size={14} />
                  <div className="storage-menu-item-text">
                    <span>Export JSON...</span>
                    <small>Save current service list to JSON</small>
                  </div>
                </button>

                <button
                  type="button"
                  className="storage-menu-item"
                  onClick={() => {
                    setStorageMenuOpen(false);
                    setSettingsModalOpen(true);
                  }}
                >
                  <Settings size={14} />
                  <div className="storage-menu-item-text">
                    <span>Settings...</span>
                    <small>Theme, UI &amp; console fonts</small>
                  </div>
                </button>

                {storage && storage.recentWorkspaces.length > 0 && (
                  <>
                    <div className="storage-menu-divider" />
                    <div className="storage-menu-section-title">
                      Recent Workspaces
                    </div>
                    {storage.recentWorkspaces.map((wsPath) => {
                      const isCurrent =
                        storage.mode === 'workspace' &&
                        pathsEqual(storage.workspaceRoot ?? '', wsPath);
                      const label =
                        wsPath.split(/[/\\]/).filter(Boolean).pop() || wsPath;
                      return (
                        <div key={wsPath} className="storage-recent-row">
                          <button
                            type="button"
                            className={`storage-menu-item ${isCurrent ? 'active' : ''}`}
                            onClick={() => void handleOpenWorkspace(wsPath)}
                            title={wsPath}
                          >
                            <FolderOpen size={14} />
                            <div className="storage-menu-item-text">
                              <span>{label}</span>
                              <small>{wsPath}</small>
                            </div>
                            {isCurrent && <Check size={14} />}
                          </button>
                          <button
                            type="button"
                            className="icon-btn-xs"
                            title="Remove from recent workspaces"
                            onClick={async (e) => {
                              e.stopPropagation();
                              const updated =
                                await window.serviceConsole.removeRecentWorkspace(
                                  wsPath
                                );
                              setStorage(updated);
                            }}
                          >
                            <X size={12} />
                          </button>
                        </div>
                      );
                    })}
                  </>
                )}

                {storage && (
                  <>
                    <div className="storage-menu-divider" />
                    <div className="storage-menu-path mono-text">
                      {storage.configFilePath}
                    </div>
                  </>
                )}
              </div>
            )}
          </div>

          <div className="toolbar-divider" />

          <button
            type="button"
            className="btn btn-start-subtle"
            disabled={serviceItems.length === 0}
            onClick={() => void window.serviceConsole.startAll()}
            title="Start all configured services (commands are never batch-started)"
          >
            <Play size={13} />
            Start All
          </button>

          <button
            type="button"
            className="btn btn-secondary"
            disabled={serviceItems.length === 0}
            onClick={() => setBatchStartModalOpen(true)}
            title="Choose which services to start (remembers excluded services)"
          >
            <CheckSquare size={13} />
            Start Selected...
          </button>

          <button
            type="button"
            className="btn btn-stop-subtle"
            disabled={runningServiceCount === 0}
            onClick={() => void window.serviceConsole.stopAll(false)}
            title="Stop all running services"
          >
            <Square size={12} />
            Stop All
          </button>

          <div className="toolbar-divider" />

          <button
            type="button"
            className="btn btn-secondary"
            disabled={commandItems.length === 0}
            onClick={() => setPaletteOpen(true)}
            title="Search and run a saved command (Ctrl/Cmd+K)"
          >
            <Zap size={13} />
            Quick Run
          </button>
        </div>

        <div className="top-bar-right">
          <span className="summary-pill">
            {runningCount} Running · {serviceItems.length} Services ·{' '}
            {commandItems.length} Commands
          </span>
        </div>
      </header>

      <div className="workspace-body">
        {sidebarOpen && (
          <>
            <div
              className="sidebar-container"
              style={{ width: `${sidebarWidth}px` }}
            >
              <ProcessSidebar
                services={services}
                sidebarTab={sidebarTab}
                onChangeTab={setSidebarTab}
                selectedServiceId={selectedServiceId}
                onOpenSettings={() => setSettingsModalOpen(true)}
                onAddService={() =>
                  setFormModalState({ open: true, editing: null })
                }
                onAddCommand={() =>
                  setCommandFormModalState({ open: true, editing: null })
                }
                onScanWorkspace={() => setScanModalOpen(true)}
                onSelectService={(id) => void handleSelectService(id)}
                onStartService={(id) =>
                  void window.serviceConsole.startService(id)
                }
                onStopService={(id, force) =>
                  void window.serviceConsole.stopService(id, force)
                }
                onRestartService={(id) =>
                  void window.serviceConsole.restartService(id)
                }
                onEditService={(cfg) =>
                  setFormModalState({ open: true, editing: cfg })
                }
                onEditCommand={(cfg) =>
                  setCommandFormModalState({ open: true, editing: cfg })
                }
                onRunCommand={handleRunCommandNow}
                onRunCommandWithEdits={handleRunCommandWithEdits}
                onRunInTerminal={handleRunInTerminal}
                onDuplicateCommand={(cfg) => void handleDuplicateCommand(cfg)}
                onPopoutService={(id, name) =>
                  void window.serviceConsole.openPopout(id, name)
                }
                onShowInExplorer={async (cwd) => {
                  const res = await window.serviceConsole.showInExplorer(cwd);
                  if (!res.ok) {
                    showToast(res.error || `Failed to open ${fileManagerName}`, 'error');
                  }
                }}
                onOpenTerminal={async (cwd) => {
                  const res = await window.serviceConsole.openTerminal(cwd);
                  if (!res.ok) {
                    showToast(res.error || 'Failed to open Terminal', 'error');
                  }
                }}
                onReorderService={(draggedId, targetId, position) =>
                  void window.serviceConsole.reorderService(
                    draggedId,
                    targetId,
                    position
                  )
                }
                onStartGroup={(group) =>
                  void window.serviceConsole.startGroup(group)
                }
                onStopGroup={(group) =>
                  void window.serviceConsole.stopGroup(group)
                }
                onCopyText={(text, label) => void handleCopyText(text, label)}
              />
            </div>
            <div
              className="sidebar-resizer"
              onMouseDown={handleSidebarResizeStart}
              title="Drag to resize sidebar"
            />
          </>
        )}

        <ConsolePane
          snapshot={activeSnapshot}
          logs={activeLogs}
          ptyChunks={activePtyChunks}
          ptyClearCounter={activePtyClearCounter}
          isDark={effectiveDark}
          consoleFont={fontPreferences.consoleFont}
          consoleFontSize={fontPreferences.consoleFontSize}
          onTerminalDimensionsChange={(cols, rows) => {
            terminalSizeRef.current = { cols, rows };
          }}
          onStart={handleConsoleStart}
          onStop={(id, force) =>
            void window.serviceConsole.stopService(id, force)
          }
          onRestart={(id) => void window.serviceConsole.restartService(id)}
          onClear={(id) => void window.serviceConsole.clearLogs(id)}
          onPopout={(id, name) =>
            void window.serviceConsole.openPopout(id, name)
          }
          onKillPort={(port) => void handleKillPort(port)}
          onCopyText={(text, label) => void handleCopyText(text, label)}
          onSaveLog={(name, content) => void handleSaveLog(name, content)}
          onRunWithEdits={(id) => {
            const snap = services.find((s) => s.config.id === id);
            if (snap) requestRunCommand(snap, true);
          }}
          onRunInTerminal={(id) => {
            const snap = services.find((s) => s.config.id === id);
            if (snap) handleRunInTerminal(snap);
          }}
          onEditCommand={(cfg) =>
            setCommandFormModalState({ open: true, editing: cfg })
          }
        />
      </div>

      {formModalState.open && (
        <ServiceFormModal
          initial={formModalState.editing}
          defaultCwd={storage?.workspaceRoot ?? ''}
          existingGroups={existingGroups}
          onClose={() => setFormModalState({ open: false, editing: null })}
          onDelete={async (id) => {
            const removed = await handleDeleteService(id);
            if (removed) {
              setFormModalState({ open: false, editing: null });
            }
          }}
          onSave={async (data) => {
            const snap = await window.serviceConsole.upsertService(data);
            setSelectedServiceId(snap.config.id);
            showToast(
              formModalState.editing
                ? `Updated ${snap.config.name}`
                : `Added ${snap.config.name}`
            );
          }}
        />
      )}

      {scanModalOpen && (
        <ScanWorkspaceModal
          onClose={() => setScanModalOpen(false)}
          onImport={async (configs) => {
            const updated = await window.serviceConsole.importMany(
              configs,
              false
            );
            if (!selectedServiceId && updated.length > 0) {
              setSelectedServiceId(updated[0].config.id);
            }
            showToast(`Imported ${configs.length} item(s)`);
          }}
        />
      )}

      {commandFormModalState.open && (
        <CommandFormModal
          initial={commandFormModalState.editing}
          defaultCwd={storage?.workspaceRoot ?? ''}
          existingGroups={existingCommandGroups}
          platform={window.serviceConsole.platform}
          onClose={() =>
            setCommandFormModalState({ open: false, editing: null })
          }
          onDelete={async (id) => {
            const removed = await handleDeleteService(id);
            if (removed) {
              setCommandFormModalState({ open: false, editing: null });
            }
          }}
          onSave={async (data) => {
            const snap = await window.serviceConsole.upsertService(data);
            setSidebarTab('commands');
            setSelectedServiceId(snap.config.id);
            showToast(
              commandFormModalState.editing
                ? `Updated ${snap.config.name}`
                : `Added ${snap.config.name}`
            );
          }}
        />
      )}

      {runModalCommand && (
        <RunCommandModal
          key={runModalCommand.id}
          config={runModalCommand}
          onClose={() => setRunModalCommand(null)}
          onRun={async (overrides, values) => {
            if (!runModalCommand) return;
            await executeRunCommand(runModalCommand, overrides, values);
          }}
          onRunInTerminal={async (overrides, values) => {
            if (!runModalCommand) return;
            saveParamHistory(runModalCommand.id, values);
            await runCommandInTerminal(runModalCommand, overrides);
          }}
        />
      )}

      {paletteOpen && (
        <CommandPaletteModal
          commands={commandItems}
          onClose={() => setPaletteOpen(false)}
          onPick={(snap, { edits }) => requestRunCommand(snap, edits)}
        />
      )}

      {batchStartModalOpen && (
        <BatchStartModal
          services={serviceItems}
          onStartSelected={handleStartSelectedServices}
          onClose={() => setBatchStartModalOpen(false)}
        />
      )}

      {pendingSwitchAction && (
        <ConfirmActionModal
          title="Stop Running Processes?"
          description={`${runningCount} process${runningCount === 1 ? ' is' : 'es are'} currently running. Switching configs will stop them before loading the new profile.`}
          confirmLabel="Stop All & Switch"
          runningServices={runningServices}
          onCancel={() => setPendingSwitchAction(null)}
          onConfirm={() => {
            const action = pendingSwitchAction;
            setPendingSwitchAction(null);
            if (action.kind === 'global') {
              void executeSwitchGlobal();
            } else if (action.kind === 'workspace') {
              void executeOpenWorkspace(action.folderPath);
            } else {
              void executeSaveCopyToWorkspace();
            }
          }}
        />
      )}

      {settingsModalOpen && (
        <SettingsModal
          themePreference={themePreference}
          onChangeTheme={setThemePreference}
          fontPreferences={fontPreferences}
          onChangeFonts={handleChangeFonts}
          onClose={() => {
            saveAndApplyFontPreferences(fontPreferences);
            setSettingsModalOpen(false);
          }}
        />
      )}

      {toast && (
        <div className={`toast toast-${toast.kind}`}>
          <span>{toast.message}</span>
          <button
            type="button"
            className="icon-btn-xs"
            onClick={() => setToast(null)}
          >
            <X size={12} />
          </button>
        </div>
      )}
    </div>
  );
};
