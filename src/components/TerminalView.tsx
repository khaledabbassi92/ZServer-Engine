import React, { useState } from 'react';
import { dispatchServerCommand } from '../api/client';

interface TerminalEntry {
  id: number;
  time: string;
  command: string;
  ok: boolean;
  dryRun: boolean;
  lines: string[];
}

interface TerminalViewProps {
  token: string;
  onAfterCommand: () => Promise<void>;
}

const QUICK_COMMANDS = ['/who', '/wave status', '/server info', '/server list'];

export function TerminalView({ token, onAfterCommand }: TerminalViewProps) {
  const [command, setCommand] = useState('');
  const [announce, setAnnounce] = useState('');
  const [running, setRunning] = useState(false);
  const [history, setHistory] = useState<string[]>([]);
  const [historyIdx, setHistoryIdx] = useState<number>(-1);
  const [entries, setEntries] = useState<TerminalEntry[]>([
    {
      id: 0,
      time: new Date().toISOString().slice(11, 19),
      command: '(ready)',
      ok: true,
      dryRun: false,
      lines: ['Connected to /api/v1/admin/command. Use ArrowUp/ArrowDown for history.'],
    },
  ]);

  async function execute(raw: string) {
    const trimmed = raw.trim();
    if (!trimmed) return;
    setRunning(true);
    const time = new Date().toISOString().slice(11, 19);
    try {
      const res = await dispatchServerCommand(token, trimmed);
      setEntries((prev) => [
        ...prev,
        {
          id: Date.now() + prev.length,
          time,
          command: trimmed,
          ok: res.ok,
          dryRun: res.dry_run,
          lines: res.lines.length ? res.lines : ['(no output)'],
        },
      ]);
      setHistory((prev) => [trimmed, ...prev.filter((c) => c !== trimmed)].slice(0, 40));
      setHistoryIdx(-1);
      await onAfterCommand();
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Command execution failed';
      setEntries((prev) => [
        ...prev,
        {
          id: Date.now() + prev.length,
          time,
          command: trimmed,
          ok: false,
          dryRun: false,
          lines: [`ERROR: ${msg}`],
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

  async function handleCommandSubmit(e: React.FormEvent) {
    e.preventDefault();
    const toRun = command;
    setCommand('');
    await execute(toRun);
  }

  async function handleAnnounceSubmit(e: React.FormEvent) {
    e.preventDefault();
    const text = announce.trim();
    if (!text) return;
    setAnnounce('');
    await execute(`/announce ${text}`);
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 pb-3">
        <div>
          <h2 className="text-2xl font-bold uppercase text-white">Command Terminal</h2>
          <p className="text-[11px] text-zinc-500">
            Executes server commands through Rust /api/v1/admin/command and refreshes DB state.
          </p>
        </div>

        <button
          type="button"
          onClick={() => setEntries([])}
          className="px-3 py-1.5 text-xs uppercase border border-zinc-700 bg-[#0b0b0f] hover:border-zinc-500 text-zinc-300 cursor-pointer"
        >
          Clear Output
        </button>
      </div>

      <div className="flex flex-wrap gap-2">
        {QUICK_COMMANDS.map((cmd) => (
          <button
            key={cmd}
            type="button"
            disabled={running}
            onClick={() => void execute(cmd)}
            className="px-3 py-1.5 text-xs border border-zinc-800 bg-[#0b0b0f] hover:border-red-500 text-zinc-200 cursor-pointer disabled:opacity-50"
          >
            {cmd}
          </button>
        ))}
      </div>

      <div className="border border-zinc-800 bg-[#050507] min-h-[340px] max-h-[480px] overflow-y-auto p-4 flex flex-col gap-3 text-xs">
        {entries.length === 0 ? (
          <div className="text-zinc-600">Output buffer cleared.</div>
        ) : (
          entries.map((entry) => (
            <div key={entry.id} className="flex flex-col gap-1 border-b border-zinc-900 pb-2.5 last:border-b-0">
              <div className="flex flex-wrap items-center gap-2">
                <span className="text-zinc-600">[{entry.time}]</span>
                <span className="text-red-400 font-semibold">&gt; {entry.command}</span>
                {entry.dryRun && (
                  <span className="px-1.5 py-0.5 text-[10px] border border-amber-600 text-amber-300">
                    DRY RUN
                  </span>
                )}
                {!entry.ok && (
                  <span className="text-[10px] text-red-400 font-semibold">FAILED</span>
                )}
              </div>
              {entry.lines.map((line, i) => (
                <div
                  key={i}
                  className={`pl-4 whitespace-pre-wrap break-words ${
                    entry.ok ? 'text-zinc-300' : 'text-red-200'
                  }`}
                >
                  {line}
                </div>
              ))}
            </div>
          ))
        )}
      </div>

      <form onSubmit={(e) => void handleCommandSubmit(e)} className="flex gap-2">
        <span className="bg-[#0b0b0f] border border-zinc-800 px-3 py-2 text-xs text-red-500 font-semibold select-none">
          &gt;
        </span>
        <input
          type="text"
          value={command}
          onChange={(e) => setCommand(e.target.value)}
          onKeyDown={handleKeyDown}
          placeholder="/who, /wave status, /server info, ..."
          className="flex-1 bg-[#0b0b0f] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-2 text-xs text-zinc-100"
        />
        <button
          type="submit"
          disabled={running || !command.trim()}
          className="px-5 py-2 bg-red-600 hover:bg-red-500 disabled:opacity-50 text-white text-xs font-semibold uppercase cursor-pointer"
        >
          {running ? 'Running...' : 'Run'}
        </button>
      </form>

      <form
        onSubmit={(e) => void handleAnnounceSubmit(e)}
        className="border border-zinc-800 bg-[#0b0b0f] p-3 flex flex-wrap sm:flex-nowrap items-center gap-2"
      >
        <span className="text-[11px] uppercase text-zinc-400 shrink-0 px-1">/announce</span>
        <input
          type="text"
          value={announce}
          onChange={(e) => setAnnounce(e.target.value)}
          placeholder="Broadcast message to active players..."
          className="flex-1 min-w-[200px] bg-[#050507] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-1.5 text-xs text-zinc-100"
        />
        <button
          type="submit"
          disabled={running || !announce.trim()}
          className="px-4 py-1.5 border border-red-600/80 bg-red-950/30 hover:bg-red-600 text-zinc-100 text-xs uppercase font-semibold cursor-pointer disabled:opacity-50"
        >
          Send
        </button>
      </form>
    </div>
  );
}
