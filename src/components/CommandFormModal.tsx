import React, { useEffect, useMemo, useState } from 'react';
import { FileCode2, FolderOpen, Trash2, X } from 'lucide-react';
import { ServiceConfig, ShellKind } from '../../shared/types';
import { extractParams } from '../utils/commandTemplate';
import { workingDirPlaceholder } from '../utils/platform';

interface CommandFormModalProps {
  initial?: ServiceConfig | null;
  defaultCwd?: string;
  existingGroups: string[];
  platform: string;
  onClose: () => void;
  onDelete?: (id: string) => Promise<void> | void;
  onSave: (
    data: Partial<ServiceConfig> & {
      name: string;
      command: string;
      cwd: string;
    }
  ) => Promise<void>;
}

const SHELL_OPTIONS: Array<{ value: ShellKind; label: string }> = [
  { value: 'auto', label: 'Auto (detect / platform default)' },
  { value: 'powershell', label: 'PowerShell (pwsh / Windows PowerShell)' },
  { value: 'cmd', label: 'CMD (Windows only)' },
  { value: 'bash', label: 'Bash (Git Bash on Windows)' },
  { value: 'zsh', label: 'Zsh' },
  { value: 'sh', label: 'sh' }
];

function parseEnvText(text: string): Record<string, string> | undefined {
  const result: Record<string, string> = {};
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (!line || line.startsWith('#')) continue;
    const eqIdx = line.indexOf('=');
    if (eqIdx <= 0) continue;
    const key = line.slice(0, eqIdx).trim();
    const val = line.slice(eqIdx + 1).trim();
    if (key) result[key] = val;
  }
  return Object.keys(result).length > 0 ? result : undefined;
}

function formatEnvText(env?: Record<string, string>): string {
  if (!env) return '';
  return Object.entries(env)
    .map(([k, v]) => `${k}=${v}`)
    .join('\n');
}

