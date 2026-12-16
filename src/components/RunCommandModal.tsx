import React, { useEffect, useMemo, useRef, useState } from 'react';
import { AlertTriangle, ExternalLink, Play, Terminal, X } from 'lucide-react';
import { RunOverrides, ServiceConfig } from '../../shared/types';
import {
  extractConfigParams,
  formatDurationMs,
  interpolateTemplate,
  loadLastRun,
  loadParamHistory
} from '../utils/commandTemplate';

interface RunCommandModalProps {
  config: ServiceConfig;
  onClose: () => void;
  onRun: (
    overrides: RunOverrides,
    values: Record<string, string>
  ) => Promise<void> | void;
  onRunInTerminal: (
    overrides: RunOverrides,
    values: Record<string, string>
  ) => Promise<void> | void;
}

export const RunCommandModal: React.FC<RunCommandModalProps> = ({
  config,
  onClose,
  onRun,
  onRunInTerminal
}) => {
  const params = useMemo(() => extractConfigParams(config), [config]);
  const [values, setValues] = useState<Record<string, string>>(() => {
    const history = loadParamHistory(config.id);
    const init: Record<string, string> = {};
    for (const p of params) {
      init[p.name] = history[p.name] ?? p.defaultValue ?? '';
    }
    return init;
  });

  const resolvedTemplate = (text: string | undefined) =>
    interpolateTemplate(text, values, Object.fromEntries(
      params.map((p) => [p.name, p.defaultValue])
    ));

  const [commandText, setCommandText] = useState(() =>
    interpolateTemplate(
      config.command,
      Object.fromEntries(
        params.map((p) => [
          p.name,
          loadParamHistory(config.id)[p.name] ?? p.defaultValue ?? ''
        ])
      )
    )
  );
  const [commandDirty, setCommandDirty] = useState(false);
  const [stdinText, setStdinText] = useState(() =>
    interpolateTemplate(
      config.stdinTemplate,
      Object.fromEntries(
        params.map((p) => [
          p.name,
          loadParamHistory(config.id)[p.name] ?? p.defaultValue ?? ''
        ])
      )
    )
  );
  const [stdinDirty, setStdinDirty] = useState(false);
  const [running, setRunning] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const valuesRef = useRef(values);
  valuesRef.current = values;

  useEffect(() => {
    if (!commandDirty) {
      setCommandText(resolvedTemplate(config.command));
    }
    if (!stdinDirty) {
      setStdinText(resolvedTemplate(config.stdinTemplate));
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [values, commandDirty, stdinDirty, config.command, config.stdinTemplate]);

  const missingParams = params.filter(
    (p) => !values[p.name]?.trim() && p.defaultValue === undefined
  );

  const buildOverrides = (): RunOverrides => {
    const env = config.env
      ? Object.fromEntries(
          Object.entries(config.env).map(([k, v]) => [
            k,
            interpolateTemplate(v, values)
          ])
        )
      : undefined;
    return {
      command: commandText,
      stdinInput: stdinText,
      env
    };
  };

  const submit = async (inTerminal: boolean) => {
    if (missingParams.length > 0) {
      setError(
        `Fill in required parameter${missingParams.length === 1 ? '' : 's'}: ${missingParams
          .map((p) => p.name)
          .join(', ')}`
      );
      return;
    }
    setRunning(true);
    setError(null);
    try {
      const overrides = buildOverrides();
      if (inTerminal) {
        await Promise.resolve(onRunInTerminal(overrides, values));
      } else {
        await Promise.resolve(onRun(overrides, values));
      }
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setRunning(false);
    }
  };

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        onClose();
      } else if ((e.ctrlKey || e.metaKey) && e.key === 'Enter') {
        e.preventDefault();
        void submit(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  });

  const lastRun = loadLastRun(config.id);
  const isDangerous = Boolean(config.dangerous || config.confirmBeforeRun);

  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div
        className="modal-card modal-card-wide"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
      >
        <div className="modal-header">
          <h3>
            Run Command — {config.name}
          </h3>
          <button
            type="button"
            className="icon-btn"
            onClick={onClose}
            title="Close"
          >
            <X size={16} />
          </button>
        </div>

        <form
          className="modal-body"
          onSubmit={(e) => {
            e.preventDefault();
            void submit(false);
          }}
        >
          {config.description && (
            <p className="modal-hint">{config.description}</p>
          )}

          {isDangerous && (
            <div className="danger-banner">
              <AlertTriangle size={15} />
              <span>
                {config.dangerous
                  ? 'This command is marked as destructive / high-risk. Review the resolved payload before running.'
                  : 'Please confirm the resolved command before running.'}
              </span>
            </div>
          )}

          {config.scriptPath && (
            <div className="run-script-path mono-text" title={config.scriptPath}>
              <span className="run-script-label">Script:</span>
              {config.scriptPath}
            </div>
          )}

          {params.length > 0 && (
            <div className="run-params-grid">
              {params.map((p) => (
                <label key={p.name} className="form-field">
                  <span>
                    {p.name}
                    {p.defaultValue === undefined && (
                      <span className="param-required"> *</span>
                    )}
                  </span>
                  <input
                    type="text"
                    className="mono-input"
                    value={values[p.name] ?? ''}
                    placeholder={
                      p.defaultValue !== undefined
                        ? `default: ${p.defaultValue}`
                        : `value for ${p.name}`
                    }
                    onChange={(e) =>
                      setValues((prev) => ({
                        ...prev,
                        [p.name]: e.target.value
                      }))
                    }
                  />
                </label>
              ))}
            </div>
          )}

          <label className="form-field">
            <span>
              {config.scriptPath
                ? 'Script Arguments (editable)'
                : 'Command to Run (editable)'}
            </span>
            <textarea
              rows={config.scriptPath ? 2 : 5}
              value={commandText}
              onChange={(e) => {
                setCommandDirty(true);
                setCommandText(e.target.value);
              }}
              className="mono-input command-textarea"
            />
          </label>

          <label className="form-field">
            <span>Stdin Payload (optional)</span>
            <textarea
              rows={3}
              value={stdinText}
              onChange={(e) => {
                setStdinDirty(true);
                setStdinText(e.target.value);
              }}
              placeholder="Leave empty to run without stdin (closed immediately)"
              className="mono-input"
            />
          </label>

          {lastRun && (
            <p className="modal-hint">
              Last run: {lastRun.status === 'succeeded' ? 'succeeded' : 'failed'}
              {lastRun.exitCode !== null ? ` (exit ${lastRun.exitCode})` : ''} ·{' '}
              {formatDurationMs(lastRun.durationMs)}
            </p>
          )}

          {error && <div className="form-error">{error}</div>}

          <div className="modal-footer modal-footer-split">
            <span className="modal-hint">
              {missingParams.length > 0
                ? `Missing: ${missingParams.map((p) => p.name).join(', ')}`
                : 'Ctrl/Cmd+Enter to run'}
            </span>
            <div className="modal-footer-right">
              <button
                type="button"
                className="btn btn-secondary"
                disabled={running || missingParams.length > 0}
                onClick={() => void submit(true)}
                title="Open in an external terminal window"
              >
                <ExternalLink size={13} />
                Run in Terminal
              </button>
              <button
                type="button"
                className="btn btn-secondary"
                disabled={running}
                onClick={onClose}
              >
                Cancel
              </button>
              <button
                type="submit"
                className={`btn ${config.dangerous ? 'btn-danger' : 'btn-start'}`}
                disabled={running || missingParams.length > 0}
              >
                {config.dangerous ? (
                  <Terminal size={13} />
                ) : (
                  <Play size={13} />
                )}
                {running ? 'Starting...' : 'Run Now'}
              </button>
            </div>
          </div>
        </form>
      </div>
    </div>
  );
};
