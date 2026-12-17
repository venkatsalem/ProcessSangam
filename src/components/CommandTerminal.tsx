import React, {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef
} from 'react';
import { FitAddon } from '@xterm/addon-fit';
import { ISearchOptions, SearchAddon } from '@xterm/addon-search';
import { WebLinksAddon } from '@xterm/addon-web-links';
import { ITheme, Terminal as XTerm } from '@xterm/xterm';
import '@xterm/xterm/css/xterm.css';
import { PtyChunk } from '../../shared/types';

export interface CommandTerminalHandle {
  getPlainText: () => string;
  focus: () => void;
  findNext: (
    query: string,
    opts: { caseSensitive: boolean; regex: boolean; incremental?: boolean }
  ) => boolean;
  findPrevious: (
    query: string,
    opts: { caseSensitive: boolean; regex: boolean }
  ) => boolean;
  clearSearch: () => void;
  selectAll: () => void;
  getSelection: () => string;
  pasteText: (text: string) => void;
  scrollToBottom: () => void;
  getDimensions: () => { cols: number; rows: number };
}

interface CommandTerminalProps {
  serviceId: string;
  chunks: PtyChunk[];
  clearCounter: number;
  isActive: boolean;
  isDark: boolean;
  consoleFont?: string;
  consoleFontSize?: number;
  onData: (data: string) => void;
  onResize: (cols: number, rows: number) => void;
  onCopyText: (text: string, label: string) => void;
  onContextMenu?: (e: React.MouseEvent) => void;
  onScrollStateChange?: (isAtBottom: boolean) => void;
  onSearchResultsChange?: (info: {
    resultIndex: number;
    resultCount: number;
  }) => void;
}

const DARK_THEME: ITheme = {
  background: '#141518',
  foreground: '#e4e6eb',
  cursor: '#4c8dff',
  cursorAccent: '#141518',
  selectionBackground: 'rgba(76, 141, 255, 0.28)',
  black: '#4b5563',
  red: '#f87171',
  green: '#4ade80',
  yellow: '#facc15',
  blue: '#60a5fa',
  magenta: '#c084fc',
  cyan: '#22d3ee',
  white: '#e5e7eb',
  brightBlack: '#6b7280',
  brightRed: '#fca5a5',
  brightGreen: '#86efac',
  brightYellow: '#fde047',
  brightBlue: '#93c5fd',
  brightMagenta: '#d8b4fe',
  brightCyan: '#67e8f9',
  brightWhite: '#ffffff'
};

const LIGHT_THEME: ITheme = {
  background: '#fafbfc',
  foreground: '#1c1e24',
  cursor: '#2f6fed',
  cursorAccent: '#fafbfc',
  selectionBackground: 'rgba(47, 111, 237, 0.22)',
  black: '#374151',
  red: '#dc2626',
  green: '#16a34a',
  yellow: '#b45309',
  blue: '#2563eb',
  magenta: '#7c3aed',
  cyan: '#0891b2',
  white: '#4b5563',
  brightBlack: '#6b7280',
  brightRed: '#ef4444',
  brightGreen: '#22c55e',
  brightYellow: '#d97706',
  brightBlue: '#3b82f6',
  brightMagenta: '#9333ea',
  brightCyan: '#06b6d4',
  brightWhite: '#111827'
};

function buildTerminalTheme(isDark: boolean, isActive: boolean): ITheme {
  const base = isDark ? DARK_THEME : LIGHT_THEME;
  if (isActive) return base;
  return {
    ...base,
    cursor: 'transparent',
    cursorAccent: 'transparent'
  };
}

const SEARCH_DECORATIONS = {
  matchBackground: '#eab308',
  matchOverviewRuler: '#eab308',
  activeMatchBackground: '#f97316',
  activeMatchColorOverviewRuler: '#f97316'
};

function extractPlainText(term: XTerm): string {
  const buf = term.buffer.active;
  const lines: string[] = [];
  for (let i = 0; i < buf.length; i += 1) {
    const line = buf.getLine(i);
    if (!line) continue;
    lines.push(line.translateToString(true));
  }
  while (lines.length > 0 && lines[lines.length - 1] === '') {
    lines.pop();
  }
  return lines.join('\n');
}

export const CommandTerminal = forwardRef<
  CommandTerminalHandle,
  CommandTerminalProps