export const CommandFormModal: React.FC<CommandFormModalProps> = ({
  initial,
  defaultCwd = '',
  existingGroups,
  platform,
  onClose,
  onDelete,
  onSave
}) => {
  const initiallyScript = Boolean(initial?.scriptPath);
  const [name, setName] = useState(initial?.name ?? '');
  const [group, setGroup] = useState(initial?.group ?? 'Default');
  const [description, setDescription] = useState(initial?.description ?? '');
  const [mode, setMode] = useState<'inline' | 'script'>(
    initiallyScript ? 'script' : 'inline'
  );
  const [shell, setShell] = useState<ShellKind>(() => {
    if (initial?.shell) return initial.shell;
    if (initiallyScript) return 'auto';
    if (platform === 'win32') return 'powershell';
    if (platform === 'darwin') return 'zsh';
    return 'bash';
  });
  const [scriptPath, setScriptPath] = useState(initial?.scriptPath ?? '');
  const [cwd, setCwd] = useState(initial?.cwd ?? defaultCwd);
  const [command, setCommand] = useState(initial?.command ?? '');
  const [stdinTemplate, setStdinTemplate] = useState(
    initial?.stdinTemplate ?? ''
  );
  const [envText, setEnvText] = useState(formatEnvText(initial?.env));
  const [confirmBeforeRun, setConfirmBeforeRun] = useState(
    Boolean(initial?.confirmBeforeRun)
  );
  const [dangerous, setDangerous] = useState(Boolean(initial?.dangerous));
  const [clearLogsOnRun, setClearLogsOnRun] = useState(
    initial?.clearLogsOnRun ?? true
  );
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose]);

  const detectedParams = useMemo(
    () => extractParams([command, stdinTemplate, envText]),
    [command, stdinTemplate, envText]
  );

  const handleBrowseScript = async () => {
    const picked = await window.serviceConsole.pickScriptFile();
    if (picked) {
      setScriptPath(picked);
      if (!cwd.trim()) {
        const idx = Math.max(picked.lastIndexOf('/'), picked.lastIndexOf('\\'));
        if (idx > 0) setCwd(picked.slice(0, idx));
      }
    }
  };

  const handleBrowseFolder = async () => {
    const picked = await window.serviceConsole.pickFolder();
    if (picked) setCwd(picked);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    if (!name.trim()) {
      setError('Name is required.');
      return;
    }
    if (mode === 'script' && !scriptPath.trim()) {
      setError('Select a script file or switch to Inline Command mode.');
      return;
    }
    if (mode === 'inline' && !command.trim()) {
      setError('Command is required in Inline Command mode.');
      return;
    }

    setSaving(true);
    setError(null);
    try {
      await onSave({
        ...(initial?.id ? { id: initial.id } : {}),
        kind: 'task',
        name: name.trim(),
        group: group.trim() || 'Default',
        type: 'shell',
        description: description.trim() || undefined,
        shell,
        scriptPath: mode === 'script' ? scriptPath.trim() : undefined,
        stdinTemplate: stdinTemplate.trim() ? stdinTemplate : undefined,
        cwd: cwd.trim(),
        command: command.trim(),
        env: parseEnvText(envText),
        confirmBeforeRun,
        dangerous,
        clearLogsOnRun,
        ports: undefined,
        readyPattern: undefined,
        startupDelayMs: undefined
      });
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card modal-card-wide"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h3>{initial ? 'Edit Command' : 'Add Command'}</h3>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            title="Close"
          >
            <X size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit} className="modal-body">
          {error && <div className="form-error">{error}</div>}

          <div className="form-grid-2">
            <label className="form-field">
              <span>Command Name *</span>
              <input
                type="text"
                value={name}
                onChange={(e) => setName(e.target.value)}
                placeholder="e.g. Delete Dev Database"
                autoFocus
              />
            </label>

            <label className="form-field">
              <span>Category / Group</span>
              <input
                type="text"
                list="existing-command-groups-datalist"
                value={group}
                onChange={(e) => setGroup(e.target.value)}
                placeholder="e.g. Database"
              />
              <datalist id="existing-command-groups-datalist">
                {existingGroups.map((g) => (
                  <option key={g} value={g} />
                ))}
              </datalist>
            </label>
          </div>

          <label className="form-field">
            <span>Description / Notes (optional)</span>
            <textarea
              rows={2}
              value={description}
              onChange={(e) => setDescription(e.target.value)}
              placeholder="What does this command do, and when should it be used?"
            />
          </label>

          <div className="form-field">
            <span>Execution Mode</span>
            <div className="mode-toggle">
              <button
                type="button"
                className={`mode-toggle-btn ${mode === 'inline' ? 'active' : ''}`}
                onClick={() => setMode('inline')}
              >
                Inline Command / Script
              </button>
              <button
                type="button"
                className={`mode-toggle-btn ${mode === 'script' ? 'active' : ''}`}
                onClick={() => {
                  setMode('script');
                  if (!initiallyScript) setShell('auto');
                }}
              >
                <FileCode2 size={13} />
                Script File
              </button>
            </div>
          </div>

          {mode === 'script' && (
            <label className="form-field">
              <span>Script File *</span>
              <div className="input-with-btn">
                <input
                  type="text"
                  value={scriptPath}
                  onChange={(e) => setScriptPath(e.target.value)}
                  placeholder="e.g. scripts/reset-db.ps1"
                  className="mono-input"
                />
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => void handleBrowseScript()}
                >
                  <FolderOpen size={14} />
                  Browse
                </button>
              </div>
            </label>
          )}

          <div className="form-grid-2">
            <label className="form-field">
              <span>Shell</span>
              <select
                value={shell}
                onChange={(e) => setShell(e.target.value as ShellKind)}
              >
                {SHELL_OPTIONS.map((opt) => (
                  <option key={opt.value} value={opt.value}>
                    {opt.label}
                  </option>
                ))}
              </select>
            </label>

            <label className="form-field">
              <span>Working Directory (optional)</span>
              <div className="input-with-btn">
                <input
                  type="text"
                  value={cwd}
                  onChange={(e) => setCwd(e.target.value)}
                  placeholder={workingDirPlaceholder}
                />
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => void handleBrowseFolder()}
                >
                  <FolderOpen size={14} />
                </button>
              </div>
            </label>
          </div>

          <label className="form-field">
            <span>
              {mode === 'script'
                ? 'Script Arguments (optional, supports {{params}})'
                : 'Command * (supports {{params}}, multi-line scripts preserved for PowerShell/Bash)'}
            </span>
            <textarea
              rows={mode === 'script' ? 2 : 5}
              value={command}
              onChange={(e) => setCommand(e.target.value)}
              placeholder={
                mode === 'script'
                  ? '--env dev {{db_name:orders}}'
                  : platform === 'win32'
                    ? "Get-ChildItem {{folder:logs}}\n# or: psql -d {{db_name}} -c 'select 1'"
                    : "ls -la {{folder:logs}}\n# or: psql -d {{db_name}} -c 'select 1'"
              }
              className="mono-input command-textarea"
            />
          </label>

          {detectedParams.length > 0 && (
            <div className="param-chip-row">
              <span className="param-chip-label">Detected parameters:</span>
              {detectedParams.map((p) => (
                <span key={p.name} className="param-chip">
                  {`{{${p.name}}}`}
                  {p.defaultValue !== undefined ? ` = ${p.defaultValue}` : ''}
                </span>
              ))}
            </div>
          )}

          <label className="form-field">
            <span>Stdin Payload (optional, supports {'{{params}}'})</span>
            <textarea
              rows={3}
              value={stdinTemplate}
              onChange={(e) => setStdinTemplate(e.target.value)}
              placeholder={'{"event":"test","value":{{value:1}}}'}
              className="mono-input"
            />
          </label>

          <label className="form-field">
            <span>Environment Variables (KEY=VALUE per line, optional)</span>
            <textarea
              rows={2}
              value={envText}
              onChange={(e) => setEnvText(e.target.value)}
              placeholder={'KAFKA_BOOTSTRAP=localhost:9092\nDB_NAME={{db_name:orders}}'}
              className="mono-input"
            />
          </label>

          <div className="toggle-list">
            <label className="toggle-row">
              <input
                type="checkbox"
                checked={confirmBeforeRun}
                onChange={(e) => setConfirmBeforeRun(e.target.checked)}
              />
              <span>Confirm before running</span>
            </label>
            <label className="toggle-row toggle-row-danger">
              <input
                type="checkbox"
                checked={dangerous}
                onChange={(e) => setDangerous(e.target.checked)}
              />
              <span>Mark as destructive / high-risk</span>
            </label>
            <label className="toggle-row">
              <input
                type="checkbox"
                checked={clearLogsOnRun}
                onChange={(e) => setClearLogsOnRun(e.target.checked)}
              />
              <span>Clear previous output on each run</span>
            </label>
          </div>

          <div className="modal-footer modal-footer-split">
            <div>
              {initial && onDelete && (
                <button
                  type="button"
                  className="btn btn-danger-outline"
                  disabled={saving}
                  onClick={async () => {
                    setSaving(true);
                    try {
                      const deleted = await Promise.resolve(
                        onDelete(initial.id)
                      );
                      void deleted;
                    } finally {
                      setSaving(false);
                    }
                  }}
                >
                  <Trash2 size={14} />
                  Delete Command
                </button>
              )}
            </div>
            <div className="modal-footer-right">
              <button
                type="button"
                className="btn btn-secondary"
                onClick={onClose}
              >
                Cancel
              </button>
              <button
                type="submit"
                className="btn btn-primary"
                disabled={saving}
              >
                {saving
                  ? 'Saving...'
                  : initial
                    ? 'Save Changes'
                    : 'Add Command'}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
};
