import React, { useEffect, useMemo, useRef, useState } from 'react';
import { CornerDownLeft, Search, Terminal, X } from 'lucide-react';
import { ServiceSnapshot } from '../../shared/types';
import {
  commandPreview,
  extractConfigParams,
  getTaskState,
  shellBadgeLabel
} from '../utils/commandTemplate';

interface CommandPaletteModalProps {
  commands: ServiceSnapshot[];
  onClose: () => void;
  onPick: (snapshot: ServiceSnapshot, opts: { edits: boolean }) => void;
}

export const CommandPaletteModal: React.FC<CommandPaletteModalProps> = ({
  commands,
  onClose,
  onPick
}) => {
  const [query, setQuery] = useState('');
  const [activeIdx, setActiveIdx] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    requestAnimationFrame(() => inputRef.current?.focus());
  }, []);

  const filtered = useMemo(() => {
    const tokens = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
    if (tokens.length === 0) return commands;
    return commands.filter((snap) => {
      const c = snap.config;
      const haystack = [
        c.name,
        c.group,
        c.description ?? '',
        c.command,
        c.scriptPath ?? '',
        c.shell ?? '',
        shellBadgeLabel(c)
      ]
        .join(' ')
        .toLowerCase();
      return tokens.every((t) => haystack.includes(t));
    });
  }, [commands, query]);

  useEffect(() => {
    setActiveIdx((idx) => {
      if (filtered.length === 0) return 0;
      return Math.min(idx, filtered.length - 1);
    });
  }, [filtered.length]);

  useEffect(() => {
    const el = listRef.current?.querySelector<HTMLElement>(
      `[data-palette-idx="${activeIdx}"]`
    );
    el?.scrollIntoView({ block: 'nearest' });
  }, [activeIdx]);

  const pick = (snap: ServiceSnapshot, edits: boolean) => {
    onPick(snap, { edits });
    onClose();
  };

  const onKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'ArrowDown') {
      e.preventDefault();
      setActiveIdx((idx) =>
        filtered.length === 0 ? 0 : (idx + 1) % filtered.length
      );
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      setActiveIdx((idx) =>
        filtered.length === 0
          ? 0
          : (idx - 1 + filtered.length) % filtered.length
      );
    } else if (e.key === 'Enter') {
      e.preventDefault();
      if (e.shiftKey) {
        const active = filtered[activeIdx];
        if (active) pick(active, true);
      } else if ((e.ctrlKey || e.metaKey) && filtered[activeIdx]) {
        pick(filtered[activeIdx], true);
      } else {
        const active = filtered[activeIdx];
        // Shift+Enter is the edits shortcut; plain Enter runs.
        if (active) pick(active, false);
      }
    } else if (e.key === 'Escape') {
      e.preventDefault();
      onClose();
    }
  };

  return (
    <div className="modal-backdrop palette-backdrop" onClick={onClose}>
      <div
        className="palette-card"
        role="dialog"
        aria-modal="true"
        onClick={(e) => e.stopPropagation()}
        onKeyDown={onKeyDown}
      >
        <div className="palette-search-row">
          <Search size={15} className="search-icon" />
          <input
            ref={inputRef}
            type="text"
            value={query}
            onChange={(e) => {
              setQuery(e.target.value);
              setActiveIdx(0);
            }}
            placeholder="Search commands by name, group, description, shell..."
            className="palette-input"
          />
          <button
            type="button"
            className="icon-btn-xs"
            onClick={onClose}
            title="Close (Esc)"
          >
            <X size={14} />
          </button>
        </div>

        <div className="palette-list" ref={listRef}>
          {filtered.length === 0 ? (
            <div className="palette-empty">
              {commands.length === 0
                ? 'No commands saved in this workspace yet. Add one from the Commands tab.'
                : 'No commands match your search.'}
            </div>
          ) : (
            filtered.map((snap, idx) => {
              const c = snap.config;
              const paramsCount = extractConfigParams(c).length;
              const taskState = getTaskState(snap.runtime);
              const active = idx === activeIdx;
              return (
                <button
                  key={c.id}
                  type="button"
                  data-palette-idx={idx}
                  className={`palette-item ${active ? 'active' : ''}`}
                  onMouseEnter={() => setActiveIdx(idx)}
                  onClick={() => pick(snap, false)}
                  onDoubleClick={() => pick(snap, true)}
                >
                  <span className="palette-item-main">
                    <span className="palette-item-top">
                      <strong>{c.name}</strong>
                      <span className="task-shell-badge">
                        {shellBadgeLabel(c)}
                      </span>
                      <span className="palette-item-group">{c.group}</span>
                      {paramsCount > 0 && (
                        <span className="task-pill">
                          {`{{${paramsCount}}} params`}
                        </span>
                      )}
                      {taskState === 'running' && (
                        <span className="task-pill task-pill-running">
                          running
                        </span>
                      )}
                    </span>
                    {c.description && (
                      <span className="palette-item-desc">{c.description}</span>
                    )}
                    <span className="palette-item-cmd mono-text">
                      {commandPreview(c)}
                    </span>
                  </span>
                  {active && (
                    <span className="palette-enter-hint">
                      <CornerDownLeft size={12} />
                      Run
                    </span>
                  )}
                </button>
              );
            })
          )}
        </div>

        <div className="palette-footer">
          <span>
            <kbd>↑</kbd>
            <kbd>↓</kbd> navigate
          </span>
          <span>
            <kbd>Enter</kbd> run
          </span>
          <span>
            <kbd>Shift</kbd>+<kbd>Enter</kbd> run with edits
          </span>
          <span className="palette-footer-right">
            <Terminal size={12} /> Workspace Commands
          </span>
        </div>
      </div>
    </div>
  );
};
