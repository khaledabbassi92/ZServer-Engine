import React, { useMemo, useState } from 'react';
import { dispatchServerCommand, evaluateRankPermission } from '../api/client';
import type {
  AdminOverviewResponse,
  AdminPlayerRow,
  RankEvaluationResponse,
} from '../types/aegis';

interface DatabaseViewProps {
  token: string;
  overview: AdminOverviewResponse | null;
  error: string | null;
  autoRefresh: boolean;
  onToggleAutoRefresh: () => void;
  onFetchNow: () => Promise<void>;
}

const ALL_RANKS = [
  'OVERSEER',
  'SITE-DIRECTOR',
  'SECTOR-WARDEN',
  'WATCH-OFFICER',
  'VANGUARD-CLASSIFIED',
  'CONTAGION-SPECIALIST',
  'SECTOR-ZERO-SURVIVOR',
  'BLACKWATCH-APEX',
  'HAZMAT-VETERAN',
  'FIELD-OPERATIVE',
  'RECON-ASSET',
  'OMEGA-SPONSOR',
  'BLACKSITE-UNDERWRITER',
  'BIO-PATRON',
];

const STAFF_RANK_SET = new Set(['OVERSEER', 'SITE-DIRECTOR', 'SECTOR-WARDEN', 'WATCH-OFFICER']);
const DIFFICULTIES = ['containment', 'hazard', 'protocol_zero', 'extinction'] as const;

function fmtDate(iso?: string | null): string {
  if (!iso) return '-';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toISOString().replace('T', ' ').slice(0, 19);
}

function activeRanksOf(player: AdminPlayerRow) {
  const now = Date.now();
  return player.assignments.filter(
    (a) => !a.revoked_at && (!a.expires_at || new Date(a.expires_at).getTime() > now),
  );
}

function activePunishmentsOf(player: AdminPlayerRow) {
  const now = Date.now();
  return player.punishments.filter(
    (p) => !p.lifted_at && (!p.expires_at || new Date(p.expires_at).getTime() > now),
  );
}

function sanitizeArg(raw: string): string {
  return raw.replace(/[\r\n]+/g, ' ').trim();
}

