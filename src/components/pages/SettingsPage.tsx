import React, { useEffect, useState } from 'react';
import {
  dispatchServerCommand,
  evaluateRankPermission,
  restartRustProcess,
  runHeadlessDemo,
} from '../../api/client';
import { DIFFICULTIES, fmtBytes, fmtDate, type DifficultyPreset } from '../../lib/adminUtils';
import type {
  AdminOverviewResponse,
  DemoRunResponse,
  MeResponse,
  PlatformStatusResponse,
  RankEvaluationResponse,
  WorldStateResponse,
} from '../../types/aegis';
import { ConfirmDialog } from '../ui/ConfirmDialog';
import { Notice } from '../ui/Notice';

interface SettingsPageProps {
  token: string;
  operator: MeResponse | null;
  platformStatus: PlatformStatusResponse | null;
  world: WorldStateResponse | null;
  overview: AdminOverviewResponse | null;
  adminError: string | null;
  onRefresh: () => Promise<void>;
}

export function SettingsPage({
  token,
  operator,
  platformStatus,
  world,
  overview,
  adminError,
  onRefresh,
}: SettingsPageProps) {
  // Runtime settings supported by existing Rust commands
  const [difficulty, setDifficulty] = useState<DifficultyPreset>(
    world?.snapshot.difficulty ?? 'hazard',
  );
  const [xpMultiplier, setXpMultiplier] = useState<string>(
    world ? String(world.global_xp_multiplier) : '1.0',
  );
  const [validationError, setValidationError] = useState<string | null>(null);

  // Action feedback
  const [busy, setBusy] = useState(false);
  const [cmdOutput, setCmdOutput] = useState<{
    command: string;
    ok: boolean;
    lines: string[];
  } | null>(null);
  const [statusMessage, setStatusMessage] = useState<string | null>(null);
  const [confirmRestartOpen, setConfirmRestartOpen] = useState(false);
  const [demoResult, setDemoResult] = useState<DemoRunResponse | null>(null);

  // Permission evaluator state
  const [evalUser, setEvalUser] = useState('');
  const [evalPerm, setEvalPerm] = useState('mod.inspect');
  const [evalServerId, setEvalServerId] = useState('');
  const [evalResult, setEvalResult] = useState<RankEvaluationResponse | null>(null);
  const [evalError, setEvalError] = useState<string | null>(null);

  useEffect(() => {
    if (world?.snapshot.difficulty) {
      setDifficulty(world.snapshot.difficulty);
    }
    if (world?.global_xp_multiplier !== undefined) {
      setXpMultiplier(String(world.global_xp_multiplier));
    }
  }, [world?.snapshot.difficulty, world?.global_xp_multiplier]);

  async function runCmd(command: string) {
    setBusy(true);
    setStatusMessage(null);
    try {
      const res = await dispatchServerCommand(token, command);
      setCmdOutput({
        command,
        ok: res.ok,
        lines: res.lines.length ? res.lines : ['(no output)'],
      });
      await onRefresh();
    } catch (err) {
      setCmdOutput({
        command,
        ok: false,
        lines: [err instanceof Error ? err.message : 'Command failed'],
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleSaveDifficulty() {
    setValidationError(null);
    await runCmd(`/difficulty ${difficulty}`);
  }

  async function handleSaveXpMult(e: React.FormEvent) {
    e.preventDefault();
    setValidationError(null);
    const num = Number(xpMultiplier);
    if (!Number.isFinite(num) || num <= 0 || num > 20) {
      setValidationError('XP multiplier must be a number between 0.01 and 20.');
      return;
    }
    await runCmd(`/xp multiplier ${num}`);
  }

  async function handleRestartConfirmed() {
    setConfirmRestartOpen(false);
    setBusy(true);
    setCmdOutput(null);
    try {
      const res = await restartRustProcess(token);
      setStatusMessage(res.message);
      window.setTimeout(() => {
        void onRefresh();
      }, 3500);
    } catch (err) {
      setCmdOutput({
        command: 'restart-rust',
        ok: false,
        lines: [err instanceof Error ? err.message : 'Failed to restart Rust process'],
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleRunDemo() {
    setBusy(true);
    setStatusMessage(null);
    try {
      const res = await runHeadlessDemo(token);
      setDemoResult(res);
    } catch (err) {
      setCmdOutput({
        command: 'run-demo',
        ok: false,
        lines: [err instanceof Error ? err.message : 'Failed to execute headless demo'],
      });
    } finally {
      setBusy(false);
    }
  }

  async function handleEvaluate(e: React.FormEvent) {
    e.preventDefault();
    setEvalError(null);
    setEvalResult(null);
    if (!evalUser.trim() || !evalPerm.trim()) {
      setEvalError('Enter both a username and a permission node.');
      return;
    }
    try {
      const res = await evaluateRankPermission(token, {
        username: evalUser.trim(),
        permission_node: evalPerm.trim(),
        server_id: evalServerId.trim() || undefined,
      });
      setEvalResult(res);
    } catch (err) {
      setEvalError(err instanceof Error ? err.message : 'Permission check failed.');
    }
  }

  const readOnlyRows: [string, string][] = [
    ['Server ID', world?.server_id || '—'],
    ['Display Name', world?.display_name || '—'],
    ['Region / Mode', world ? `${world.region} / ${world.mode}` : '—'],
    ['Map', world?.map_name || '—'],
    ['Tick Rate', world ? `${world.tick_rate_hz} Hz` : '—'],
    ['Max Players', world ? String(world.max_players) : '—'],
    ['HTTP Bind', platformStatus?.http_bind || '127.0.0.1:8090'],
    ['QUIC Bind', platformStatus?.quic_bind || '127.0.0.1:9000'],
    ['Admin Config', platformStatus?.admin_config_path || 'config/admin.toml'],
    ['Rust Binary', platformStatus?.rust_binary || '—'],
  ];

  const dbConnected = overview !== null && !adminError;

  return (
    <div className="flex flex-col gap-5 max-w-5xl">
      {statusMessage && (
        <Notice tone="ok" onDismiss={() => setStatusMessage(null)}>
          {statusMessage}
        </Notice>
      )}

      {cmdOutput && (
        <Notice
          tone={cmdOutput.ok ? 'info' : 'error'}
          title={`${cmdOutput.ok ? 'Command completed' : 'Command failed'}: ${cmdOutput.command}`}
          onDismiss={() => setCmdOutput(null)}
        >
          <pre className="font-mono text-[11px] leading-5 whitespace-pre-wrap max-h-44 overflow-auto mt-1">
            {cmdOutput.lines.join('\n')}
          </pre>
        </Notice>
      )}

      {/* 1. Server Configuration */}
      <section className="border border-[#24242b] bg-[#121216]">
        <div className="px-4 py-3 border-b border-[#24242b] flex flex-wrap items-center justify-between gap-2">
          <div>
            <h2 className="text-[13px] font-semibold text-zinc-100">Server Configuration</h2>
            <p className="text-[11.5px] text-zinc-500 mt-0.5">
              Runtime values update immediately via Rust admin commands. Network and binary settings require editing config files and restarting.
            </p>
          </div>
          <div className="flex items-center gap-2">
            <button
              type="button"
              disabled={busy}
              onClick={() => void handleRunDemo()}
              className="px-3 py-1.5 border border-[#2f2f39] bg-[#18181e] hover:border-zinc-500 text-[12px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
            >
              Run Demo
            </button>
            <button
              type="button"
              disabled={busy}
              onClick={() => setConfirmRestartOpen(true)}
              className="px-3 py-1.5 bg-red-800 hover:bg-red-700 text-[12px] text-white font-medium rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
            >
              Restart Rust
            </button>
          </div>
        </div>

        <div className="p-4 flex flex-col gap-4">
          {/* Runtime editable fields */}
          <div className="grid grid-cols-1 md:grid-cols-2 gap-4">
            <div className="border border-[#222229] bg-[#0e0e12] p-3 flex flex-col gap-2">
              <div className="text-[11.5px] font-medium text-zinc-200">
                Difficulty Preset <span className="text-zinc-500 font-normal">(live)</span>
              </div>
              <div className="flex gap-2">
                <select
                  value={difficulty}
                  onChange={(e) => setDifficulty(e.target.value as DifficultyPreset)}
                  className="flex-1 bg-[#121216] border border-[#2c2c35] px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px]"
                >
                  {DIFFICULTIES.map((preset) => (
                    <option key={preset} value={preset}>
                      {preset}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  disabled={busy}
                  onClick={() => void handleSaveDifficulty()}
                  className="px-3 py-1.5 bg-red-700 hover:bg-red-600 text-white text-[12px] font-medium rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
                >
                  Apply
                </button>
              </div>
            </div>

            <form
              onSubmit={(e) => void handleSaveXpMult(e)}
              className="border border-[#222229] bg-[#0e0e12] p-3 flex flex-col gap-2"
            >
              <div className="text-[11.5px] font-medium text-zinc-200">
                Global XP Multiplier <span className="text-zinc-500 font-normal">(live, 0.01–20)</span>
              </div>
              <div className="flex gap-2">
                <input
                  type="number"
                  step="0.1"
                  min="0.01"
                  max="20"
                  value={xpMultiplier}
                  onChange={(e) => setXpMultiplier(e.target.value)}
                  className="flex-1 bg-[#121216] border border-[#2c2c35] px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px]"
                />
                <button
                  type="submit"
                  disabled={busy}
                  className="px-3 py-1.5 bg-red-700 hover:bg-red-600 text-white text-[12px] font-medium rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
                >
                  Apply
                </button>
              </div>
              {validationError && (
                <div className="text-[11px] text-red-400">{validationError}</div>
              )}
            </form>
          </div>

          {/* Read-only static config */}
          <div>
            <div className="text-[11px] text-zinc-500 mb-2">
              Static configuration (read-only — edit <span className="font-mono text-zinc-400">config/server.toml</span> / <span className="font-mono text-zinc-400">config/admin.toml</span> and restart to change)
            </div>
            <div className="grid grid-cols-1 md:grid-cols-2 border border-[#222229] divide-y divide-[#1d1d23] md:divide-y-0">
              {readOnlyRows.map(([label, val], idx) => (
                <div
                  key={label}
                  className={`px-3 py-1.5 flex items-center justify-between gap-4 text-[12px] bg-[#0e0e12] ${
                    idx >= 2 ? 'md:border-t md:border-[#1d1d23]' : ''
                  } ${idx % 2 === 1 ? 'md:border-l md:border-[#1d1d23]' : ''}`}
                >
                  <span className="text-zinc-500 shrink-0">{label}</span>
                  <span className="font-mono text-[11.5px] text-zinc-200 text-right truncate">
                    {val}
                  </span>
                </div>
              ))}
            </div>
          </div>

          {demoResult && (
            <div className="border border-[#26262e] bg-[#0a0a0c]">
              <div className="px-3 py-2 border-b border-[#222229] flex items-center justify-between text-[11.5px]">
                <span className={demoResult.ok ? 'text-zinc-200' : 'text-red-400'}>
                  Headless Demo Output — Exit code {demoResult.exit_code}
                </span>
                <button
                  type="button"
                  onClick={() => setDemoResult(null)}
                  className="text-zinc-500 hover:text-zinc-200 cursor-pointer"
                >
                  Close
                </button>
              </div>
              <pre className="p-3 font-mono text-[11px] leading-5 text-zinc-300 max-h-60 overflow-auto whitespace-pre-wrap">
                {demoResult.output || '(no output)'}
              </pre>
            </div>
          )}
        </div>
      </section>

      {/* 2. Database & Storage */}
      <section className="border border-[#24242b] bg-[#121216]">
        <div className="px-4 py-3 border-b border-[#24242b]">
          <h2 className="text-[13px] font-semibold text-zinc-100">Database & Storage</h2>
          <p className="text-[11.5px] text-zinc-500 mt-0.5">
            Connection health, local log storage, registered server instances, and safe maintenance commands.
          </p>
        </div>

        <div className="p-4 flex flex-col gap-4">
          <div className="grid grid-cols-2 md:grid-cols-4 border border-[#222229] bg-[#0e0e12] divide-y md:divide-y-0 md:divide-x divide-[#222229]">
            <div className="px-3 py-2">
              <div className="text-[10.5px] text-zinc-500">Overview API / DB</div>
              <div className={`text-[12.5px] font-medium mt-0.5 ${dbConnected ? 'text-emerald-400' : 'text-red-400'}`}>
                {dbConnected ? 'Connected' : 'Unavailable'}
              </div>
            </div>
            <div className="px-3 py-2">
              <div className="text-[10.5px] text-zinc-500">Backup Status</div>
              <div className="text-[12px] text-zinc-400 mt-0.5">Not exposed by API</div>
            </div>
            <div className="px-3 py-2">
              <div className="text-[10.5px] text-zinc-500">HTTP Log File</div>
              <div className="text-[12.5px] font-mono tabular-nums text-zinc-200 mt-0.5">
                {fmtBytes(platformStatus?.http_log_size_bytes)}
              </div>
            </div>
            <div className="px-3 py-2">
              <div className="text-[10.5px] text-zinc-500">Rust Log File</div>
              <div className="text-[12.5px] font-mono tabular-nums text-zinc-200 mt-0.5">
                {fmtBytes(platformStatus?.rust_log_size_bytes)}
              </div>
            </div>
          </div>

          <div className="text-[11.5px] text-zinc-400">
            Log directory: <span className="font-mono text-zinc-200">{platformStatus?.log_dir || 'data/logs'}</span>
          </div>

          {/* Registered server instances */}
          <div className="border border-[#222229] overflow-x-auto">
            <table className="w-full text-left border-collapse text-[12px]">
              <thead className="bg-[#0e0e12] border-b border-[#222229] text-[10.5px] text-zinc-500">
                <tr>
                  <th className="px-3 py-2 font-medium">Server ID</th>
                  <th className="px-3 py-2 font-medium">Name</th>
                  <th className="px-3 py-2 font-medium">Region / Mode</th>
                  <th className="px-3 py-2 font-medium">Map</th>
                  <th className="px-3 py-2 font-medium text-right">Players</th>
                  <th className="px-3 py-2 font-medium">Status</th>
                  <th className="px-3 py-2 font-medium">Heartbeat (UTC)</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[#1d1d23]">
                {!overview?.servers?.length ? (
                  <tr>
                    <td colSpan={7} className="px-3 py-5 text-center text-zinc-500">
                      No server instances registered.
                    </td>
                  </tr>
                ) : (
                  overview.servers.map((srv) => (
                    <tr key={srv.server_id} className="bg-[#0e0e12]/40">
                      <td className="px-3 py-2 font-mono text-[11.5px] text-zinc-100">{srv.server_id}</td>
                      <td className="px-3 py-2 text-zinc-300">{srv.display_name}</td>
                      <td className="px-3 py-2 text-zinc-400">
                        {srv.region} / {srv.mode}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11.5px] text-zinc-400">{srv.map_name}</td>
                      <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-200">
                        {srv.current_players}/{srv.max_players}
                      </td>
                      <td className="px-3 py-2 text-zinc-300">{srv.status}</td>
                      <td className="px-3 py-2 font-mono text-[11px] tabular-nums text-zinc-500 whitespace-nowrap">
                        {fmtDate(srv.last_heartbeat_at)}
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </div>

          <div className="flex flex-wrap items-center gap-2">
            {['/server info', '/server reload', '/rank diagnose', '/rank sweep'].map((cmd) => (
              <button
                key={cmd}
                type="button"
                disabled={busy}
                onClick={() => void runCmd(cmd)}
                className="px-2.5 py-1.5 border border-[#2c2c35] bg-[#16161c] hover:border-red-600 text-[11.5px] font-mono text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
              >
                {cmd}
              </button>
            ))}
          </div>
        </div>
      </section>

      {/* 3. Administration & Access Diagnostics */}
      <section className="border border-[#24242b] bg-[#121216]">
        <div className="px-4 py-3 border-b border-[#24242b]">
          <h2 className="text-[13px] font-semibold text-zinc-100">Administration</h2>
          <p className="text-[11.5px] text-zinc-500 mt-0.5">
            Current operator session details and live permission evaluation against the Rust rank engine.
          </p>
        </div>

        <div className="p-4 flex flex-col gap-4">
          <div className="grid grid-cols-1 md:grid-cols-3 border border-[#222229] bg-[#0e0e12] divide-y md:divide-y-0 md:divide-x divide-[#222229] text-[12px]">
            <div className="px-3 py-2.5">
              <div className="text-[10.5px] text-zinc-500">Operator</div>
              <div className="text-zinc-100 font-medium mt-0.5">{operator?.card.username || '—'}</div>
              <div className="font-mono text-[10.5px] text-zinc-500 mt-0.5 truncate">
                {operator?.card.account_id || '—'}
              </div>
            </div>
            <div className="px-3 py-2.5">
              <div className="text-[10.5px] text-zinc-500">Staff Priority</div>
              <div className="font-mono text-zinc-200 mt-0.5">
                {operator?.staff_priority !== null && operator?.staff_priority !== undefined
                  ? `Priority ${operator.staff_priority}`
                  : '—'}
              </div>
              <div className="text-[10.5px] text-zinc-500 mt-0.5 truncate">
                {operator?.card.identity.staff_roles.map((r) => r.rank_id).join(', ') || 'No staff roles listed'}
              </div>
            </div>
            <div className="px-3 py-2.5">
              <div className="text-[10.5px] text-zinc-500">Session Security</div>
              <div className="text-zinc-200 mt-0.5">In-memory Bearer token</div>
              <div className="text-[10.5px] text-zinc-500 mt-0.5">Cleared on reload or sign out</div>
            </div>
          </div>

          <div className="flex flex-col gap-2.5">
            <div className="text-[11.5px] font-medium text-zinc-200">Permission Evaluator</div>
            <form onSubmit={(e) => void handleEvaluate(e)} className="grid grid-cols-1 sm:grid-cols-12 gap-2">
              <input
                type="text"
                value={evalUser}
                onChange={(e) => setEvalUser(e.target.value)}
                placeholder="username"
                className="sm:col-span-3 bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
              />
              <input
                type="text"
                value={evalPerm}
                onChange={(e) => setEvalPerm(e.target.value)}
                placeholder="permission.node"
                className="sm:col-span-4 bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px]"
              />
              <input
                type="text"
                value={evalServerId}
                onChange={(e) => setEvalServerId(e.target.value)}
                placeholder="server_id (optional)"
                className="sm:col-span-3 bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px]"
              />
              <button
                type="submit"
                className="sm:col-span-2 px-3 py-1.5 bg-red-700 hover:bg-red-600 text-white text-[12px] font-medium rounded-[2px] cursor-pointer whitespace-nowrap"
              >
                Evaluate
              </button>
            </form>

            {evalError && <Notice tone="error">{evalError}</Notice>}

            {evalResult && (
              <div className="border border-[#26262e] bg-[#0e0e12] px-3 py-2.5 font-mono text-[11.5px] flex flex-col gap-1">
                <div>
                  <span className="text-zinc-500">USER:</span>{' '}
                  <span className="text-zinc-100">{evalResult.username}</span>{' '}
                  <span className="text-zinc-600">|</span>{' '}
                  <span className="text-zinc-500">SERVER:</span>{' '}
                  <span className="text-zinc-200">{evalResult.server_id}</span>{' '}
                  <span className="text-zinc-600">|</span>{' '}
                  <span className="text-zinc-500">NODE:</span>{' '}
                  <span className="text-zinc-200">{evalResult.permission_node}</span>
                </div>
                <div>
                  <span className="text-zinc-500">ALLOWED:</span>{' '}
                  <span className={evalResult.allowed ? 'text-emerald-400 font-semibold' : 'text-red-400 font-semibold'}>
                    {evalResult.allowed ? 'YES' : 'NO'}
                  </span>{' '}
                  <span className="text-zinc-600">|</span>{' '}
                  <span className="text-zinc-500">STAFF RESTRICTED:</span>{' '}
                  <span className="text-zinc-200">{evalResult.staff_restricted ? 'YES' : 'NO'}</span>
                </div>
                <div>
                  <span className="text-zinc-500">ACTIVE RANKS:</span>{' '}
                  <span className="text-zinc-300">
                    {evalResult.active_ranks.length ? evalResult.active_ranks.join(', ') : '(none)'}
                  </span>
                </div>
              </div>
            )}
          </div>
        </div>
      </section>

      <ConfirmDialog
        open={confirmRestartOpen}
        busy={busy}
        title="Restart Rust Server Process"
        description="Sends SIGTERM to the supervised Rust server and restarts it automatically. Active player connections will be dropped temporarily."
        confirmLabel="Confirm Restart"
        destructive
        onCancel={() => setConfirmRestartOpen(false)}
        onConfirm={() => void handleRestartConfirmed()}
      />
    </div>
  );
}
