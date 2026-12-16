import React, { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertCircle,
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  Copy,
  Edit3,
  ExternalLink,
  FolderOpen,
  FolderSearch,
  GripVertical,
  Play,
  Plus,
  RotateCw,
  Search,
  Settings,
  Square,
  SquareMinus,
  SquarePlus,
  Terminal,
  X,
  XCircle
} from 'lucide-react';
import { ServiceConfig, ServiceSnapshot } from '../../shared/types';
import {
  commandPreview,
  extractConfigParams,
  formatDurationMs,
  formatRelativeTime,
  getTaskState,
  isTaskConfig,
  loadLastRun,
  shellBadgeLabel,
  TaskDisplayState
} from '../utils/commandTemplate';
import { revealInFileManagerLabel } from '../utils/platform';

export type SidebarTab = 'services' | 'commands';

interface ProcessSidebarProps {
  services: ServiceSnapshot[];
  sidebarTab: SidebarTab;
  onChangeTab: (tab: SidebarTab) => void;
  selectedServiceId: string | null;
  onOpenSettings: () => void;
  onAddService: () => void;
  onAddCommand: () => void;
  onScanWorkspace: () => void;
  onSelectService: (id: string) => void;
  onStartService: (id: string) => void;
  onStopService: (id: string, force?: boolean) => void;
  onRestartService: (id: string) => void;
  onEditService: (config: ServiceConfig) => void;
  onEditCommand: (config: ServiceConfig) => void;
  onRunCommand: (snapshot: ServiceSnapshot) => void;
  onRunCommandWithEdits: (snapshot: ServiceSnapshot) => void;
  onRunInTerminal: (snapshot: ServiceSnapshot) => void;
  onDuplicateCommand: (config: ServiceConfig) => void;
  onPopoutService: (id: string, name: string) => void;
  onShowInExplorer: (cwd: string) => void;
  onOpenTerminal: (cwd: string) => void;
  onReorderService: (
    draggedId: string,
    targetId: string,
    position: 'before' | 'after'
  ) => void;
  onStartGroup: (group: string) => void;
  onStopGroup: (group: string) => void;
  onCopyText: (text: string, label: string) => void;
}

type SidebarFilter =
  | 'all'
  | 'running'
  | 'stopped'
  | 'errors'
  | 'passed'
  | 'failed';

interface ContextMenuState {
  x: number;
  y: number;
  snapshot: ServiceSnapshot;
}

function taskCardStatus(state: TaskDisplayState): string {
  switch (state) {
    case 'running':
      return 'running';
    case 'stopping':
      return 'stopping';
    case 'succeeded':
      return 'succeeded';
    case 'failed':
      return 'crashed';
    default:
      return 'stopped';
  }
}