export function DatabaseView({
  token,
  overview,
  error,
  autoRefresh,
  onToggleAutoRefresh,
  onFetchNow,
}: DatabaseViewProps) {
  const [section, setSection] = useState<'players' | 'audits' | 'servers' | 'lookup'>('players');
  const [query, setQuery] = useState('');
  const [auditFilter, setAuditFilter] = useState<'all' | 'ok' | 'fail'>('all');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [fetching, setFetching] = useState(false);

  // Action feedback banner
  const [cmdBusy, setCmdBusy] = useState(false);
  const [actionBanner, setActionBanner] = useState<{
    command: string;
    ok: boolean;
    dryRun: boolean;
    lines: string[];
  } | null>(null);

  // Player rank grant state
  const [rankId, setRankId] = useState('WATCH-OFFICER');
  const [rankDuration, setRankDuration] = useState('perm');
  const [rankScope, setRankScope] = useState('global');
  const [rankReason, setRankReason] = useState('Admin panel grant');

  // Player XP / level state
  const [xpAmount, setXpAmount] = useState('250');
  const [targetLevel, setTargetLevel] = useState('5');

  // Player moderation state
  const [modAction, setModAction] = useState<'warn' | 'mute' | 'kick' | 'tempban' | 'ban'>('warn');
  const [modDuration, setModDuration] = useState('1h');
  const [modReason, setModReason] = useState('');
  const [confirmBan, setConfirmBan] = useState(false);

  // Server maintenance state
  const [difficulty, setDifficulty] = useState<(typeof DIFFICULTIES)[number]>('hazard');
  const [xpMult, setXpMult] = useState('1.0');

  // Permission lookup state
  const [lookupUser, setLookupUser] = useState('');
  const [lookupPerm, setLookupPerm] = useState('mod.inspect');
  const [lookupResult, setLookupResult] = useState<RankEvaluationResponse | null>(null);
  const [lookupError, setLookupError] = useState<string | null>(null);

  const summary = useMemo(() => {
    const players = overview?.players ?? [];
    const staffCount = players.filter((p) =>
      activeRanksOf(p).some((r) => STAFF_RANK_SET.has(r.rank_id)),
    ).length;
    const activePunishments = players.reduce((acc, p) => acc + activePunishmentsOf(p).length, 0);
    return {
      players: players.length,
      staff: staffCount,
      punishments: activePunishments,
      audits: overview?.command_audits.length ?? 0,
      servers: overview?.servers.length ?? 0,
    };
  }, [overview]);

  const filteredPlayers = useMemo(() => {
    const list = overview?.players ?? [];
    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (p) =>
        p.card.username.toLowerCase().includes(q) ||
        p.card.display_name.toLowerCase().includes(q) ||
        activeRanksOf(p).some((r) => r.rank_id.toLowerCase().includes(q)),
    );
  }, [overview, query]);

  const filteredAudits = useMemo(() => {
    let list = overview?.command_audits ?? [];
    if (auditFilter === 'ok') list = list.filter((a) => a.succeeded);
    if (auditFilter === 'fail') list = list.filter((a) => !a.succeeded);
    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      (a) =>
        a.actor_label.toLowerCase().includes(q) ||
        a.raw_command.toLowerCase().includes(q) ||
        a.outcome_summary.toLowerCase().includes(q),
    );
  }, [overview, query, auditFilter]);

  const selectedPlayer = useMemo(
    () => (overview?.players ?? []).find((p) => p.card.account_id === selectedId) ?? null,
    [overview, selectedId],
  );

  async function handleFetch() {
    setFetching(true);
    try {
      await onFetchNow();
    } finally {
      setFetching(false);
    }
  }

  async function runAdminCmd(command: string) {
    setCmdBusy(true);
    try {
      const res = await dispatchServerCommand(token, command);
      setActionBanner({
        command,
        ok: res.ok,
        dryRun: res.dry_run,
        lines: res.lines.length ? res.lines : ['(no output)'],
      });
      await onFetchNow();
    } catch (err) {
      setActionBanner({
        command,
        ok: false,
        dryRun: false,
        lines: [err instanceof Error ? err.message : 'Command failed'],
      });
    } finally {
      setCmdBusy(false);
    }
  }

  async function handleGrantRank(e: React.FormEvent, username: string) {
    e.preventDefault();
    const dur = sanitizeArg(rankDuration) || 'perm';
    const scope = sanitizeArg(rankScope) || 'global';
    const reason = sanitizeArg(rankReason);
    const cmd = reason
      ? `/rank grant ${username} ${rankId} ${dur} ${scope} ${reason}`
      : `/rank grant ${username} ${rankId} ${dur} ${scope}`;
    await runAdminCmd(cmd);
  }

  async function handleRevokeRank(username: string, targetRankId: string, scopeServerId: string | null) {
    const scopeArg = scopeServerId ? `scope=${scopeServerId}` : 'scope=global';
    await runAdminCmd(`/rank revoke ${username} ${targetRankId} ${scopeArg} Revoked via admin panel`);
  }

  async function handleModSubmit(e: React.FormEvent, username: string) {
    e.preventDefault();
    const reason = sanitizeArg(modReason) || 'Admin panel action';
    const dur = sanitizeArg(modDuration) || '1h';
    if (modAction === 'ban') {
      if (!confirmBan) {
        setConfirmBan(true);
        return;
      }
      setConfirmBan(false);
      await runAdminCmd(`/ban ${username} ${reason} --confirm`);
      return;
    }
    setConfirmBan(false);
    if (modAction === 'warn') await runAdminCmd(`/warn ${username} ${reason}`);
    if (modAction === 'kick') await runAdminCmd(`/kick ${username} ${reason}`);
    if (modAction === 'mute') await runAdminCmd(`/mute ${username} ${dur} ${reason}`);
    if (modAction === 'tempban') await runAdminCmd(`/tempban ${username} ${dur} ${reason}`);
  }

  async function handleLookup(e: React.FormEvent) {
    e.preventDefault();
    setLookupError(null);
    setLookupResult(null);
    if (!lookupUser.trim() || !lookupPerm.trim()) {
      setLookupError('Enter username and permission node.');
      return;
    }
    try {
      const res = await evaluateRankPermission(token, {
        username: lookupUser.trim(),
        permission_node: lookupPerm.trim(),
      });
      setLookupResult(res);
    } catch (err) {
      setLookupError(err instanceof Error ? err.message : 'Lookup failed');
    }
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 pb-3">
        <div>
          <h2 className="text-2xl font-bold uppercase text-white">Database Admin Panel</h2>
          <p className="text-[11px] text-zinc-500">
            Manage accounts, ranks, progression, punishments, audits, and server controls. All actions are audited by Rust.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={onToggleAutoRefresh}
            className={`px-3 py-1.5 text-xs uppercase border cursor-pointer ${
              autoRefresh
                ? 'border-red-600/70 bg-red-950/30 text-red-300'
                : 'border-zinc-700 bg-[#0b0b0f] text-zinc-400'
            }`}
          >
            Auto 10s: {autoRefresh ? 'ON' : 'OFF'}
          </button>
          <button
            type="button"
            onClick={() => void handleFetch()}
            disabled={fetching}
            className="px-3 py-1.5 text-xs uppercase bg-red-600 hover:bg-red-500 text-white font-semibold cursor-pointer disabled:opacity-50"
          >
            {fetching ? 'Fetching...' : 'Fetch Now'}
          </button>
        </div>
      </div>

      {/* Compact DB summary strip */}
      <div className="grid grid-cols-2 sm:grid-cols-5 border border-zinc-800 bg-[#0b0b0f] divide-x divide-zinc-800 text-xs">
        <div className="px-3 py-2">
          <div className="text-[10px] uppercase text-zinc-500">Accounts</div>
          <div className="text-zinc-100 font-semibold mt-0.5">{summary.players}</div>
        </div>
        <div className="px-3 py-2">
          <div className="text-[10px] uppercase text-zinc-500">Staff</div>
          <div className="text-red-400 font-semibold mt-0.5">{summary.staff}</div>
        </div>
        <div className="px-3 py-2">
          <div className="text-[10px] uppercase text-zinc-500">Active Sanctions</div>
          <div className="text-zinc-100 font-semibold mt-0.5">{summary.punishments}</div>
        </div>
        <div className="px-3 py-2">
          <div className="text-[10px] uppercase text-zinc-500">Audit Rows</div>
          <div className="text-zinc-100 font-semibold mt-0.5">{summary.audits}</div>
        </div>
        <div className="px-3 py-2">
          <div className="text-[10px] uppercase text-zinc-500">Servers</div>
          <div className="text-zinc-100 font-semibold mt-0.5">{summary.servers}</div>
        </div>
      </div>

      {error && (
        <div className="border border-red-700 bg-red-950/40 px-4 py-2.5 text-xs text-red-200">
          {error}
        </div>
      )}

      {actionBanner && (
        <div
          className={`border px-4 py-3 text-xs ${
            actionBanner.ok ? 'border-zinc-700 bg-[#0b0b0f]' : 'border-red-700 bg-red-950/35'
          }`}
        >
          <div className="flex flex-wrap items-center justify-between gap-2 pb-1.5 border-b border-zinc-800/80">
            <div className="flex flex-wrap items-center gap-2">
              <span className={actionBanner.ok ? 'text-zinc-100 font-semibold' : 'text-red-300 font-semibold'}>
                {actionBanner.ok ? 'OK' : 'ERROR'}
              </span>
              <span className="text-red-400">{actionBanner.command}</span>
              {actionBanner.dryRun && (
                <span className="px-1.5 py-0.5 text-[10px] border border-amber-600 text-amber-300">
                  DRY RUN
                </span>
              )}
            </div>
            <button
              type="button"
              onClick={() => setActionBanner(null)}
              className="text-zinc-500 hover:text-zinc-200 cursor-pointer"
            >
              Close
            </button>
          </div>
          <pre className="mt-2 text-[11px] leading-5 text-zinc-300 whitespace-pre-wrap max-h-44 overflow-auto">
            {actionBanner.lines.join('\n')}
          </pre>
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap gap-1">
          {[
            { id: 'players', label: `Players (${summary.players})` },
            { id: 'audits', label: `Audits (${summary.audits})` },
            { id: 'servers', label: `Servers (${summary.servers})` },
            { id: 'lookup', label: 'Permissions' },
          ].map((item) => (
            <button
              key={item.id}
              type="button"
              onClick={() => setSection(item.id as typeof section)}
              className={`px-3 py-1.5 text-xs uppercase border cursor-pointer whitespace-nowrap ${
                section === item.id
                  ? 'bg-red-600 border-red-600 text-white font-semibold'
                  : 'bg-[#0b0b0f] border-zinc-800 text-zinc-400 hover:text-zinc-100'
              }`}
            >
              {item.label}
            </button>
          ))}
        </div>

        {(section === 'players' || section === 'audits') && (
          <div className="flex flex-wrap items-center gap-2">
            {section === 'audits' && (
              <select
                value={auditFilter}
                onChange={(e) => setAuditFilter(e.target.value as 'all' | 'ok' | 'fail')}
                className="bg-[#0b0b0f] border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-200"
              >
                <option value="all">All results</option>
                <option value="ok">Succeeded</option>
                <option value="fail">Failed</option>
              </select>
            )}
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter rows..."
              className="bg-[#0b0b0f] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-1.5 text-xs text-zinc-100 w-56"
            />
          </div>
        )}
      </div>

      {section === 'players' && (
        <div className="flex flex-col gap-4">
          <div className="border border-zinc-800 bg-[#0b0b0f] overflow-x-auto">
            <table className="w-full text-left text-xs border-collapse">
              <thead className="bg-[#050507] border-b border-zinc-800 text-[11px] uppercase text-zinc-500">
                <tr>
                  <th className="px-3 py-2.5">Username</th>
                  <th className="px-3 py-2.5">Display</th>
                  <th className="px-3 py-2.5">Active Ranks</th>
                  <th className="px-3 py-2.5">Lvl / XP / Kills</th>
                  <th className="px-3 py-2.5">Sanctions</th>
                  <th className="px-3 py-2.5">Last Seen</th>
                  <th className="px-3 py-2.5 text-right">Action</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-900">
                {filteredPlayers.length === 0 ? (
                  <tr>
                    <td colSpan={7} className="px-3 py-6 text-center text-zinc-500">
                      No matching player records.
                    </td>
                  </tr>
                ) : (
                  filteredPlayers.map((p) => {
                    const ranks = activeRanksOf(p);
                    const punishments = activePunishmentsOf(p);
                    const selected = p.card.account_id === selectedId;
                    return (
                      <tr
                        key={p.card.account_id}
                        className={selected ? 'bg-red-950/25' : 'hover:bg-zinc-900/50'}
                      >
                        <td className="px-3 py-2 text-zinc-100 font-medium">{p.card.username}</td>
                        <td className="px-3 py-2 text-zinc-300">{p.card.display_name}</td>
                        <td className="px-3 py-2 text-red-400">
                          {ranks.length ? ranks.map((r) => r.rank_id).join(', ') : '-'}
                        </td>
                        <td className="px-3 py-2 text-zinc-300 whitespace-nowrap">
                          L{p.card.progression.stats.level} / {p.card.progression.stats.total_xp} /{' '}
                          {p.card.progression.stats.kills}
                        </td>
                        <td className="px-3 py-2">
                          {punishments.length > 0 ? (
                            <span className="text-red-400">{punishments.length} active</span>
                          ) : (
                            <span className="text-zinc-500">0</span>
                          )}
                        </td>
                        <td className="px-3 py-2 text-zinc-500 whitespace-nowrap">
                          {fmtDate(p.last_seen_at)}
                        </td>
                        <td className="px-3 py-2 text-right">
                          <button
                            type="button"
                            onClick={() => {
                              setConfirmBan(false);
                              setSelectedId(selected ? null : p.card.account_id);
                            }}
                            className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-[11px] uppercase text-zinc-200 cursor-pointer whitespace-nowrap"
                          >
                            {selected ? 'Hide' : 'Manage'}
                          </button>
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>

          {selectedPlayer && (
            <div className="border border-red-900/70 bg-[#0b0b0f] p-4 flex flex-col gap-4 text-xs">
              <div className="flex flex-wrap items-center justify-between gap-2 border-b border-zinc-800 pb-2.5">
                <div>
                  <span className="text-white font-semibold text-sm">
                    {selectedPlayer.card.username}
                  </span>{' '}
                  <span className="text-zinc-500">{selectedPlayer.card.account_id}</span>
                  <div className="text-[11px] text-zinc-500 mt-0.5">
                    Created: {fmtDate(selectedPlayer.created_at)} | Deaths:{' '}
                    {selectedPlayer.card.progression.stats.deaths} | Headshots:{' '}
                    {selectedPlayer.card.progression.stats.headshots} | Waves:{' '}
                    {selectedPlayer.card.progression.stats.waves_survived}
                  </div>
                </div>
                <div className="flex flex-wrap gap-1.5">
                  <button
                    type="button"
                    disabled={cmdBusy}
                    onClick={() => void runAdminCmd(`/rank effective ${selectedPlayer.card.username}`)}
                    className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-[11px] uppercase text-zinc-200 cursor-pointer disabled:opacity-50"
                  >
                    Effective Perms
                  </button>
                  <button
                    type="button"
                    disabled={cmdBusy}
                    onClick={() => void runAdminCmd(`/rank audit ${selectedPlayer.card.username}`)}
                    className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-[11px] uppercase text-zinc-200 cursor-pointer disabled:opacity-50"
                  >
                    Rank Audit
                  </button>
                  <button
                    type="button"
                    disabled={cmdBusy}
                    onClick={() => void runAdminCmd(`/history ${selectedPlayer.card.username}`)}
                    className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-[11px] uppercase text-zinc-200 cursor-pointer disabled:opacity-50"
                  >
                    Mod History
                  </button>
                  <button
                    type="button"
                    onClick={() => setSelectedId(null)}
                    className="px-2.5 py-1 text-zinc-500 hover:text-zinc-200 cursor-pointer"
                  >
                    Close
                  </button>
                </div>
              </div>

              <div className="grid grid-cols-1 lg:grid-cols-2 gap-4">
                {/* Rank management */}
                <div className="border border-zinc-800 bg-[#050507] p-3 flex flex-col gap-3">
                  <div className="text-[11px] uppercase text-red-400">Rank Assignments</div>
                  <div className="divide-y divide-zinc-900 border border-zinc-800 max-h-40 overflow-auto">
                    {selectedPlayer.assignments.length === 0 ? (
                      <div className="px-2.5 py-2 text-zinc-500">None</div>
                    ) : (
                      selectedPlayer.assignments.map((a) => {
                        const isRevoked = Boolean(a.revoked_at);
                        return (
                          <div
                            key={a.assignment_id}
                            className="px-2.5 py-1.5 flex items-center justify-between gap-2"
                          >
                            <div className="min-w-0">
                              <span className={isRevoked ? 'line-through text-zinc-600' : 'text-zinc-200'}>
                                {a.rank_id}
                              </span>{' '}
                              <span className="text-zinc-500 text-[10px]">
                                ({a.scope_server_id || 'global'})
                              </span>
                            </div>
                            {isRevoked ? (
                              <span className="text-zinc-600 text-[10px]">revoked</span>
                            ) : (
                              <button
                                type="button"
                                disabled={cmdBusy}
                                onClick={() =>
                                  void handleRevokeRank(
                                    selectedPlayer.card.username,
                                    a.rank_id,
                                    a.scope_server_id,
                                  )
                                }
                                className="px-2 py-0.5 border border-red-800 hover:bg-red-600 text-[10px] uppercase text-red-300 hover:text-white cursor-pointer disabled:opacity-50"
                              >
                                Revoke
                              </button>
                            )}
                          </div>
                        );
                      })
                    )}
                  </div>

                  <form
                    onSubmit={(e) => void handleGrantRank(e, selectedPlayer.card.username)}
                    className="grid grid-cols-2 gap-2"
                  >
                    <select
                      value={rankId}
                      onChange={(e) => setRankId(e.target.value)}
                      className="bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100"
                    >
                      {ALL_RANKS.map((r) => (
                        <option key={r} value={r}>
                          {r}
                        </option>
                      ))}
                    </select>
                    <input
                      type="text"
                      value={rankDuration}
                      onChange={(e) => setRankDuration(e.target.value)}
                      placeholder="perm / 7d / 1h"
                      className="bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100"
                    />
                    <input
                      type="text"
                      value={rankScope}
                      onChange={(e) => setRankScope(e.target.value)}
                      placeholder="global or server-id"
                      className="bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100"
                    />
                    <input
                      type="text"
                      value={rankReason}
                      onChange={(e) => setRankReason(e.target.value)}
                      placeholder="Reason"
                      className="bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100"
                    />
                    <button
                      type="submit"
                      disabled={cmdBusy}
                      className="col-span-2 py-1.5 bg-red-600 hover:bg-red-500 text-white text-xs uppercase font-semibold cursor-pointer disabled:opacity-50"
                    >
                      Grant Rank
                    </button>
                  </form>
                </div>

                {/* Moderation & Progression */}
                <div className="flex flex-col gap-3">
                  <div className="border border-zinc-800 bg-[#050507] p-3 flex flex-col gap-2.5">
                    <div className="text-[11px] uppercase text-red-400">Moderation Actions</div>
                    <form
                      onSubmit={(e) => void handleModSubmit(e, selectedPlayer.card.username)}
                      className="grid grid-cols-2 gap-2"
                    >
                      <select
                        value={modAction}
                        onChange={(e) => {
                          setConfirmBan(false);
                          setModAction(e.target.value as typeof modAction);
                        }}
                        className="bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100"
                      >
                        <option value="warn">warn</option>
                        <option value="mute">mute</option>
                        <option value="kick">kick</option>
                        <option value="tempban">tempban</option>
                        <option value="ban">ban (permanent)</option>
                      </select>
                      <input
                        type="text"
                        value={modDuration}
                        onChange={(e) => setModDuration(e.target.value)}
                        disabled={modAction !== 'mute' && modAction !== 'tempban'}
                        placeholder="Duration (1h, 1d)"
                        className="bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100 disabled:opacity-40"
                      />
                      <input
                        type="text"
                        value={modReason}
                        onChange={(e) => setModReason(e.target.value)}
                        placeholder="Reason"
                        className="col-span-2 bg-[#0b0b0f] border border-zinc-800 px-2 py-1.5 text-xs text-zinc-100"
                      />
                      <button
                        type="submit"
                        disabled={cmdBusy}
                        className="col-span-2 py-1.5 bg-red-600 hover:bg-red-500 text-white text-xs uppercase font-semibold cursor-pointer disabled:opacity-50"
                      >
                        {modAction === 'ban' && confirmBan
                          ? `Confirm Permanent Ban on ${selectedPlayer.card.username}`
                          : `Execute ${modAction}`}
                      </button>
                    </form>
                    <div className="flex gap-2">
                      <button
                        type="button"
                        disabled={cmdBusy}
                        onClick={() =>
                          void runAdminCmd(`/unmute ${selectedPlayer.card.username} Unmuted via admin panel`)
                        }
                        className="flex-1 py-1 border border-zinc-700 hover:border-zinc-500 text-[11px] uppercase text-zinc-200 cursor-pointer disabled:opacity-50"
                      >
                        Unmute
                      </button>
                      <button
                        type="button"
                        disabled={cmdBusy}
                        onClick={() =>
                          void runAdminCmd(`/unban ${selectedPlayer.card.username} Unbanned via admin panel`)
                        }
                        className="flex-1 py-1 border border-zinc-700 hover:border-zinc-500 text-[11px] uppercase text-zinc-200 cursor-pointer disabled:opacity-50"
                      >
                        Unban
                      </button>
                    </div>
                  </div>

                  <div className="border border-zinc-800 bg-[#050507] p-3 flex flex-col gap-2">
                    <div className="text-[11px] uppercase text-red-400">Progression Control</div>
                    <div className="grid grid-cols-2 gap-2">
                      <div className="flex gap-1">
                        <input
                          type="number"
                          value={xpAmount}
                          onChange={(e) => setXpAmount(e.target.value)}
                          className="w-full min-w-0 bg-[#0b0b0f] border border-zinc-800 px-2 py-1 text-xs text-zinc-100"
                        />
                        <button
                          type="button"
                          disabled={cmdBusy}
                          onClick={() =>
                            void runAdminCmd(`/xp grant ${selectedPlayer.card.username} ${Number(xpAmount) || 0}`)
                          }
                          className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-[10px] uppercase text-zinc-200 shrink-0 cursor-pointer"
                        >
                          +XP
                        </button>
                      </div>
                      <div className="flex gap-1">
                        <input
                          type="number"
                          min={1}
                          value={targetLevel}
                          onChange={(e) => setTargetLevel(e.target.value)}
                          className="w-full min-w-0 bg-[#0b0b0f] border border-zinc-800 px-2 py-1 text-xs text-zinc-100"
                        />
                        <button
                          type="button"
                          disabled={cmdBusy}
                          onClick={() =>
                            void runAdminCmd(`/xp setlevel ${selectedPlayer.card.username} ${Math.max(1, Number(targetLevel) || 1)}`)
                          }
                          className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-[10px] uppercase text-zinc-200 shrink-0 cursor-pointer"
                        >
                          Set Lvl
                        </button>
                      </div>
                    </div>
                  </div>
                </div>
              </div>

              <div>
                <div className="text-[11px] uppercase text-red-400 mb-1.5">
                  Punishment Records ({selectedPlayer.punishments.length})
                </div>
                {selectedPlayer.punishments.length === 0 ? (
                  <div className="text-zinc-500">None</div>
                ) : (
                  <div className="divide-y divide-zinc-900 border border-zinc-800 max-h-36 overflow-auto">
                    {selectedPlayer.punishments.map((pu) => (
                      <div key={pu.id} className="px-3 py-1.5 flex flex-wrap justify-between gap-2">
                        <div>
                          <span className={pu.lifted_at ? 'line-through text-zinc-600' : 'text-red-400'}>
                            {pu.punishment_type}
                          </span>{' '}
                          <span className="text-zinc-400">{pu.reason}</span>
                        </div>
                        <span className="text-zinc-500 text-[11px]">
                          {pu.lifted_at ? 'lifted' : fmtDate(pu.created_at)}
                        </span>
                      </div>
                    ))}
                  </div>
                )}
              </div>
            </div>
          )}
        </div>
      )}

      {section === 'audits' && (
        <div className="border border-zinc-800 bg-[#0b0b0f] overflow-x-auto">
          <table className="w-full text-left text-xs border-collapse">
            <thead className="bg-[#050507] border-b border-zinc-800 text-[11px] uppercase text-zinc-500">
              <tr>
                <th className="px-3 py-2.5">Time (UTC)</th>
                <th className="px-3 py-2.5">Actor</th>
                <th className="px-3 py-2.5">Command</th>
                <th className="px-3 py-2.5">Result</th>
                <th className="px-3 py-2.5">Summary</th>
              </tr>
            </thead>
            <tbody className="divide-y divide-zinc-900">
              {filteredAudits.length === 0 ? (
                <tr>
                  <td colSpan={5} className="px-3 py-6 text-center text-zinc-500">
                    No matching command audit rows.
                  </td>
                </tr>
              ) : (
                filteredAudits.map((a) => (
                  <tr key={a.id} className="hover:bg-zinc-900/50">
                    <td className="px-3 py-2 text-zinc-500 whitespace-nowrap">{fmtDate(a.created_at)}</td>
                    <td className="px-3 py-2 text-zinc-200">{a.actor_label}</td>
                    <td className="px-3 py-2 text-red-300">{a.raw_command}</td>
                    <td className="px-3 py-2">
                      <span className={a.succeeded ? 'text-zinc-200' : 'text-red-400'}>
                        {a.succeeded ? 'OK' : 'FAIL'}
                      </span>
                    </td>
                    <td className="px-3 py-2 text-zinc-400">{a.outcome_summary}</td>
                  </tr>
                ))
              )}
            </tbody>
          </table>
        </div>
      )}

      {section === 'servers' && (
        <div className="flex flex-col gap-4">
          <div className="border border-zinc-800 bg-[#0b0b0f] overflow-x-auto">
            <table className="w-full text-left text-xs border-collapse">
              <thead className="bg-[#050507] border-b border-zinc-800 text-[11px] uppercase text-zinc-500">
                <tr>
                  <th className="px-3 py-2.5">Server ID</th>
                  <th className="px-3 py-2.5">Name</th>
                  <th className="px-3 py-2.5">Region / Mode</th>
                  <th className="px-3 py-2.5">Map</th>
                  <th className="px-3 py-2.5">Players</th>
                  <th className="px-3 py-2.5">Status</th>
                  <th className="px-3 py-2.5">Heartbeat (UTC)</th>
                </tr>
              </thead>
              <tbody className="divide-y divide-zinc-900">
                {!overview?.servers?.length ? (
                  <tr>
                    <td colSpan={7} className="px-3 py-6 text-center text-zinc-500">
                      No server instances registered.
                    </td>
                  </tr>
                ) : (
                  overview.servers.map((s) => (
                    <tr key={s.server_id} className="hover:bg-zinc-900/50">
                      <td className="px-3 py-2 text-zinc-100">{s.server_id}</td>
                      <td className="px-3 py-2 text-zinc-300">{s.display_name}</td>
                      <td className="px-3 py-2 text-zinc-400">
                        {s.region} / {s.mode}
                      </td>
                      <td className="px-3 py-2 text-zinc-400">{s.map_name}</td>
                      <td className="px-3 py-2 text-zinc-200">
                        {s.current_players}/{s.max_players}
                      </td>
                      <td className="px-3 py-2 text-red-400">{s.status}</td>
                      <td className="px-3 py-2 text-zinc-500 whitespace-nowrap">
                        {fmtDate(s.last_heartbeat_at)}
                      </td>
                    </tr>
                  ))
                )}
              </tbody>
            </table>
          </div>

          <div className="border border-zinc-800 bg-[#0b0b0f] p-4 flex flex-col gap-3 text-xs">
            <div className="text-[11px] uppercase text-red-400">Database &amp; Server Maintenance</div>
            <div className="flex flex-wrap gap-2">
              {['/server info', '/server reload', '/rank diagnose', '/rank sweep', '/wave start'].map((cmd) => (
                <button
                  key={cmd}
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => void runAdminCmd(cmd)}
                  className="px-3 py-1.5 border border-zinc-700 bg-[#050507] hover:border-red-500 text-zinc-200 cursor-pointer disabled:opacity-50"
                >
                  {cmd}
                </button>
              ))}
            </div>

            <div className="grid grid-cols-1 sm:grid-cols-2 gap-3 pt-2 border-t border-zinc-900">
              <div className="flex gap-2">
                <select
                  value={difficulty}
                  onChange={(e) => setDifficulty(e.target.value as (typeof DIFFICULTIES)[number])}
                  className="flex-1 bg-[#050507] border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-100"
                >
                  {DIFFICULTIES.map((d) => (
                    <option key={d} value={d}>
                      {d}
                    </option>
                  ))}
                </select>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => void runAdminCmd(`/difficulty ${difficulty}`)}
                  className="px-3 py-1.5 bg-red-600 hover:bg-red-500 text-white uppercase font-semibold cursor-pointer disabled:opacity-50"
                >
                  Set Diff
                </button>
              </div>
              <div className="flex gap-2">
                <input
                  type="text"
                  value={xpMult}
                  onChange={(e) => setXpMult(e.target.value)}
                  placeholder="1.0"
                  className="flex-1 bg-[#050507] border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-100"
                />
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => void runAdminCmd(`/xp multiplier ${sanitizeArg(xpMult) || '1.0'}`)}
                  className="px-3 py-1.5 bg-red-600 hover:bg-red-500 text-white uppercase font-semibold cursor-pointer disabled:opacity-50"
                >
                  Set XP Mult
                </button>
              </div>
            </div>
          </div>
        </div>
      )}

      {section === 'lookup' && (
        <div className="border border-zinc-800 bg-[#0b0b0f] p-4 flex flex-col gap-4 max-w-2xl">
          <form onSubmit={(e) => void handleLookup(e)} className="grid grid-cols-1 sm:grid-cols-3 gap-3">
            <input
              type="text"
              value={lookupUser}
              onChange={(e) => setLookupUser(e.target.value)}
              placeholder="username"
              className="bg-[#050507] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-2 text-xs text-zinc-100"
            />
            <input
              type="text"
              value={lookupPerm}
              onChange={(e) => setLookupPerm(e.target.value)}
              placeholder="permission.node"
              className="bg-[#050507] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-2 text-xs text-zinc-100"
            />
            <button
              type="submit"
              className="px-4 py-2 bg-red-600 hover:bg-red-500 text-white text-xs uppercase font-semibold cursor-pointer"
            >
              Evaluate
            </button>
          </form>

          {lookupError && (
            <div className="border border-red-700 bg-red-950/40 px-3 py-2 text-xs text-red-200">
              {lookupError}
            </div>
          )}

          {lookupResult && (
            <div className="border border-zinc-800 bg-[#050507] p-3 text-xs flex flex-col gap-1.5">
              <div>
                USER: <span className="text-white">{lookupResult.username}</span> | NODE:{' '}
                <span className="text-red-300">{lookupResult.permission_node}</span>
              </div>
              <div>
                ALLOWED:{' '}
                <span className={lookupResult.allowed ? 'text-zinc-100 font-semibold' : 'text-red-400 font-semibold'}>
                  {lookupResult.allowed ? 'YES' : 'NO'}
                </span>{' '}
                | STAFF RESTRICTED: {lookupResult.staff_restricted ? 'YES' : 'NO'}
              </div>
              <div>
                ACTIVE RANKS:{' '}
                <span className="text-zinc-300">
                  {lookupResult.active_ranks.length ? lookupResult.active_ranks.join(', ') : '(none)'}
                </span>
              </div>
            </div>
          )}
        </div>
      )}
    </div>
  );
}
