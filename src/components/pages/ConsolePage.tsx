import React, { useEffect, useRef, useState } from 'react';
import { Check, Copy, Trash2 } from 'lucide-react';
import { dispatchServerCommand } from '../../api/client';
import { copyText } from '../../lib/adminUtils';

interface ConsoleEntry {
  id: number;
  time: string;
  command: string;
  ok: boolean;
  denied: boolean;
  dryRun: boolean;
  lines: string[];
}

interface ConsolePageProps {
  token: string;
  onAfterCommand: () => Promise<void>;
}

const QUICK_COMMANDS = [
  '/who',
  '/wave status',
  '/server info',
  '/server list',
  '/rank diagnose',
  '/rank sweep',
];

export function ConsolePage({ token, onAfterCommand }: ConsolePageProps) {
  const [command, setCommand] = useState('');
  const [announce, setAnnounce] = useState('');
  const [running, setRunning] = useState(false);
  const [history, setHistory] = useState<string[]>([]);
  const [historyIdx, setHistoryIdx] = useState<number>(-1);
  const [copiedId, setCopiedId] = useState<number | 'all' | null>(null);
  const [entries, setEntries] = useState<ConsoleEntry[]>([
    {
      id: 0,
      time: new Date().toISOString().slice(11, 19),
      command: '(session)',
      ok: true,
      denied: false,
      dryRun: false,
      lines: ['Connected to Rust AdminApi (/api/v1/admin/command). Use ArrowUp/ArrowDown for command history.'],
    },
  ]);

  const scrollRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    const el = scrollRef.current;
    if (el) {
      el.scrollTop = el.scrollHeight;
    }
  }, [entries]);

  async function execute(raw: string) {
    const trimmed = raw.trim();
    if (!trimmed) return;
    setRunning(true);
    const time = new Date().toISOString().slice(11, 19);
    try {
      const res = await dispatchServerCommand(token, trimmed);
      const joined = res.lines.join(' ').toLowerCase();
      const denied = !res.ok && (joined.includes('permission') || joined.includes('denied') || joined.includes('unauthorized') || joined.includes('forbidden'));
      setEntries((prev) => [
        ...prev,
        {
          id: Date.now() + prev.length,
          time,
          command: trimmed,
          ok: res.ok,
          denied,
          dryRun: res.dry_run,
          lines: res.lines.length ? res.lines : ['(no output)'],
        },
      ]);
      setHistory((prev) => [trimmed, ...prev.filter((c) => c !== trimmed)].slice(0, 50));
      setHistoryIdx(-1);
      await onAfterCommand();
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Command execution failed';
      const status = (err as Error & { status?: number })?.status;
      const denied =
        status === 401 ||
        status === 403 ||
        /permission|denied|unauthorized|forbidden/i.test(msg);
      setEntries((prev) => [
        ...prev,
        {
          id: Date.now() + prev.length,
          time,
          command: trimmed,
          ok: false,
          denied,
          dryRun: false,
          lines: [msg],
        },
      ]);
    } finally {
      setRunning(false);
    }
  }

  function handleKeyDown(e: React.KeyboardEvent<HTMLInputElement>) {
    if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (!history.length) return;
      const next = Math.min(historyIdx + 1, history.length - 1);
      setHistoryIdx(next);
      setCommand(history[next]);
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (historyIdx <= 0) {
        setHistoryIdx(-1);
        setCommand('');
      } else {
        const next = historyIdx - 1;
        setHistoryIdx(next);
        setCommand(history[next]);
      }
    }
  }

  async function handleCopyAll() {
    const text = entries
      .map((e) => `[${e.time}] > ${e.command}\n${e.lines.join('\n')}`)
      .join('\n\n');
    await copyText(text);
    setCopiedId('all');
    window.setTimeout(() => setCopiedId(null), 1500);
  }

  async function handleCopyEntry(entry: ConsoleEntry) {
    await copyText(`[${entry.time}] > ${entry.command}\n${entry.lines.join('\n')}`);
    setCopiedId(entry.id);
    window.setTimeout(() => setCopiedId(null), 1500);
  }

  return (
    <div className="flex flex-col gap-3">
      {/* Toolbar */}
      <div className="flex flex-wrap items-center justify-between gap-2">
        <div className="flex flex-wrap items-center gap-1.5">
          {QUICK_COMMANDS.map((cmd) => (
            <button
              key={cmd}
              type="button"
              disabled={running}
              onClick={() => void execute(cmd)}
              className="px-2.5 py-1 text-[11.5px] font-mono border border-[#26262e] bg-[#121216] hover:border-red-600/80 text-zinc-300 hover:text-zinc-100 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap transition-colors"
            >
              {cmd}
            </button>
          ))}
        </div>

        <div className="flex items-center gap-1.5">
          <button
            type="button"
            disabled={entries.length === 0}
            onClick={() => void handleCopyAll()}
            className="flex items-center gap-1.5 px-2.5 py-1 text-[11.5px] border border-[#26262e] bg-[#121216] hover:border-zinc-500 text-zinc-300 rounded-[2px] cursor-pointer disabled:opacity-40 whitespace-nowrap"
          >
            {copiedId === 'all' ? <Check className="w-3.5 h-3.5 text-emerald-400" /> : <Copy className="w-3.5 h-3.5" />}
            <span>{copiedId === 'all' ? 'Copied' : 'Copy all'}</span>
          </button>
          <button
            type="button"
            disabled={entries.length === 0}
            onClick={() => setEntries([])}
            className="flex items-center gap-1.5 px-2.5 py-1 text-[11.5px] border border-[#26262e] bg-[#121216] hover:border-red-700 text-zinc-300 rounded-[2px] cursor-pointer disabled:opacity-40 whitespace-nowrap"
          >
            <Trash2 className="w-3.5 h-3.5" />
            <span>Clear</span>
          </button>
        </div>
      </div>

      {/* Main terminal buffer */}
      <div
        ref={scrollRef}
        className="border border-[#24242b] bg-[#0a0a0c] font-mono text-[12px] leading-5 h-[calc(100vh-290px)] min-h-[340px] max-h-[640px] overflow-y-auto p-4 flex flex-col gap-3"
      >
        {entries.length === 0 ? (
          <div className="text-zinc-600">Console buffer cleared.</div>
        ) : (
          entries.map((entry) => (
            <div key={entry.id} className="group border-b border-[#19191f] pb-2.5 last:border-b-0">
              <div className="flex items-center justify-between gap-2">
                <div className="flex flex-wrap items-center gap-2 min-w-0">
                  <span className="text-zinc-600 tabular-nums text-[11px]">[{entry.time}]</span>
                  <span className={entry.ok ? 'text-red-400' : 'text-red-500'}>&gt;</span>
                  <span className="text-zinc-100 break-all">{entry.command}</span>
                  {entry.dryRun && (
                    <span className="text-[10px] text-amber-400 border border-amber-800/70 px-1">
                      DRY RUN
                    </span>
                  )}
                  {entry.denied && (
                    <span className="text-[10px] text-red-300 border border-red-800 px-1">
                      PERMISSION DENIED
                    </span>
                  )}
                  {!entry.ok && !entry.denied && (
                    <span className="text-[10px] text-red-400 border border-red-900/70 px-1">
                      FAILED
                    </span>
                  )}
                </div>
                <button
                  type="button"
                  onClick={() => void handleCopyEntry(entry)}
                  title="Copy entry"
                  className="opacity-0 group-hover:opacity-100 focus:opacity-100 text-zinc-500 hover:text-zinc-200 cursor-pointer shrink-0 transition-opacity"
                >
                  {copiedId === entry.id ? (
                    <Check className="w-3.5 h-3.5 text-emerald-400" />
                  ) : (
                    <Copy className="w-3.5 h-3.5" />
                  )}
                </button>
              </div>
              <div className="mt-1 pl-4 flex flex-col gap-0.5">
                {entry.lines.map((line, i) => (
                  <div
                    key={i}
                    className={`whitespace-pre-wrap break-words text-[11.5px] ${
                      entry.ok ? 'text-zinc-300' : 'text-red-300'
                    }`}
                  >
                    {line}
                  </div>
                ))}
              </div>
            </div>
          ))
        )}
      </div>

      {/* Command input */}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          const toRun = command;
          setCommand('');
          void execute(toRun);
        }}
        className="flex border border-[#2c2c35] focus-within:border-red-600 bg-[#0e0e12] rounded-[2px] overflow-hidden"
      >
        <span className="px-3 py-2 font-mono text-[12px] text-red-500 select-none bg-[#121216] border-r border-[#24242b]">
          &gt;
        </span>
        <input
          type="text"
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          onKeyDown={handleKeyDown}
          placeholder="Enter server command (e.g. /who, /wave status, /rank effective <user>)"
          autoFocus
          className="flex-1 min-w-0 bg-transparent focus:outline-none px-3 py-2 font-mono text-[12px] text-zinc-100 placeholder:text-zinc-600"
        />
        <button
          type="submit"
          disabled={running || !command.trim()}
          className="px-4 py-2 bg-red-700 hover:bg-red-600 disabled:opacity-45 text-white text-[12px] font-medium cursor-pointer whitespace-nowrap transition-colors"
        >
          {running ? 'Running...' : 'Execute'}
        </button>
      </form>

      {/* Broadcast bar */}
      <form
        onSubmit={(e) => {
          e.preventDefault();
          const text = announce.trim();
          if (!text) return;
          setAnnounce('');
          void execute(`/announce ${text}`);
        }}
        className="flex flex-wrap sm:flex-nowrap items-center gap-2 border border-[#24242b] bg-[#121216] px-3 py-2 rounded-[2px]"
      >
        <span className="font-mono text-[11px] text-zinc-400 shrink-0">/announce</span>
        <input
          type="text"
          value={announce}
          onChange={(e) => setAnnounce(e.target.value)}
          placeholder="Broadcast message to all connected players..."
          className="flex-1 min-w-[180px] bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
        />
        <button
          type="submit"
          disabled={running || !announce.trim()}
          className="px-3 py-1.5 border border-[#32323c] bg-[#18181e] hover:border-red-600 text-zinc-200 text-[12px] rounded-[2px] cursor-pointer disabled:opacity-45 whitespace-nowrap"
        >
          Broadcast
        </button>
      </form>
    </div>
  );
}