>(
  (
    {
      serviceId,
      chunks,
      clearCounter,
      isActive,
      isDark,
      consoleFont,
      consoleFontSize = 12.5,
      onData,
      onResize,
      onCopyText,
      onContextMenu,
      onScrollStateChange,
      onSearchResultsChange
    },
    ref
  ) => {
    const hostRef = useRef<HTMLDivElement | null>(null);
    const termRef = useRef<XTerm | null>(null);
    const fitAddonRef = useRef<FitAddon | null>(null);
    const searchAddonRef = useRef<SearchAddon | null>(null);

    const writtenSeqRef = useRef<number>(0);
    const lastServiceIdRef = useRef<string | null>(null);
    const lastClearCounterRef = useRef<number>(clearCounter);

    const isActiveRef = useRef(isActive);
    const onDataRef = useRef(onData);
    const onResizeRef = useRef(onResize);
    const onCopyTextRef = useRef(onCopyText);
    const onScrollStateChangeRef = useRef(onScrollStateChange);
    const onSearchResultsChangeRef = useRef(onSearchResultsChange);

    isActiveRef.current = isActive;
    onDataRef.current = onData;
    onResizeRef.current = onResize;
    onCopyTextRef.current = onCopyText;
    onScrollStateChangeRef.current = onScrollStateChange;
    onSearchResultsChangeRef.current = onSearchResultsChange;

    const notifyScrollState = useCallback(() => {
      const term = termRef.current;
      if (!term || !onScrollStateChangeRef.current) return;
      const buf = term.buffer.active;
      onScrollStateChangeRef.current(buf.viewportY >= buf.baseY);
    }, []);

    const fitTerminal = useCallback(() => {
      const fitAddon = fitAddonRef.current;
      const term = termRef.current;
      if (!fitAddon || !term) return;
      try {
        fitAddon.fit();
        if (term.cols > 0 && term.rows > 0) {
          onResizeRef.current(term.cols, term.rows);
        }
      } catch {
        // Ignore transient resize timing while hidden
      }
    }, []);

    useEffect(() => {
      const el = hostRef.current;
      if (!el) return;

      const term = new XTerm({
        cursorBlink: isActiveRef.current,
        cursorStyle: 'block',
        cursorInactiveStyle: 'none',
        fontSize: consoleFontSize,
        fontFamily:
          consoleFont ||
          "'JetBrains Mono', 'Cascadia Code', Consolas, 'Courier New', monospace",
        scrollback: 10000,
        convertEol: false,
        allowProposedApi: true,
        theme: buildTerminalTheme(isDark, isActiveRef.current)
      });

      const fitAddon = new FitAddon();
      const searchAddon = new SearchAddon();
      term.loadAddon(fitAddon);
      term.loadAddon(searchAddon);
      term.loadAddon(new WebLinksAddon());
      term.open(el);

      termRef.current = term;
      fitAddonRef.current = fitAddon;
      searchAddonRef.current = searchAddon;

      const isMac = window.serviceConsole.platform === 'darwin';
      term.attachCustomKeyEventHandler((e: KeyboardEvent) => {
        if (e.type !== 'keydown') return true;
        const mod = isMac ? e.metaKey : e.ctrlKey;

        // Let global shortcuts (Quick Run, Find, WebView zoom) bubble to window
        if (mod && !e.altKey) {
          const lower = e.key.toLowerCase();
          if (lower === 'k' || lower === 'f') {
            return false;
          }
          if (
            e.key === '=' ||
            e.key === '+' ||
            e.key === '-' ||
            e.key === '_' ||
            e.key === '0' ||
            e.code === 'NumpadAdd' ||
            e.code === 'NumpadSubtract' ||
            e.code === 'Numpad0'
          ) {
            return false;
          }
        }

        // Copy when selection exists (Ctrl+C on Win/Linux, Cmd+C on macOS)
        if (
          (isMac
            ? e.metaKey && !e.ctrlKey && e.key.toLowerCase() === 'c'
            : e.ctrlKey && !e.metaKey && e.key.toLowerCase() === 'c') &&
          term.hasSelection()
        ) {
          const sel = term.getSelection();
          if (sel) {
            onCopyTextRef.current(sel, 'selected text');
          }
          return false;
        }

        // Paste (Ctrl+V / Ctrl+Shift+V on Win/Linux, Cmd+V on macOS)
        if (
          (isMac ? e.metaKey : e.ctrlKey) &&
          !e.altKey &&
          e.key.toLowerCase() === 'v'
        ) {
          if (isActiveRef.current) {
            void navigator.clipboard
              .readText()
              .then((text) => {
                if (text) term.paste(text);
              })
              .catch(() => {});
          }
          return false;
        }

        return true;
      });

      const dataDisp = term.onData((data) => {
        if (isActiveRef.current) {
          onDataRef.current(data);
        }
      });
      const scrollDisp = term.onScroll(() => notifyScrollState());
      const writeDisp = term.onWriteParsed(() => notifyScrollState());
      const searchDisp = searchAddon.onDidChangeResults((info) => {
        onSearchResultsChangeRef.current?.(info);
      });

      const observer = new ResizeObserver(() => {
        fitTerminal();
      });
      observer.observe(el);
      requestAnimationFrame(() => fitTerminal());

      return () => {
        observer.disconnect();
        dataDisp.dispose();
        scrollDisp.dispose();
        writeDisp.dispose();
        searchDisp.dispose();
        term.dispose();
        termRef.current = null;
        fitAddonRef.current = null;
        searchAddonRef.current = null;
      };
    }, [fitTerminal, notifyScrollState]);

    useEffect(() => {
      const term = termRef.current;
      if (!term) return;
      term.options.theme = buildTerminalTheme(isDark, isActive);
    }, [isDark, isActive]);

    useEffect(() => {
      const term = termRef.current;
      if (!term) return;
      term.options.fontFamily =
        consoleFont ||
        "'JetBrains Mono', 'Cascadia Code', Consolas, 'Courier New', monospace";
      term.options.fontSize = consoleFontSize;
      requestAnimationFrame(() => fitTerminal());
    }, [consoleFont, consoleFontSize, fitTerminal]);

    useEffect(() => {
      const term = termRef.current;
      if (!term) return;
      term.options.cursorBlink = isActive;
      term.write(isActive ? '\x1b[?25h' : '\x1b[?25l');
      if (isActive) {
        requestAnimationFrame(() => {
          fitTerminal();
          term.focus();
        });
      }
    }, [isActive, fitTerminal]);

    useEffect(() => {
      const term = termRef.current;
      if (!term) return;

      const switched = lastServiceIdRef.current !== serviceId;
      const cleared = lastClearCounterRef.current !== clearCounter;

      if (switched || cleared) {
        term.reset();
        writtenSeqRef.current = 0;
        lastServiceIdRef.current = serviceId;
        lastClearCounterRef.current = clearCounter;
      } else if (chunks.length === 0 && writtenSeqRef.current > 0) {
        term.reset();
        writtenSeqRef.current = 0;
      }

      for (const chunk of chunks) {
        if (chunk.seq > writtenSeqRef.current) {
          term.write(chunk.data);
          writtenSeqRef.current = chunk.seq;
        }
      }
      if (!isActive) {
        term.write('\x1b[?25l');
      }
      notifyScrollState();
    }, [serviceId, chunks, clearCounter, isActive, notifyScrollState]);

    useImperativeHandle(
      ref,
      () => ({
        getPlainText: () => {
          const term = termRef.current;
          return term ? extractPlainText(term) : '';
        },
        focus: () => {
          termRef.current?.focus();
        },
        findNext: (query, opts) => {
          const addon = searchAddonRef.current;
          if (!addon || !query) return false;
          const searchOpts: ISearchOptions = {
            caseSensitive: opts.caseSensitive,
            regex: opts.regex,
            incremental: opts.incremental,
            decorations: SEARCH_DECORATIONS
          };
          return addon.findNext(query, searchOpts);
        },
        findPrevious: (query, opts) => {
          const addon = searchAddonRef.current;
          if (!addon || !query) return false;
          const searchOpts: ISearchOptions = {
            caseSensitive: opts.caseSensitive,
            regex: opts.regex,
            decorations: SEARCH_DECORATIONS
          };
          return addon.findPrevious(query, searchOpts);
        },
        clearSearch: () => {
          searchAddonRef.current?.clearDecorations();
        },
        selectAll: () => {
          termRef.current?.selectAll();
        },
        getSelection: () => termRef.current?.getSelection() ?? '',
        pasteText: (text: string) => {
          if (text && isActiveRef.current) {
            termRef.current?.paste(text);
          }
        },
        scrollToBottom: () => {
          termRef.current?.scrollToBottom();
        },
        getDimensions: () => ({
          cols: termRef.current?.cols || 120,
          rows: termRef.current?.rows || 32
        })
      }),
      []
    );

    return (
      <div
        className="command-xterm-shell"
        onClick={() => termRef.current?.focus()}
        onContextMenu={onContextMenu}
      >
        <div ref={hostRef} className="command-xterm-host" />
      </div>
    );
  }
);

CommandTerminal.displayName = 'CommandTerminal';