export const ProcessSidebar: React.FC<ProcessSidebarProps> = ({
  services,
  sidebarTab,
  onChangeTab,
  selectedServiceId,
  onOpenSettings,
  onAddService,
  onAddCommand,
  onScanWorkspace,
  onSelectService,
  onStartService,
  onStopService,
  onRestartService,
  onEditService,
  onEditCommand,
  onRunCommand,
  onRunCommandWithEdits,
  onRunInTerminal,
  onDuplicateCommand,
  onPopoutService,
  onShowInExplorer,
  onOpenTerminal,
  onReorderService,
  onStartGroup,
  onStopGroup,
  onCopyText
}) => {
  const [query, setQuery] = useState('');
  const [filterMode, setFilterMode] = useState<SidebarFilter>('all');
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(
    new Set()
  );

  const [draggedId, setDraggedId] = useState<string | null>(null);
  const [dropTarget, setDropTarget] = useState<{
    id: string;
    position: 'before' | 'after';
  } | null>(null);

  const [contextMenu, setContextMenu] = useState<ContextMenuState | null>(null);
  const contextMenuRef = useRef<HTMLDivElement | null>(null);

  const serviceItems = useMemo(
    () => services.filter((s) => !isTaskConfig(s.config)),
    [services]
  );
  const commandItems = useMemo(
    () => services.filter((s) => isTaskConfig(s.config)),
    [services]
  );
  const tabItems = sidebarTab === 'commands' ? commandItems : serviceItems;
  const runningCommandsCount = useMemo(
    () =>
      commandItems.filter(
        (s) =>
          s.runtime.status === 'running' ||
          s.runtime.status === 'starting' ||
          s.runtime.status === 'stopping'
      ).length,
    [commandItems]
  );

  useEffect(() => {
    setFilterMode('all');
  }, [sidebarTab]);

  useEffect(() => {
    if (!contextMenu) return;
    const onPointerDown = (e: MouseEvent) => {
      if (
        contextMenuRef.current &&
        !contextMenuRef.current.contains(e.target as Node)
      ) {
        setContextMenu(null);
      }
    };
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') setContextMenu(null);
    };
    window.addEventListener('mousedown', onPointerDown);
    window.addEventListener('keydown', onKeyDown);
    return () => {
      window.removeEventListener('mousedown', onPointerDown);
      window.removeEventListener('keydown', onKeyDown);
    };
  }, [contextMenu]);

  const grouped = useMemo(() => {
    const q = query.trim().toLowerCase();
    const groups = new Map<string, ServiceSnapshot[]>();

    for (const snap of tabItems) {
      const { config, runtime } = snap;
      const isRunning =
        runtime.status === 'running' ||
        runtime.status === 'starting' ||
        runtime.status === 'stopping';
      const taskState = getTaskState(runtime);

      if (sidebarTab === 'commands') {
        if (filterMode === 'running' && !isRunning) continue;
        if (filterMode === 'passed' && taskState !== 'succeeded') continue;
        if (filterMode === 'failed' && taskState !== 'failed') continue;
      } else {
        if (filterMode === 'running' && !isRunning) continue;
        if (filterMode === 'stopped' && isRunning) continue;
        if (
          filterMode === 'errors' &&
          runtime.errorCount === 0 &&
          runtime.status !== 'crashed'
        ) {
          continue;
        }
      }

      if (q) {
        const matches =
          config.name.toLowerCase().includes(q) ||
          config.group.toLowerCase().includes(q) ||
          config.command.toLowerCase().includes(q) ||
          (config.description ?? '').toLowerCase().includes(q) ||
          (config.scriptPath ?? '').toLowerCase().includes(q) ||
          (config.shell ?? '').toLowerCase().includes(q) ||
          config.type.toLowerCase().includes(q) ||
          String(runtime.pid ?? '').includes(q) ||
          runtime.detectedPorts.some((p) => String(p).includes(q));
        if (!matches) continue;
      }

      const list = groups.get(config.group) ?? [];
      list.push(snap);
      groups.set(config.group, list);
    }

    return Array.from(groups.entries());
  }, [tabItems, sidebarTab, query, filterMode]);

  const toggleGroup = (group: string) => {
    setCollapsedGroups((prev) => {
      const next = new Set(prev);
      if (next.has(group)) next.delete(group);
      else next.add(group);
      return next;
    });
  };

  const openContextMenu = (e: React.MouseEvent, snap: ServiceSnapshot) => {
    e.preventDefault();
    e.stopPropagation();
    const menuWidth = 225;
    const menuHeight = isTaskConfig(snap.config) ? 390 : 270;
    const x = Math.max(
      8,
      Math.min(e.clientX, window.innerWidth - menuWidth - 8)
    );
    const y = Math.max(
      8,
      Math.min(e.clientY, window.innerHeight - menuHeight - 8)
    );
    setContextMenu({ x, y, snapshot: snap });
  };

  const handleDragStart = (e: React.DragEvent, id: string) => {
    setDraggedId(id);
    setContextMenu(null);
    e.dataTransfer.effectAllowed = 'move';
    e.dataTransfer.setData('text/plain', id);
  };

  const handleDragOver = (e: React.DragEvent, targetId: string) => {
    if (!draggedId || draggedId === targetId) return;
    e.preventDefault();
    e.dataTransfer.dropEffect = 'move';
    const rect = (e.currentTarget as HTMLElement).getBoundingClientRect();
    const position: 'before' | 'after' =
      e.clientY - rect.top < rect.height / 2 ? 'before' : 'after';
    setDropTarget((prev) =>
      prev && prev.id === targetId && prev.position === position
        ? prev
        : { id: targetId, position }
    );
  };

  const handleDrop = (e: React.DragEvent, targetId: string) => {
    e.preventDefault();
    const sourceId = draggedId || e.dataTransfer.getData('text/plain');
    const pos = dropTarget?.id === targetId ? dropTarget.position : 'before';
    setDraggedId(null);
    setDropTarget(null);
    if (sourceId && sourceId !== targetId) {
      onReorderService(sourceId, targetId, pos);
    }
  };

  const handleDragEnd = () => {
    setDraggedId(null);
    setDropTarget(null);
  };

  const commandCounts = useMemo(() => {
    const running = commandItems.filter((s) => {
      const st = s.runtime.status;
      return st === 'running' || st === 'starting' || st === 'stopping';
    }).length;
    const passed = commandItems.filter(
      (s) => getTaskState(s.runtime) === 'succeeded'
    ).length;
    const failed = commandItems.filter(
      (s) => getTaskState(s.runtime) === 'failed'
    ).length;
    return { running, passed, failed };
  }, [commandItems]);

  const serviceCounts = useMemo(() => {
    const running = serviceItems.filter(
      (s) =>
        s.runtime.status === 'running' ||
        s.runtime.status === 'starting' ||
        s.runtime.status === 'stopping'
    ).length;
    const stopped = serviceItems.filter(
      (s) =>
        s.runtime.status !== 'running' &&
        s.runtime.status !== 'starting' &&
        s.runtime.status !== 'stopping'
    ).length;
    const errors = serviceItems.filter(
      (s) => s.runtime.errorCount > 0 || s.runtime.status === 'crashed'
    ).length;
    return { running, stopped, errors };
  }, [serviceItems]);

  const isCommandsTab = sidebarTab === 'commands';

  return (
    <aside className="sidebar">
      <div className="sidebar-controls">
        <div
          className="sidebar-mode-tabs"
          role="tablist"
          aria-label="Sidebar mode"
        >
          <button
            type="button"
            role="tab"
            aria-selected={!isCommandsTab}
            className={`sidebar-mode-tab ${!isCommandsTab ? 'active' : ''}`}
            onClick={() => onChangeTab('services')}
          >
            Services
            <span className="mode-tab-count">{serviceItems.length}</span>
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={isCommandsTab}
            className={`sidebar-mode-tab ${isCommandsTab ? 'active' : ''}`}
            onClick={() => onChangeTab('commands')}
          >
            Commands
            <span className="mode-tab-count">{commandItems.length}</span>
            {!isCommandsTab && runningCommandsCount > 0 && (
              <span
                className="mode-tab-running-dot"
                title={`${runningCommandsCount} command(s) currently running`}
              />
            )}
          </button>
        </div>

        <div className="sidebar-top-actions">
          <button
            type="button"
            className="btn btn-primary sidebar-action-btn"
            onClick={isCommandsTab ? onAddCommand : onAddService}
          >
            <Plus size={14} />
            {isCommandsTab ? 'Add Command' : 'Add Process'}
          </button>
          <button
            type="button"
            className="btn btn-secondary sidebar-action-btn"
            onClick={onScanWorkspace}
            title="Scan a folder for services and local scripts"
          >
            <FolderSearch size={14} />
            Scan Folder
          </button>
        </div>

        <div className="sidebar-search-box">
          <Search size={13} className="search-icon" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder={
              isCommandsTab
                ? 'Filter commands, scripts, groups...'
                : 'Filter services, commands, PID, port...'
            }
          />
          {query && (
            <button
              type="button"
              className="icon-btn-xs"
              onClick={() => setQuery('')}
              title="Clear filter"
            >
              <X size={12} />
            </button>
          )}
        </div>

        <div className="sidebar-filter-tabs">
          {isCommandsTab ? (
            <>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'all' ? 'active' : ''}`}
                onClick={() => setFilterMode('all')}
              >
                All ({commandItems.length})
              </button>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'running' ? 'active' : ''}`}
                onClick={() => setFilterMode('running')}
              >
                Run ({commandCounts.running})
              </button>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'passed' ? 'active' : ''}`}
                onClick={() => setFilterMode('passed')}
              >
                Passed ({commandCounts.passed})
              </button>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'failed' ? 'active' : ''}`}
                onClick={() => setFilterMode('failed')}
              >
                Failed ({commandCounts.failed})
              </button>
            </>
          ) : (
            <>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'all' ? 'active' : ''}`}
                onClick={() => setFilterMode('all')}
              >
                All ({serviceItems.length})
              </button>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'running' ? 'active' : ''}`}
                onClick={() => setFilterMode('running')}
              >
                Run ({serviceCounts.running})
              </button>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'stopped' ? 'active' : ''}`}
                onClick={() => setFilterMode('stopped')}
              >
                Stop ({serviceCounts.stopped})
              </button>
              <button
                type="button"
                className={`filter-chip ${filterMode === 'errors' ? 'active' : ''}`}
                onClick={() => setFilterMode('errors')}
              >
                Err ({serviceCounts.errors})
              </button>
            </>
          )}
          <button
            type="button"
            className="icon-btn-xs"
            disabled={grouped.length === 0}
            title="Expand All Groups"
            onClick={() => setCollapsedGroups(new Set())}
          >
            <SquarePlus size={13} />
          </button>
          <button
            type="button"
            className="icon-btn-xs"
            disabled={grouped.length === 0}
            title="Collapse All Groups"
            onClick={() =>
              setCollapsedGroups(new Set(grouped.map(([groupName]) => groupName)))
            }
          >
            <SquareMinus size={13} />
          </button>
        </div>
      </div>

      <div className="sidebar-list">
        {grouped.length === 0 ? (
          <div className="sidebar-empty">
            {tabItems.length === 0 ? (
              <>
                <FolderOpen size={26} className="muted-icon" />
                {isCommandsTab ? (
                  <>
                    <p>No commands saved yet.</p>
                    <p className="muted-hint">
                      Click <strong>+ Add Command</strong> to save a one-off
                      command or shell script, or use{' '}
                      <strong>Scan Folder</strong> to discover scripts.
                    </p>
                  </>
                ) : (
                  <>
                    <p>No processes configured yet.</p>
                    <p className="muted-hint">
                      Click <strong>+ Add Process</strong> or{' '}
                      <strong>Scan Folder</strong> in the top bar to get
                      started.
                    </p>
                  </>
                )}
              </>
            ) : (
              <p className="muted-hint">
                No {isCommandsTab ? 'commands' : 'processes'} match the current
                filter.
              </p>
            )}
          </div>
        ) : (
          grouped.map(([groupName, items]) => {
            const isCollapsed = collapsedGroups.has(groupName);
            const runningInGroup = items.filter(
              (s) =>
                s.runtime.status === 'running' ||
                s.runtime.status === 'starting'
            ).length;

            return (
              <div key={groupName} className="service-group">
                <div className="group-header">
                  <button
                    type="button"
                    className="group-toggle"
                    onClick={() => toggleGroup(groupName)}
                  >
                    {isCollapsed ? (
                      <ChevronRight size={14} />
                    ) : (
                      <ChevronDown size={14} />
                    )}
                    <span className="group-title">{groupName}</span>
                    <span className="group-count">
                      {isCommandsTab
                        ? items.length
                        : `${runningInGroup}/${items.length}`}
                    </span>
                  </button>
                  {!isCommandsTab && (
                    <div className="group-actions">
                      <button
                        type="button"
                        className="icon-btn-xs action-start"
                        title={`Start all in ${groupName}`}
                        onClick={() => onStartGroup(groupName)}
                      >
                        <Play size={12} />
                      </button>
                      <button
                        type="button"
                        className="icon-btn-xs action-stop"
                        title={`Stop all in ${groupName}`}
                        onClick={() => onStopGroup(groupName)}
                      >
                        <Square size={11} />
                      </button>
                    </div>
                  )}
                </div>

                {!isCollapsed &&
                  items.map((snap) => {
                    const { config, runtime } = snap;
                    const task = isTaskConfig(config);
                    const taskState = getTaskState(runtime);
                    const isSelected = config.id === selectedServiceId;
                    const isRunning =
                      runtime.status === 'running' ||
                      runtime.status === 'starting';
                    const isStopping = runtime.status === 'stopping';
                    const cardStatus = task
                      ? taskCardStatus(taskState)
                      : runtime.status;
                    const dotClass = task ? taskState : runtime.status;
                    const displayPorts =
                      runtime.detectedPorts.length > 0
                        ? runtime.detectedPorts
                        : config.ports ?? [];
                    const primaryPid =
                      runtime.childPids.length > 0
                        ? runtime.childPids[runtime.childPids.length - 1]
                        : runtime.pid;

                    const isDragging = draggedId === config.id;
                    const dropClass =
                      dropTarget?.id === config.id
                        ? dropTarget.position === 'before'
                          ? 'drop-before'
                          : 'drop-after'
                        : '';

                    const paramsCount = task
                      ? extractConfigParams(config).length
                      : 0;
                    const storedLastRun = task ? loadLastRun(config.id) : null;
                    let runSummary: {
                      status: 'succeeded' | 'failed';
                      durationMs: number;
                      at: number;
                    } | null = null;
                    if (
                      task &&
                      runtime.startedAt !== null &&
                      runtime.stoppedAt !== null &&
                      runtime.exitCode !== null &&
                      runtime.exitCode !== undefined
                    ) {
                      runSummary = {
                        status: runtime.exitCode === 0 ? 'succeeded' : 'failed',
                        durationMs: runtime.stoppedAt - runtime.startedAt,
                        at: runtime.stoppedAt
                      };
                    } else if (storedLastRun) {
                      runSummary = {
                        status: storedLastRun.status,
                        durationMs: storedLastRun.durationMs,
                        at: storedLastRun.at
                      };
                    }
                    const preview = task
                      ? commandPreview(config)
                      : config.command;
                    const previewTitle = task
                      ? [
                          config.scriptPath
                            ? `Script: ${config.scriptPath}`
                            : '',
                          config.command ? `Command: ${config.command}` : '',
                          `Dir: ${config.cwd}`
                        ]
                          .filter(Boolean)
                          .join('\n')
                      : `${config.command}\nDir: ${config.cwd}`;

                    return (
                      <div
                        key={config.id}
                        draggable
                        onDragStart={(e) => handleDragStart(e, config.id)}
                        onDragOver={(e) => handleDragOver(e, config.id)}
                        onDrop={(e) => handleDrop(e, config.id)}
                        onDragEnd={handleDragEnd}
                        onContextMenu={(e) => openContextMenu(e, snap)}
                        className={`service-card ${task ? 'task-card' : ''} ${isSelected ? 'selected' : ''} status-${cardStatus} ${isDragging ? 'dragging' : ''} ${dropClass}`}
                        onClick={() => onSelectService(config.id)}
                        title="Drag to reorder · Right-click for actions"
                      >
                        <div className="service-card-top">
                          <div className="service-title-wrap">
                            <span
                              className="drag-handle"
                              title="Drag to reorder"
                            >
                              <GripVertical size={13} />
                            </span>
                            <span
                              className={`status-dot dot-${dotClass}`}
                              title={task ? taskState : runtime.status}
                            />
                            <span className="service-name" title={config.name}>
                              {config.name}
                            </span>
                            {task && config.dangerous && (
                              <AlertTriangle
                                size={12}
                                className="task-danger-icon"
                                aria-label="Destructive command"
                              />
                            )}
                          </div>
                          {task ? (
                            <span className="task-shell-badge">
                              {shellBadgeLabel(config)}
                            </span>
                          ) : (
                            <span className={`type-badge type-${config.type}`}>
                              {config.type}
                            </span>
                          )}
                        </div>

                        {task && config.description && (
                          <div
                            className="task-description"
                            title={config.description}
                          >
                            {config.description}
                          </div>
                        )}

                        <div
                          className="service-cmd-preview mono-text"
                          title={previewTitle}
                        >
                          {preview}
                        </div>

                        <div className="service-card-bottom">
                          <div className="service-meta-pills">
                            {task ? (
                              <>
                                {paramsCount > 0 && (
                                  <span
                                    className="task-pill"
                                    title={`${paramsCount} template parameter(s)`}
                                  >
                                    {`{{${paramsCount}}} params`}
                                  </span>
                                )}
                                {config.stdinTemplate && (
                                  <span
                                    className="task-pill"
                                    title="Has stdin payload"
                                  >
                                    stdin
                                  </span>
                                )}
                                {runSummary && (
                                  <span
                                    className={`task-pill ${runSummary.status === 'succeeded' ? 'task-pill-success' : 'task-pill-fail'}`}
                                    title={`Last run: ${runSummary.status} · ${formatDurationMs(runSummary.durationMs)} · ${formatRelativeTime(runSummary.at)}`}
                                  >
                                    {runSummary.status === 'succeeded' ? (
                                      <Check size={10} />
                                    ) : (
                                      <XCircle size={10} />
                                    )}
                                    {formatDurationMs(runSummary.durationMs)} ·{' '}
                                    {formatRelativeTime(runSummary.at)}
                                  </span>
                                )}
                                {taskState === 'running' &&
                                  primaryPid !== null && (
                                    <span className="pid-pill">
                                      PID {primaryPid}
                                    </span>
                                  )}
                              </>
                            ) : (
                              <>
                                {primaryPid !== null && (
                                  <button
                                    type="button"
                                    className="pid-pill"
                                    title={`Click to copy PID ${primaryPid}${runtime.pid && primaryPid !== runtime.pid ? ` (shell PID ${runtime.pid})` : ''}`}
                                    onClick={(e) => {
                                      e.stopPropagation();
                                      onCopyText(
                                        String(primaryPid),
                                        `PID ${primaryPid}`
                                      );
                                    }}
                                  >
                                    <Copy size={10} />
                                    PID {primaryPid}
                                  </button>
                                )}
                                {displayPorts.slice(0, 2).map((port) => (
                                  <span
                                    key={port}
                                    className={`port-pill ${runtime.detectedPorts.includes(port) ? 'live' : ''}`}
                                    title={
                                      runtime.detectedPorts.includes(port)
                                        ? `Listening on port ${port}`
                                        : `Configured port ${port}`
                                    }
                                  >
                                    :{port}
                                  </span>
                                ))}
                                {runtime.errorCount > 0 && (
                                  <span
                                    className="err-count-pill"
                                    title={`${runtime.errorCount} error block(s)`}
                                  >
                                    <AlertCircle size={10} />
                                    {runtime.errorCount}
                                  </span>
                                )}
                              </>
                            )}
                          </div>

                          <div
                            className="service-row-actions"
                            onClick={(e) => e.stopPropagation()}
                          >
                            {task ? (
                              taskState === 'running' ||
                              taskState === 'stopping' ? (
                                <button
                                  type="button"
                                  className="row-run-btn is-stop"
                                  title={
                                    taskState === 'stopping'
                                      ? 'Force stop command'
                                      : 'Stop command'
                                  }
                                  onClick={() =>
                                    onStopService(
                                      config.id,
                                      taskState === 'stopping'
                                    )
                                  }
                                >
                                  <Square size={13} fill="currentColor" />
                                </button>
                              ) : (
                                <button
                                  type="button"
                                  className="row-run-btn is-start"
                                  title="Run command"
                                  onClick={() => onRunCommand(snap)}
                                >
                                  <Play size={15} fill="currentColor" />
                                </button>
                              )
                            ) : !isRunning && !isStopping ? (
                              <button
                                type="button"
                                className="row-run-btn is-start"
                                title="Start process"
                                onClick={() => onStartService(config.id)}
                              >
                                <Play size={15} fill="currentColor" />
                              </button>
                            ) : (
                              <>
                                <button
                                  type="button"
                                  className="row-restart-btn"
                                  title="Restart process"
                                  onClick={() => onRestartService(config.id)}
                                >
                                  <RotateCw size={14} />
                                </button>
                                <button
                                  type="button"
                                  className="row-run-btn is-stop"
                                  title={
                                    isStopping
                                      ? 'Force stop process tree'
                                      : 'Stop process'
                                  }
                                  onClick={() =>
                                    onStopService(config.id, isStopping)
                                  }
                                >
                                  <Square size={13} fill="currentColor" />
                                </button>
                              </>
                            )}
                          </div>
                        </div>
                      </div>
                    );
                  })}
              </div>
            );
          })
        )}
      </div>

      {contextMenu && (
        <div
          ref={contextMenuRef}
          className="context-menu"
          style={{ left: `${contextMenu.x}px`, top: `${contextMenu.y}px` }}
          onClick={(e) => e.stopPropagation()}
        >
          {isTaskConfig(contextMenu.snapshot.config) ? (
            (() => {
              const snap = contextMenu.snapshot;
              const cfg = snap.config;
              const taskState = getTaskState(snap.runtime);
              const active =
                taskState === 'running' || taskState === 'stopping';
              const copyValue = cfg.scriptPath
                ? `${cfg.scriptPath}${cfg.command ? ` ${cfg.command}` : ''}`
                : cfg.command;
              return (
                <>
                  {!active ? (
                    <button
                      type="button"
                      className="context-menu-item"
                      onClick={() => {
                        setContextMenu(null);
                        onRunCommand(snap);
                      }}
                    >
                      <Play size={14} />
                      <span>Run Command</span>
                    </button>
                  ) : (
                    <button
                      type="button"
                      className="context-menu-item"
                      onClick={() => {
                        setContextMenu(null);
                        onStopService(cfg.id, taskState === 'stopping');
                      }}
                    >
                      <Square size={14} />
                      <span>Stop Command</span>
                    </button>
                  )}
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onRunCommandWithEdits(snap);
                    }}
                  >
                    <Edit3 size={14} />
                    <span>Run with Edits...</span>
                  </button>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onRunInTerminal(snap);
                    }}
                  >
                    <Terminal size={14} />
                    <span>Run in External Terminal</span>
                  </button>
                  <div className="context-menu-divider" />
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onEditCommand(cfg);
                    }}
                  >
                    <Edit3 size={14} />
                    <span>Edit Command...</span>
                  </button>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onDuplicateCommand(cfg);
                    }}
                  >
                    <Copy size={14} />
                    <span>Duplicate Command</span>
                  </button>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onCopyText(copyValue, `"${cfg.name}" command`);
                    }}
                  >
                    <Copy size={14} />
                    <span>Copy Command</span>
                  </button>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onPopoutService(cfg.id, cfg.name);
                    }}
                  >
                    <ExternalLink size={14} />
                    <span>Pop Out Console</span>
                  </button>
                  <div className="context-menu-divider" />
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onShowInExplorer(cfg.cwd);
                    }}
                  >
                    <FolderOpen size={14} />
                    <span>{revealInFileManagerLabel}</span>
                  </button>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      setContextMenu(null);
                      onOpenTerminal(cfg.cwd);
                    }}
                  >
                    <Terminal size={14} />
                    <span>Open Terminal</span>
                  </button>
                </>
              );
            })()
          ) : (
            <>
              <button
                type="button"
                className="context-menu-item"
                onClick={() => {
                  const cfg = contextMenu.snapshot.config;
                  setContextMenu(null);
                  onEditService(cfg);
                }}
              >
                <Edit3 size={14} />
                <span>Edit Process...</span>
              </button>

              <div className="context-menu-divider" />

              {contextMenu.snapshot.runtime.status !== 'running' &&
              contextMenu.snapshot.runtime.status !== 'starting' &&
              contextMenu.snapshot.runtime.status !== 'stopping' ? (
                <button
                  type="button"
                  className="context-menu-item"
                  onClick={() => {
                    const id = contextMenu.snapshot.config.id;
                    setContextMenu(null);
                    onStartService(id);
                  }}
                >
                  <Play size={14} />
                  <span>Start Process</span>
                </button>
              ) : (
                <>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      const id = contextMenu.snapshot.config.id;
                      setContextMenu(null);
                      onStopService(id);
                    }}
                  >
                    <Square size={14} />
                    <span>Stop Process</span>
                  </button>
                  <button
                    type="button"
                    className="context-menu-item"
                    onClick={() => {
                      const id = contextMenu.snapshot.config.id;
                      setContextMenu(null);
                      onRestartService(id);
                    }}
                  >
                    <RotateCw size={14} />
                    <span>Restart Process</span>
                  </button>
                </>
              )}

              <button
                type="button"
                className="context-menu-item"
                onClick={() => {
                  const { id, name } = contextMenu.snapshot.config;
                  setContextMenu(null);
                  onPopoutService(id, name);
                }}
              >
                <ExternalLink size={14} />
                <span>Pop Out Console</span>
              </button>

              <div className="context-menu-divider" />

              <button
                type="button"
                className="context-menu-item"
                onClick={() => {
                  const cwd = contextMenu.snapshot.config.cwd;
                  setContextMenu(null);
                  onShowInExplorer(cwd);
                }}
              >
                <FolderOpen size={14} />
                <span>{revealInFileManagerLabel}</span>
              </button>

              <button
                type="button"
                className="context-menu-item"
                onClick={() => {
                  const cwd = contextMenu.snapshot.config.cwd;
                  setContextMenu(null);
                  onOpenTerminal(cwd);
                }}
              >
                <Terminal size={14} />
                <span>Open Terminal</span>
              </button>
            </>
          )}
        </div>
      )}

      <div className="sidebar-footer">
        <button
          type="button"
          className="btn btn-secondary sidebar-settings-btn"
          onClick={onOpenSettings}
          title="Open Settings"
        >
          <Settings size={14} />
          <span>Settings</span>
        </button>
      </div>
    </aside>
  );
};
