import React, { useState } from 'react';
import { FlaskConical, Megaphone, Play, RotateCw, Server, Terminal } from 'lucide-react';
import {
  dispatchServerCommand,
  restartRustProcess,
  runHeadlessDemo,
} from '../api/client';
import type {
  CommandAuditRecord,
  DemoRunResponse,
  PlatformStatusResponse,
} from '../types/aegis';

interface CommandAndVerifyPanelProps {
  token: string | null;
  platformStatus: PlatformStatusResponse | null;
  audits: CommandAuditRecord[];
  onRefresh: () => void;
}

const PRESET_COMMANDS = [
  '/who',
  '/wave status',
  '/server info',
  '/server list',
];

export function CommandAndVerifyPanel({
  token,
  platformStatus,
  audits,
  onRefresh,
}: CommandAndVerifyPanelProps) {
  const [commandInput, setCommandInput] = useState('/server info');
  const [announceInput, setAnnounceInput] = useState('');
  const [consoleHistory, setConsoleHistory] = useState<
    { id: string; cmd: string; ok: boolean; dryRun: boolean; lines: string[] }[]
  >([]);
  const [runningCmd, setRunningCmd] = useState(false);
  const [demoRunning, setDemoRunning] = useState(false);
  const [demoResult, setDemoResult] = useState<DemoRunResponse | null>(null);
  const [demoError, setDemoError] = useState<string | null>(null);
  const [confirmRestart, setConfirmRestart] = useState(false);
  const [restarting, setRestarting] = useState(false);
  const [restartMsg, setRestartMsg] = useState<{ ok: boolean; text: string } | null>(null);

  async function executeCommand(raw: string) {
    const trimmed = raw.trim();
    if (!trimmed) return;
    if (!token) {
      setConsoleHistory((prev) => [
        {
          id: `${Date.now()}`,
          cmd: trimmed,
          ok: false,
          dryRun: false,
          lines: ['Sign in to execute commands against the Rust CommandEngine.'],
        },
        ...prev,
      ]);
      return;
    }
    setRunningCmd(true);
    try {
      const res = await dispatchServerCommand(token, trimmed);
      setConsoleHistory((prev) => [
        {
          id: `${Date.now()}`,
          cmd: trimmed,
          ok: res.ok,
          dryRun: Boolean(res.dry_run),
          lines: res.lines,
        },
        ...prev,
      ]);
      onRefresh();
    } catch (err) {
      setConsoleHistory((prev) => [
        {
          id: `${Date.now()}`,
          cmd: trimmed,
          ok: false,
          dryRun: false,
          lines: [err instanceof Error ? err.message : 'Command error'],
        },
        ...prev,
      ]);
    } finally {
      setRunningCmd(false);
    }
  }

  async function handleRunDemo() {
    if (!token) return;
    setDemoRunning(true);
    setDemoError(null);
    try {
      const res = await runHeadlessDemo(token);
      setDemoResult(res);
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Failed to run verification suite';
      setDemoError(msg);
      setDemoResult({ ok: false, exit_code: 1, output: msg });
    } finally {
      setDemoRunning(false);
    }
  }

  async function handleRestartRust() {
    if (!token) return;
    setConfirmRestart(false);
    setRestarting(true);
    setRestartMsg(null);
    try {
      const res = await restartRustProcess(token);
      setRestartMsg({
        ok: true,
        text: res.message || 'Restarting authoritative Rust server process...',
      });
      window.setTimeout(onRefresh, 4000);
    } catch (err) {
      setRestartMsg({
        ok: false,
        text: err instanceof Error ? err.message : 'Failed to restart Rust server',
      });
    } finally {
      setRestarting(false);
    }
  }

  const uptimeMinutes = ((platformStatus?.uptime_secs ?? 0) / 60).toFixed(1);

  return (
    <div className="space-y-6">
      <div className="grid grid-cols-1 xl:grid-cols-12 gap-6">
        {/* Live Rust Command Console */}
        <div className="xl:col-span-7 bg-[#0c0c10] border border-zinc-800/90 rounded-lg p-5 flex flex-col">
          <div className="flex flex-wrap items-center justify-between gap-2 mb-3">
            <h2 className="text-2xl font-bold italic text-zinc-50 flex items-center gap-2">
              <Terminal className="w-4 h-4 text-red-500" aria-hidden="true" />
              <span>Command Console</span>
            </h2>
            <div className="flex flex-wrap gap-1.5">
              {PRESET_COMMANDS.map((cmd) => (
                <button
                  key={cmd}
                  type="button"
                  onClick={() => {
                    setCommandInput(cmd);
                    void executeCommand(cmd);
                  }}
                  className="px-2.5 py-1 bg-[#050507] border border-zinc-800 hover:border-red-700/70 rounded text-[11px] font-mono text-zinc-300 hover:text-zinc-50 transition-colors whitespace-nowrap shrink-0 cursor-pointer"
                >
                  {cmd}
                </button>
              ))}
            </div>
          </div>

          <form
            onSubmit={(e) => {
              e.preventDefault();
              void executeCommand(commandInput);
            }}
            className="flex items-center gap-2 mb-2.5"
          >
            <input
              type="text"
              value={commandInput}
              onChange={(e) => setCommandInput(e.target.value)}
              placeholder="/rank grant ReconOne FIELD-OPERATIVE perm global"
              aria-label="Server command input"
              className="flex-1 px-3 py-2 bg-[#050507] border border-zinc-800 rounded-md text-xs font-mono text-zinc-100 placeholder:text-zinc-500 focus:outline-none focus:ring-2 focus:ring-red-600"
            />
            <button
              type="submit"
              disabled={runningCmd}
              className="flex items-center gap-1.5 px-4 py-2 bg-red-600 hover:bg-red-500 disabled:opacity-50 text-white italic font-semibold text-xs rounded-md whitespace-nowrap shrink-0 cursor-pointer"
            >
              <Play className="w-3.5 h-3.5" aria-hidden="true" />
              <span>{runningCmd ? 'Running...' : 'Execute'}</span>
            </button>
          </form>

          <form
            onSubmit={(e) => {
              e.preventDefault();
              const msg = announceInput.trim();
              if (!msg) return;
              setAnnounceInput('');
              void executeCommand(`/announce ${msg}`);
            }}
            className="flex items-center gap-2 mb-4"
          >
            <input
              type="text"
              value={announceInput}
              onChange={(e) => setAnnounceInput(e.target.value)}
              placeholder="Broadcast announcement to active shard..."
              aria-label="Server announcement input"
              className="flex-1 px-3 py-2 bg-[#050507] border border-zinc-800 rounded-md text-xs text-zinc-100 placeholder:text-zinc-500 focus:outline-none focus:ring-2 focus:ring-red-600"
            />
            <button
              type="submit"
              disabled={runningCmd || !announceInput.trim()}
              className="flex items-center gap-1.5 px-4 py-2 bg-zinc-900 hover:bg-zinc-800 border border-zinc-700 disabled:opacity-50 text-zinc-100 italic font-medium text-xs rounded-md whitespace-nowrap shrink-0 cursor-pointer"
            >
              <Megaphone className="w-3.5 h-3.5 text-red-400" aria-hidden="true" />
              <span>Announce</span>
            </button>
          </form>

          <div className="flex-1 bg-[#050507] border border-zinc-800/90 rounded-md p-3 overflow-y-auto max-h-[340px] min-h-[220px] font-mono text-xs space-y-3">
            {consoleHistory.length === 0 ? (
              <div className="text-zinc-500 font-sans italic">
                Commands dispatch directly through the Rust CommandEngine with audit logging enabled.
              </div>
            ) : (
              consoleHistory.map((item) => (
                <div key={item.id} className="space-y-1">
                  <div className="text-zinc-400">
                    $ {item.cmd}{' '}
                    {item.dryRun && <span className="text-amber-400">[dry run]</span>}
                  </div>
                  {item.lines.map((line, idx) => (
                    <div
                      key={idx}
                      className={
                        item.dryRun
                          ? 'text-amber-300 pl-2'
                          : item.ok
                            ? 'text-emerald-300 pl-2'
                            : 'text-red-300 pl-2'
                      }
                    >
                      {line}
                    </div>
                  ))}
                </div>
              ))
            )}
          </div>
        </div>

        {/* Supervised Rust Process & Logs */}
        <div className="xl:col-span-5 bg-[#0c0c10] border border-zinc-800/90 rounded-lg p-5 flex flex-col">
          <div className="flex items-center justify-between gap-3 mb-3">
            <h3 className="text-2xl font-bold italic text-zinc-50 flex items-center gap-2">
              <Server className="w-4 h-4 text-red-500" aria-hidden="true" />
              <span>Rust Runtime Process</span>
            </h3>
            <button
              type="button"
              disabled={!token || restarting}
              onClick={() => setConfirmRestart(true)}
              className="flex items-center gap-1.5 px-3 py-1.5 bg-zinc-900 hover:bg-red-950/60 border border-red-900/70 disabled:opacity-50 text-zinc-100 italic text-xs font-medium rounded-md whitespace-nowrap shrink-0 cursor-pointer"
            >
              <RotateCw className="w-3.5 h-3.5 text-red-400" aria-hidden="true" />
              <span>{restarting ? 'Restarting...' : 'Restart Rust'}</span>
            </button>
          </div>

          {confirmRestart && (
            <div className="mb-3 p-3 bg-red-950/35 border border-red-800/70 rounded-md flex flex-wrap items-center justify-between gap-2 text-xs text-red-100">
              <span>Restart the Rust process? Active connections drop briefly.</span>
              <div className="flex items-center gap-2 shrink-0">
                <button
                  type="button"
                  onClick={() => setConfirmRestart(false)}
                  className="px-2.5 py-1 bg-zinc-900 border border-zinc-700 rounded text-xs italic text-zinc-200 cursor-pointer"
                >
                  Cancel
                </button>
                <button
                  type="button"
                  onClick={() => void handleRestartRust()}
                  className="px-2.5 py-1 bg-red-600 hover:bg-red-500 rounded text-xs italic font-semibold text-white cursor-pointer"
                >
                  Confirm
                </button>
              </div>
            </div>
          )}

          {restartMsg && (
            <div
              className={`mb-3 p-2.5 rounded-md border text-xs ${
                restartMsg.ok
                  ? 'bg-emerald-950/30 border-emerald-800/60 text-emerald-200'
                  : 'bg-red-950/40 border-red-800/70 text-red-200'
              }`}
            >
              {restartMsg.text}
            </div>
          )}

          <div className="grid grid-cols-2 sm:grid-cols-4 gap-2 mb-3 text-xs font-mono tabular-nums">
            <div className="p-2.5 bg-[#050507] border border-zinc-800 rounded-md">
              <div className="text-zinc-500 font-sans italic text-[11px]">Health</div>
              <div
                className={
                  platformStatus?.rust_healthy ? 'text-emerald-400 font-semibold' : 'text-amber-400 font-semibold'
                }
              >
                {platformStatus?.rust_healthy ? 'Healthy' : 'Starting'}
              </div>
            </div>
            <div className="p-2.5 bg-[#050507] border border-zinc-800 rounded-md">
              <div className="text-zinc-500 font-sans italic text-[11px]">PID</div>
              <div className="text-zinc-100">{platformStatus?.rust_pid ?? '—'}</div>
            </div>
            <div className="p-2.5 bg-[#050507] border border-zinc-800 rounded-md">
              <div className="text-zinc-500 font-sans italic text-[11px]">Uptime</div>
              <div className="text-zinc-100">{uptimeMinutes}m</div>
            </div>
            <div className="p-2.5 bg-[#050507] border border-zinc-800 rounded-md">
              <div className="text-zinc-500 font-sans italic text-[11px]">Binary</div>
              <div className="text-zinc-300 truncate" title={platformStatus?.rust_binary ?? ''}>
                {platformStatus?.rust_binary ?? '—'}
              </div>
            </div>
          </div>

          <div className="flex-1 bg-[#050507] border border-zinc-800/90 rounded-md p-3 overflow-y-auto max-h-[280px] min-h-[180px] font-mono text-[11px] text-zinc-300 space-y-1">
            {(platformStatus?.logs ?? []).slice(-80).map((line, i) => (
              <div key={i} className="break-all">
                {line}
              </div>
            ))}
            {(platformStatus?.logs ?? []).length === 0 && (
              <div className="text-zinc-500 italic">No supervisor logs captured yet.</div>
            )}
          </div>
        </div>
      </div>

      {/* Headless Verification Runner */}
      <div className="bg-[#0c0c10] border border-zinc-800/90 rounded-lg p-5">
        <div className="flex flex-wrap items-center justify-between gap-4 mb-3">
          <div>
            <h3 className="text-2xl font-bold italic text-zinc-50 flex items-center gap-2">
              <FlaskConical className="w-4 h-4 text-red-500" aria-hidden="true" />
              <span>Headless Verification Suite</span>
            </h3>
            <p className="text-xs text-zinc-400 mt-0.5">
              Runs the compiled Rust <code className="font-mono text-zinc-200">zs-server demo</code> binary to verify rank inheritance, synergies, permissions, Hive-Mind mutations, and persistence.
            </p>
          </div>
          <button
            type="button"
            disabled={!token || demoRunning}
            onClick={() => void handleRunDemo()}
            className="flex items-center gap-1.5 px-4 py-2 bg-red-600 hover:bg-red-500 disabled:opacity-50 text-white italic font-semibold text-xs rounded-md transition-colors whitespace-nowrap shrink-0 cursor-pointer"
          >
            <FlaskConical className="w-3.5 h-3.5" aria-hidden="true" />
            <span>{demoRunning ? 'Running...' : 'Run Verification Demo'}</span>
          </button>
        </div>
        {demoError && (
          <div className="mb-2 text-xs text-red-300">{demoError}</div>
        )}
        {demoResult && (
          <div className="mt-3">
            <div className="text-xs font-mono mb-2">
              <span className={demoResult.ok ? 'text-emerald-400' : 'text-red-400'}>
                {demoResult.ok ? 'Passed' : 'Failed'} (exit {demoResult.exit_code})
              </span>
            </div>
            <pre className="p-3 bg-[#050507] border border-zinc-800 rounded-md font-mono text-[11px] text-zinc-300 overflow-x-auto max-h-[300px]">
              {demoResult.output}
            </pre>
          </div>
        )}
      </div>

      {/* Persistent Command Audit Table */}
      <div className="bg-[#0c0c10] border border-zinc-800/90 rounded-lg p-5">
        <h3 className="text-xl font-bold italic text-zinc-50 mb-3">
          Recent Command Audit Trail
        </h3>
        {!token ? (
          <div className="text-xs italic text-zinc-400">
            Sign in to view audited administrative commands from the persistent store.
          </div>
        ) : (
          <div className="overflow-x-auto">
            <table className="w-full text-left border-collapse text-xs">
              <thead>
                <tr className="border-b border-zinc-800 text-zinc-400 italic">
                  <th className="py-2 pr-3 font-medium">Actor</th>
                  <th className="py-2 px-3 font-medium">Command</th>
                  <th className="py-2 px-3 font-medium">Outcome</th>
                  <th className="py-2 pl-3 text-right font-medium">Time</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-900 font-mono text-[11px]">
                {audits.map((a) => (
                  <tr key={a.id} className="hover:bg-red-950/15 transition-colors">
                    <td className="py-2 pr-3 text-zinc-200">{a.actor_label}</td>
                    <td className="py-2 px-3 text-zinc-300">{a.raw_command}</td>
                    <td
                      className={`py-2 px-3 ${
                        a.succeeded ? 'text-emerald-400' : 'text-red-400'
                      }`}
                    >
                      {a.succeeded ? 'OK' : 'FAIL'} — {a.outcome_summary}
                    </td>
                    <td className="py-2 pl-3 text-right text-zinc-500 tabular-nums">
                      {new Date(a.created_at).toLocaleTimeString([], { hour12: false })}
                    </td>
                  </tr>
                ))}
                {audits.length === 0 && (
                  <tr>
                    <td colSpan={4} className="py-4 text-center text-zinc-500 font-sans italic">
                      No command audit records logged yet.
                    </td>
                  </tr>
                )}
              </tbody>
            </table>
          </div>
        )}
      </div>
    </div>
  );
}
