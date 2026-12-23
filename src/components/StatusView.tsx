import React, { useState } from 'react';
import { restartRustProcess, runHeadlessDemo } from '../api/client';
import type {
  DemoRunResponse,
  PlatformStatusResponse,
  WorldStateResponse,
} from '../types/aegis';

interface StatusViewProps {
  token: string;
  platformStatus: PlatformStatusResponse | null;
  world: WorldStateResponse | null;
  onRefresh: () => Promise<void>;
}

function formatUptime(secs: number): string {
  const h = Math.floor(secs / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (h > 0) return `${h}h ${m}m ${s}s`;
  return `${m}m ${s}s`;
}

function formatBytes(bytes?: number): string {
  if (!bytes) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function StatusView({ token, platformStatus, world, onRefresh }: StatusViewProps) {
  const [confirmRestart, setConfirmRestart] = useState(false);
  const [actionBusy, setActionBusy] = useState<'restart' | 'demo' | 'refresh' | null>(null);
  const [actionMessage, setActionMessage] = useState<string | null>(null);
  const [actionError, setActionError] = useState<string | null>(null);
  const [demoResult, setDemoResult] = useState<DemoRunResponse | null>(null);

  async function handleRefresh() {
    setActionBusy('refresh');
    setActionError(null);
    try {
      await onRefresh();
    } catch (err) {
      setActionError(err instanceof Error ? err.message : 'Refresh failed');
    } finally {
      setActionBusy(null);
    }
  }

  async function handleRestart() {
    setActionBusy('restart');
    setActionError(null);
    setActionMessage(null);
    try {
      const res = await restartRustProcess(token);
      setActionMessage(res.message);
      setConfirmRestart(false);
      window.setTimeout(() => {
        void onRefresh();
      }, 4000);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : 'Restart failed');
    } finally {
      setActionBusy(null);
    }
  }

  async function handleDemo() {
    setActionBusy('demo');
    setActionError(null);
    setActionMessage(null);
    try {
      const res = await runHeadlessDemo(token);
      setDemoResult(res);
    } catch (err) {
      setActionError(err instanceof Error ? err.message : 'Demo failed');
    } finally {
      setActionBusy(null);
    }
  }

  const rows: [string, string, string?][] = [
    [
      'RUST PROCESS',
      platformStatus?.rust_running ? 'RUNNING' : 'STOPPED',
      platformStatus?.rust_running ? 'text-red-400' : 'text-zinc-500',
    ],
    [
      'HEALTH CHECK',
      platformStatus?.rust_healthy ? 'HEALTHY' : 'UNREACHABLE',
      platformStatus?.rust_healthy ? 'text-zinc-100' : 'text-red-400',
    ],
    ['PID', platformStatus?.rust_pid ? String(platformStatus.rust_pid) : '-'],
    ['BINARY', platformStatus?.rust_binary || '-'],
    ['UPTIME', formatUptime(platformStatus?.uptime_secs ?? 0)],
    ['HTTP BIND', platformStatus?.http_bind || '127.0.0.1:8090'],
    ['QUIC BIND', platformStatus?.quic_bind || '127.0.0.1:9000'],
    ['ADMIN CONFIG', platformStatus?.admin_config_path || 'config/admin.toml'],
    ['LOCAL LOG DIR', platformStatus?.log_dir || 'data/logs'],
    [
      'HTTP LOG SIZE',
      formatBytes(platformStatus?.http_log_size_bytes),
    ],
    [
      'RUST LOG SIZE',
      formatBytes(platformStatus?.rust_log_size_bytes),
    ],
  ];

  const worldRows: [string, string][] = world
    ? [
        ['SERVER ID', world.server_id],
        ['DISPLAY NAME', world.display_name],
        ['REGION / MODE', `${world.region} / ${world.mode}`],
        ['MAP', world.map_name],
        ['TICK / MAX PLAYERS', `${world.tick_rate_hz} Hz / ${world.max_players}`],
        ['WAVE / PHASE', `#${world.snapshot.wave_number} (${world.snapshot.phase})`],
        ['DIFFICULTY', world.snapshot.difficulty],
        ['ALIVE PLAYERS', String(world.snapshot.alive_players)],
        ['ALIVE ZOMBIES', String(world.snapshot.alive_zombies)],
        ['PENDING SPAWNS', String(world.snapshot.pending_spawns)],
      ]
    : [['WORLD STATE', 'Waiting for Rust server /api/v1/world...']];

  return (
    <div className="flex flex-col gap-5">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 pb-3">
        <div>
          <h2 className="text-2xl font-bold uppercase text-white">Server Status</h2>
          <p className="text-[11px] text-zinc-500">
            Plain text health, process state, world counters, and supervisor controls.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => void handleRefresh()}
            disabled={actionBusy !== null}
            className="px-3 py-1.5 text-xs uppercase border border-zinc-700 bg-[#0b0b0f] hover:border-zinc-500 text-zinc-200 cursor-pointer disabled:opacity-50"
          >
            {actionBusy === 'refresh' ? 'Refreshing...' : 'Refresh'}
          </button>
          <button
            type="button"
            onClick={() => void handleDemo()}
            disabled={actionBusy !== null}
            className="px-3 py-1.5 text-xs uppercase border border-zinc-700 bg-[#0b0b0f] hover:border-red-500 text-zinc-200 cursor-pointer disabled:opacity-50"
          >
            {actionBusy === 'demo' ? 'Running Demo...' : 'Run Demo'}
          </button>
          <button
            type="button"
            onClick={() => setConfirmRestart((prev) => !prev)}
            disabled={actionBusy !== null}
            className="px-3 py-1.5 text-xs uppercase bg-red-600 hover:bg-red-500 text-white font-semibold cursor-pointer disabled:opacity-50"
          >
            Restart Rust
          </button>
        </div>
      </div>

      {confirmRestart && (
        <div className="border border-red-700 bg-red-950/35 px-4 py-3 flex flex-wrap items-center justify-between gap-3 text-xs">
          <span>Send SIGTERM to the supervised Rust process and auto-restart?</span>
          <div className="flex gap-2">
            <button
              type="button"
              onClick={() => setConfirmRestart(false)}
              className="px-3 py-1 border border-zinc-700 bg-[#050507] text-zinc-200 cursor-pointer"
            >
              Cancel
            </button>
            <button
              type="button"
              onClick={() => void handleRestart()}
              disabled={actionBusy === 'restart'}
              className="px-3 py-1 bg-red-600 hover:bg-red-500 text-white font-semibold cursor-pointer disabled:opacity-50"
            >
              {actionBusy === 'restart' ? 'Restarting...' : 'Confirm Restart'}
            </button>
          </div>
        </div>
      )}

      {actionMessage && (
        <div className="border border-zinc-700 bg-[#0b0b0f] px-4 py-2.5 text-xs text-zinc-200">
          {actionMessage}
        </div>
      )}

      {actionError && (
        <div className="border border-red-700 bg-red-950/40 px-4 py-2.5 text-xs text-red-200">
          {actionError}
        </div>
      )}

      <div className="grid grid-cols-1 lg:grid-cols-2 gap-5">
        <div className="border border-zinc-800 bg-[#0b0b0f]">
          <div className="px-4 py-2.5 border-b border-zinc-800 text-xs uppercase tracking-wider text-red-400">
            Process & Storage
          </div>
          <div className="divide-y divide-zinc-900">
            {rows.map(([label, value, color]) => (
              <div key={label} className="px-4 py-2 flex items-center justify-between gap-4 text-xs">
                <span className="text-zinc-500 shrink-0">{label}</span>
                <span className={`${color || 'text-zinc-100'} text-right break-all`}>{value}</span>
              </div>
            ))}
          </div>
        </div>

        <div className="border border-zinc-800 bg-[#0b0b0f]">
          <div className="px-4 py-2.5 border-b border-zinc-800 text-xs uppercase tracking-wider text-red-400">
            Live World State
          </div>
          <div className="divide-y divide-zinc-900">
            {worldRows.map(([label, value]) => (
              <div key={label} className="px-4 py-2 flex items-center justify-between gap-4 text-xs">
                <span className="text-zinc-500 shrink-0">{label}</span>
                <span className="text-zinc-100 text-right break-all">{value}</span>
              </div>
            ))}
          </div>
        </div>
      </div>

      {demoResult && (
        <div className="border border-zinc-800 bg-[#0b0b0f]">
          <div className="px-4 py-2 border-b border-zinc-800 flex items-center justify-between text-xs">
            <span className={demoResult.ok ? 'text-zinc-200' : 'text-red-400'}>
              Demo Output — Exit Code {demoResult.exit_code}
            </span>
            <button
              type="button"
              onClick={() => setDemoResult(null)}
              className="text-zinc-500 hover:text-zinc-200 cursor-pointer"
            >
              Close
            </button>
          </div>
          <pre className="p-4 text-[11px] leading-5 text-zinc-300 overflow-x-auto max-h-72 overflow-y-auto whitespace-pre-wrap">
            {demoResult.output || '(no output)'}
          </pre>
        </div>
      )}

      <div className="border border-zinc-800 bg-[#0b0b0f]">
        <div className="px-4 py-2 border-b border-zinc-800 flex items-center justify-between text-xs">
          <span className="uppercase tracking-wider text-red-400">Recent Supervisor / Rust Tail</span>
          <span className="text-zinc-500">{platformStatus?.logs.length ?? 0} lines</span>
        </div>
        <pre className="p-4 text-[11px] leading-5 text-zinc-300 bg-[#050507] max-h-64 overflow-auto whitespace-pre-wrap">
          {platformStatus?.logs?.length
            ? platformStatus.logs.join('\n')
            : 'No log output yet.'}
        </pre>
      </div>
    </div>
  );
}
