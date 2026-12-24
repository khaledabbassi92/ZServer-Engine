import React, { useEffect, useMemo, useState } from 'react';
import { ArrowDown, ArrowUp, Search, X } from 'lucide-react';
import { dispatchServerCommand } from '../../api/client';
import {
  activePunishmentsOf,
  activeRanksOf,
  fmtDate,
  isPunishmentActive,
  KNOWN_RANKS,
  punishmentLabel,
  punishmentStatus,
  sanitizeArg,
  STAFF_RANK_SET,
} from '../../lib/adminUtils';
import type {
  AdminOverviewResponse,
  AdminPlayerRow,
  PlayerEntityState,
  RankDefinition,
  WorldStateResponse,
} from '../../types/aegis';
import { Notice } from '../ui/Notice';

interface PlayersPageProps {
  overview: AdminOverviewResponse | null;
  world: WorldStateResponse | null;
  catalogRanks: RankDefinition[];
  error: string | null;
  initialUsername?: string | null;
  onClearInitialUsername?: () => void;
  onRefresh: () => Promise<void>;
}

type SortKey = 'username' | 'status' | 'level' | 'xp' | 'kills' | 'last_seen';
type StatusFilter = 'all' | 'online' | 'offline' | 'staff' | 'sanctioned';

export function PlayersPage({
  overview,
  world,
  catalogRanks,
  error,
  initialUsername,
  onClearInitialUsername,
  onRefresh,
}: PlayersPageProps) {
  const [query, setQuery] = useState('');
  const [statusFilter, setStatusFilter] = useState<StatusFilter>('all');
  const [sortKey, setSortKey] = useState<SortKey>('status');
  const [sortDir, setSortDir] = useState<'asc' | 'desc'>('desc');
  const [selectedId, setSelectedId] = useState<string | null>(null);

  const [cmdBusy, setCmdBusy] = useState(false);
  const [cmdOutput, setCmdOutput] = useState<{
    command: string;
    ok: boolean;
    dryRun: boolean;
    lines: string[];
  } | null>(null);

  // Rank grant form
  const rankOptions = useMemo(() => {
    if (catalogRanks.length > 0) return catalogRanks.map((r) => r.id);
    return KNOWN_RANKS;
  }, [catalogRanks]);

  const [rankId, setRankId] = useState('WATCH-OFFICER');
  const [rankDuration, setRankDuration] = useState('perm');
  const [rankScope, setRankScope] = useState('global');
  const [rankReason, setRankReason] = useState('');

  // Quick moderation (all optional reason, no confirmation popup)
  const [warnReason, setWarnReason] = useState('');
  const [muteDuration, setMuteDuration] = useState('1h');
  const [muteReason, setMuteReason] = useState('');
  const [tempbanDuration, setTempbanDuration] = useState('1d');
  const [actionReason, setActionReason] = useState('');

  // Progression form
  const [xpAmount, setXpAmount] = useState('250');
  const [targetLevel, setTargetLevel] = useState('5');

  // Economy quick controls
  const [cashAmount, setCashAmount] = useState('250');
  const [cashBucket, setCashBucket] = useState<'banked' | 'carried'>('banked');

  const onlineMap = useMemo(() => {
    const map = new Map<string, PlayerEntityState>();
    for (const p of world?.snapshot.players ?? []) {
      map.set(p.account_id, p);
    }
    return map;
  }, [world]);

  useEffect(() => {
    if (!initialUsername || !overview?.players) return;
    const found = overview.players.find(
      (p) => p.card.username.toLowerCase() === initialUsername.toLowerCase(),
    );
    if (found) {
      setSelectedId(found.card.account_id);
      setQuery('');
      setStatusFilter('all');
    }
    onClearInitialUsername?.();
  }, [initialUsername, overview, onClearInitialUsername]);

  const filteredPlayers = useMemo(() => {
    const q = query.trim().toLowerCase();
    const list = (overview?.players ?? []).filter((p) => {
      const online = onlineMap.has(p.card.account_id);
      const ranks = activeRanksOf(p);
      const isStaff = ranks.some((r) => STAFF_RANK_SET.has(r.rank_id));
      const hasSanctions = activePunishmentsOf(p).length > 0;

      if (statusFilter === 'online' && !online) return false;
      if (statusFilter === 'offline' && online) return false;
      if (statusFilter === 'staff' && !isStaff) return false;
      if (statusFilter === 'sanctioned' && !hasSanctions) return false;

      if (!q) return true;
      return (
        p.card.username.toLowerCase().includes(q) ||
        p.card.display_name.toLowerCase().includes(q) ||
        p.card.account_id.toLowerCase().includes(q) ||
        ranks.some((r) => r.rank_id.toLowerCase().includes(q))
      );
    });

    const mult = sortDir === 'asc' ? 1 : -1;
    list.sort((a, b) => {
      switch (sortKey) {
        case 'username':
          return a.card.username.localeCompare(b.card.username) * mult;
        case 'status': {
          const ao = onlineMap.has(a.card.account_id) ? 1 : 0;
          const bo = onlineMap.has(b.card.account_id) ? 1 : 0;
          if (ao !== bo) return (ao - bo) * mult;
          return a.card.username.localeCompare(b.card.username);
        }
        case 'level':
          return (a.card.progression.stats.level - b.card.progression.stats.level) * mult;
        case 'xp':
          return (a.card.progression.stats.total_xp - b.card.progression.stats.total_xp) * mult;
        case 'kills':
          return (a.card.progression.stats.kills - b.card.progression.stats.kills) * mult;
        case 'last_seen':
          return (Date.parse(a.last_seen_at) - Date.parse(b.last_seen_at)) * mult;
      }
    });
    return list;
  }, [overview, onlineMap, query, statusFilter, sortKey, sortDir]);

  const selectedPlayer: AdminPlayerRow | null = useMemo(
    () => (overview?.players ?? []).find((p) => p.card.account_id === selectedId) ?? null,
    [overview, selectedId],
  );
  const selectedOnline = selectedPlayer ? onlineMap.get(selectedPlayer.card.account_id) ?? null : null;

  function toggleSort(nextKey: SortKey) {
    if (sortKey === nextKey) {
      setSortDir((d) => (d === 'asc' ? 'desc' : 'asc'));
    } else {
      setSortKey(nextKey);
      setSortDir(nextKey === 'username' ? 'asc' : 'desc');
    }
  }

  function renderSortIcon(key: SortKey) {
    if (sortKey !== key) return null;
    return sortDir === 'asc' ? (
      <ArrowUp className="w-3 h-3 inline ml-1 text-red-400" />
    ) : (
      <ArrowDown className="w-3 h-3 inline ml-1 text-red-400" />
    );
  }

  async function runCmd(command: string) {
    setCmdBusy(true);
    try {
      const res = await dispatchServerCommand(command);
      setCmdOutput({
        command,
        ok: res.ok,
        dryRun: res.dry_run,
        lines: res.lines.length ? res.lines : ['(no output)'],
      });
      await onRefresh();
    } catch (err) {
      setCmdOutput({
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
    await runCmd(cmd);
    setRankReason('');
  }

  const counts = useMemo(() => {
    const players = overview?.players ?? [];
    return {
      all: players.length,
      online: players.filter((p) => onlineMap.has(p.card.account_id)).length,
      offline: players.filter((p) => !onlineMap.has(p.card.account_id)).length,
      staff: players.filter((p) => activeRanksOf(p).some((r) => STAFF_RANK_SET.has(r.rank_id))).length,
      sanctioned: players.filter((p) => activePunishmentsOf(p).length > 0).length,
    };
  }, [overview, onlineMap]);

  return (
    <div className="flex flex-col gap-4">
      {error && (
        <Notice tone="error" title="Player data error">
          {error}
        </Notice>
      )}

      {cmdOutput && (
        <Notice
          tone={cmdOutput.ok ? 'info' : 'error'}
          title={`${cmdOutput.ok ? 'Command executed' : 'Command failed'}${cmdOutput.dryRun ? ' (DRY RUN)' : ''}: ${cmdOutput.command}`}
          onDismiss={() => setCmdOutput(null)}
        >
          <pre className="font-mono text-[11px] leading-5 whitespace-pre-wrap max-h-40 overflow-auto text-zinc-200 mt-1">
            {cmdOutput.lines.join('\n')}
          </pre>
        </Notice>
      )}

      {/* Search & filter bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-1">
          {(
            [
              ['all', `All (${counts.all})`],
              ['online', `Online (${counts.online})`],
              ['offline', `Offline (${counts.offline})`],
              ['staff', `Staff (${counts.staff})`],
              ['sanctioned', `Sanctioned (${counts.sanctioned})`],
            ] as [StatusFilter, string][]
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              onClick={() => setStatusFilter(id)}
              className={`px-2.5 py-1 text-[11.5px] border rounded-[2px] cursor-pointer whitespace-nowrap transition-colors ${
                statusFilter === id
                  ? 'bg-[#211517] border-red-700/80 text-zinc-100 font-medium'
                  : 'bg-[#121216] border-[#26262e] text-zinc-400 hover:text-zinc-200'
              }`}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="relative w-full sm:w-64">
          <Search className="w-3.5 h-3.5 text-zinc-500 absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
          <input
            type="text"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            placeholder="Search username, ID, or rank..."
            className="w-full bg-[#121216] border border-[#26262e] focus:border-red-600 focus:outline-none pl-8 pr-3 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
          />
        </div>
      </div>

      {/* Main split: Roster + Detail Panel */}
      <div className="grid grid-cols-1 xl:grid-cols-12 gap-4 items-start">
        <div className={selectedPlayer ? 'xl:col-span-7' : 'xl:col-span-12'}>
          <div className="border border-[#24242b] bg-[#121216] overflow-x-auto">
            <table className="w-full text-left border-collapse text-[12px]">
              <thead className="bg-[#0e0e12] border-b border-[#24242b] text-[10.5px] text-zinc-500 select-none">
                <tr>
                  <th
                    onClick={() => toggleSort('username')}
                    className="px-3 py-2 font-medium cursor-pointer hover:text-zinc-300 whitespace-nowrap"
                  >
                    Player{renderSortIcon('username')}
                  </th>
                  <th
                    onClick={() => toggleSort('status')}
                    className="px-3 py-2 font-medium cursor-pointer hover:text-zinc-300 whitespace-nowrap"
                  >
                    Status{renderSortIcon('status')}
                  </th>
                  <th className="px-3 py-2 font-medium whitespace-nowrap" title="Latency is not exposed by the Rust API">
                    Ping
                  </th>
                  <th className="px-3 py-2 font-medium whitespace-nowrap">Ranks</th>
                  <th
                    onClick={() => toggleSort('level')}
                    className="px-3 py-2 font-medium text-right cursor-pointer hover:text-zinc-300 whitespace-nowrap"
                  >
                    Lvl{renderSortIcon('level')}
                  </th>
                  <th
                    onClick={() => toggleSort('xp')}
                    className="px-3 py-2 font-medium text-right cursor-pointer hover:text-zinc-300 whitespace-nowrap"
                  >
                    XP{renderSortIcon('xp')}
                  </th>
                  <th
                    onClick={() => toggleSort('kills')}
                    className="px-3 py-2 font-medium text-right cursor-pointer hover:text-zinc-300 whitespace-nowrap"
                  >
                    Kills{renderSortIcon('kills')}
                  </th>
                  <th
                    onClick={() => toggleSort('last_seen')}
                    className="px-3 py-2 font-medium cursor-pointer hover:text-zinc-300 whitespace-nowrap"
                  >
                    Last Seen{renderSortIcon('last_seen')}
                  </th>
                </tr>
              </thead>
              <tbody className="divide-y divide-[#1d1d23]">
                {filteredPlayers.length === 0 ? (
                  <tr>
                    <td colSpan={8} className="px-3 py-8 text-center text-zinc-500">
                      {overview ? 'No matching players found.' : 'Waiting for admin overview data...'}
                    </td>
                  </tr>
                ) : (
                  filteredPlayers.map((p) => {
                    const online = onlineMap.has(p.card.account_id);
                    const ranks = activeRanksOf(p);
                    const activeSanctions = activePunishmentsOf(p);
                    const selected = p.card.account_id === selectedId;
                    return (
                      <tr
                        key={p.card.account_id}
                        onClick={() => setSelectedId(selected ? null : p.card.account_id)}
                        className={`cursor-pointer transition-colors ${
                          selected
                            ? 'bg-[#211517]'
                            : 'hover:bg-[#17171d]'
                        }`}
                      >
                        <td className="px-3 py-2 whitespace-nowrap">
                          <div className="text-zinc-100 font-medium">{p.card.username}</div>
                          {p.card.display_name !== p.card.username && (
                            <div className="text-[10.5px] text-zinc-500">{p.card.display_name}</div>
                          )}
                        </td>
                        <td className="px-3 py-2 whitespace-nowrap">
                          <span className="inline-flex items-center gap-1.5 text-[11.5px]">
                            <span
                              className={`w-1.5 h-1.5 rounded-full ${
                                online ? 'bg-emerald-500' : 'bg-zinc-600'
                              }`}
                            />
                            <span className={online ? 'text-emerald-400' : 'text-zinc-500'}>
                              {online ? 'Online' : 'Offline'}
                            </span>
                          </span>
                          {activeSanctions.length > 0 && (
                            <span className="ml-2 text-[10.5px] font-mono text-red-400">
                              [{activeSanctions.length} sanction{activeSanctions.length > 1 ? 's' : ''}]
                            </span>
                          )}
                        </td>
                        <td
                          className="px-3 py-2 font-mono text-[11px] text-zinc-600 whitespace-nowrap"
                          title="Ping is not exposed by /api/v1/world"
                        >
                          —
                        </td>
                        <td className="px-3 py-2 text-[11px] font-mono text-zinc-300 max-w-[200px] truncate">
                          {ranks.length > 0 ? ranks.map((r) => r.rank_id).join(', ') : '—'}
                        </td>
                        <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                          {p.card.progression.stats.level}
                        </td>
                        <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                          {p.card.progression.stats.total_xp}
                        </td>
                        <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                          {p.card.progression.stats.kills}
                        </td>
                        <td className="px-3 py-2 font-mono text-[11px] tabular-nums text-zinc-500 whitespace-nowrap">
                          {fmtDate(p.last_seen_at)}
                        </td>
                      </tr>
                    );
                  })
                )}
              </tbody>
            </table>
          </div>
          <div className="mt-1.5 text-[11px] text-zinc-500 flex flex-wrap justify-between gap-2">
            <span>Click a player row to inspect profile, ranks, stats, and moderation actions.</span>
            <span>Ping is unavailable from the current Rust server API.</span>
          </div>
        </div>

        {/* Detail Panel */}
        {selectedPlayer && (
          <aside className="xl:col-span-5 border border-[#2d2d36] bg-[#121216] flex flex-col divide-y divide-[#24242b]">
            {/* Header */}
            <div className="px-4 py-3 flex items-start justify-between gap-3 bg-[#101014]">
              <div className="min-w-0">
                <div className="flex items-center gap-2 flex-wrap">
                  <h2 className="text-[14px] font-semibold text-zinc-100">
                    {selectedPlayer.card.username}
                  </h2>
                  <span
                    className={`text-[11px] font-mono ${
                      selectedOnline ? 'text-emerald-400' : 'text-zinc-500'
                    }`}
                  >
                    {selectedOnline ? 'ONLINE' : 'OFFLINE'}
                  </span>
                </div>
                <div className="font-mono text-[10.5px] text-zinc-500 mt-0.5 break-all">
                  {selectedPlayer.card.account_id}
                </div>
              </div>
              <button
                type="button"
                onClick={() => setSelectedId(null)}
                aria-label="Close player details"
                className="text-zinc-500 hover:text-zinc-200 cursor-pointer shrink-0 p-0.5"
              >
                <X className="w-4 h-4" />
              </button>
            </div>

            {/* Stats grid */}
            <div className="p-4 flex flex-col gap-3">
              <div className="grid grid-cols-3 sm:grid-cols-6 xl:grid-cols-3 gap-2 text-[11.5px]">
                {[
                  ['Level', selectedPlayer.card.progression.stats.level],
                  ['Total XP', selectedPlayer.card.progression.stats.total_xp],
                  ['Kills', selectedPlayer.card.progression.stats.kills],
                  ['Headshots', selectedPlayer.card.progression.stats.headshots],
                  ['Deaths', selectedPlayer.card.progression.stats.deaths],
                  ['Waves', selectedPlayer.card.progression.stats.waves_survived],
                ].map(([label, val]) => (
                  <div key={String(label)} className="border border-[#222229] bg-[#0e0e12] px-2.5 py-1.5">
                    <div className="text-[10px] text-zinc-500">{label}</div>
                    <div className="font-mono tabular-nums text-zinc-200 font-medium">{val}</div>
                  </div>
                ))}
              </div>

              <div className="grid grid-cols-3 gap-2 text-[11.5px]">
                <div className="border border-emerald-900/50 bg-[#0d1411] px-2.5 py-1.5">
                  <div className="text-[10px] text-emerald-400/90">Banked (Safe)</div>
                  <div className="font-mono tabular-nums text-emerald-300 font-medium">
                    ${(selectedPlayer.wallet?.banked_cash ?? 0).toLocaleString()}
                  </div>
                </div>
                <div className="border border-amber-900/50 bg-[#15110c] px-2.5 py-1.5">
                  <div className="text-[10px] text-amber-400/90">Carried (Risk)</div>
                  <div className="font-mono tabular-nums text-amber-300 font-medium">
                    ${(selectedPlayer.wallet?.carried_cash ?? 0).toLocaleString()}
                  </div>
                </div>
                <div className="border border-[#222229] bg-[#0e0e12] px-2.5 py-1.5">
                  <div className="text-[10px] text-zinc-500">Stash Slots</div>
                  <div className="font-mono tabular-nums text-zinc-200 font-medium">
                    {selectedPlayer.wallet?.stash_slots ?? 32}
                  </div>
                </div>
              </div>

              {selectedOnline && (
                <div className="text-[11.5px] font-mono text-zinc-400 flex flex-wrap gap-x-4 gap-y-1">
                  <span>
                    HP: <span className="text-zinc-200">{selectedOnline.alive ? `${Math.round(selectedOnline.hp)}/${Math.round(selectedOnline.max_hp)}` : 'DOWN'}</span>
                  </span>
                  <span>
                    Weapon: <span className="text-zinc-200">{selectedOnline.equipped_weapon || '—'}</span>
                  </span>
                </div>
              )}

              <div className="text-[11px] text-zinc-500 font-mono flex flex-wrap gap-x-4 gap-y-1">
                <span>Created: {fmtDate(selectedPlayer.created_at)}</span>
                <span>Last seen: {fmtDate(selectedPlayer.last_seen_at)}</span>
              </div>

              <div className="flex flex-wrap gap-1.5">
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => void runCmd(`/rank effective ${selectedPlayer.card.username}`)}
                  className="px-2.5 py-1 border border-[#2d2d36] bg-[#16161c] hover:border-zinc-500 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Inspect Perms
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => void runCmd(`/rank audit ${selectedPlayer.card.username}`)}
                  className="px-2.5 py-1 border border-[#2d2d36] bg-[#16161c] hover:border-zinc-500 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Rank Audit
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => void runCmd(`/history ${selectedPlayer.card.username}`)}
                  className="px-2.5 py-1 border border-[#2d2d36] bg-[#16161c] hover:border-zinc-500 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Mod History
                </button>
              </div>
            </div>

            {/* Moderation actions */}
            <div className="p-4 flex flex-col gap-3">
              <div className="text-[11.5px] font-semibold text-zinc-300">Moderation Actions</div>

              {/* Warn */}
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  const reason = sanitizeArg(warnReason) || 'Issued via admin panel';
                  setWarnReason('');
                  void runCmd(`/warn ${selectedPlayer.card.username} ${reason}`);
                }}
                className="flex gap-1.5"
              >
                <input
                  type="text"
                  value={warnReason}
                  onChange={(e) => setWarnReason(e.target.value)}
                  placeholder="Reason (optional)"
                  className="flex-1 min-w-0 bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1 text-[11.5px] text-zinc-100 rounded-[2px]"
                />
                <button
                  type="submit"
                  disabled={cmdBusy}
                  className="px-2.5 py-1 border border-[#32323c] bg-[#18181e] hover:border-amber-600 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
                >
                  Warn
                </button>
              </form>

              {/* Mute */}
              <form
                onSubmit={(e) => {
                  e.preventDefault();
                  const dur = sanitizeArg(muteDuration) || '1h';
                  const reason = sanitizeArg(muteReason) || 'Muted via admin panel';
                  setMuteReason('');
                  void runCmd(`/mute ${selectedPlayer.card.username} ${dur} ${reason}`);
                }}
                className="flex flex-wrap sm:flex-nowrap gap-1.5"
              >
                <input
                  type="text"
                  value={muteDuration}
                  onChange={(e) => setMuteDuration(e.target.value)}
                  placeholder="1h"
                  className="w-16 bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                />
                <input
                  type="text"
                  value={muteReason}
                  onChange={(e) => setMuteReason(e.target.value)}
                  placeholder="Reason (optional)"
                  className="flex-1 min-w-[120px] bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1 text-[11.5px] text-zinc-100 rounded-[2px]"
                />
                <button
                  type="submit"
                  disabled={cmdBusy}
                  className="px-2.5 py-1 border border-[#32323c] bg-[#18181e] hover:border-amber-600 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
                >
                  Mute
                </button>
              </form>

              {/* Direct action inputs (optional reason / tempban duration) */}
              <div className="flex flex-wrap sm:flex-nowrap gap-1.5">
                <input
                  type="text"
                  value={tempbanDuration}
                  onChange={(e) => setTempbanDuration(e.target.value)}
                  placeholder="1d"
                  title="Tempban duration (e.g. 30m, 2h, 7d)"
                  className="w-16 bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                />
                <input
                  type="text"
                  value={actionReason}
                  onChange={(e) => setActionReason(e.target.value)}
                  placeholder="Kick / ban / revoke reason (optional)"
                  className="flex-1 min-w-[140px] bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1 text-[11.5px] text-zinc-100 rounded-[2px]"
                />
              </div>

              {/* Direct action & lift buttons */}
              <div className="flex flex-wrap gap-1.5">
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => {
                    const reason = sanitizeArg(actionReason) || 'Admin action';
                    setActionReason('');
                    void runCmd(`/kick ${selectedPlayer.card.username} ${reason}`);
                  }}
                  className="px-2.5 py-1 border border-red-900/70 bg-[#1a1314] hover:bg-red-950/60 text-[11px] text-red-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Kick
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => {
                    const dur = sanitizeArg(tempbanDuration) || '1d';
                    const reason = sanitizeArg(actionReason) || 'Admin action';
                    setActionReason('');
                    void runCmd(`/tempban ${selectedPlayer.card.username} ${dur} ${reason}`);
                  }}
                  className="px-2.5 py-1 border border-red-900/70 bg-[#1a1314] hover:bg-red-950/60 text-[11px] text-red-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Tempban
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => {
                    const reason = sanitizeArg(actionReason) || 'Admin action';
                    setActionReason('');
                    void runCmd(`/ban ${selectedPlayer.card.username} ${reason}`);
                  }}
                  className="px-2.5 py-1 bg-red-800 hover:bg-red-700 text-[11px] text-white font-medium rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Ban
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() =>
                    void runCmd(`/unmute ${selectedPlayer.card.username} Unmuted via admin panel`)
                  }
                  className="px-2.5 py-1 border border-[#2d2d36] bg-[#16161c] hover:border-zinc-500 text-[11px] text-zinc-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Unmute
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() =>
                    void runCmd(`/unban ${selectedPlayer.card.username} Unbanned via admin panel`)
                  }
                  className="px-2.5 py-1 border border-[#2d2d36] bg-[#16161c] hover:border-zinc-500 text-[11px] text-zinc-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Unban
                </button>
              </div>
            </div>

            {/* Ranks */}
            <div className="p-4 flex flex-col gap-2.5">
              <div className="text-[11.5px] font-semibold text-zinc-300">
                Rank Assignments ({selectedPlayer.assignments.length})
              </div>

              <div className="border border-[#222229] bg-[#0e0e12] divide-y divide-[#1d1d23] max-h-40 overflow-auto">
                {selectedPlayer.assignments.length === 0 ? (
                  <div className="px-2.5 py-2 text-[11.5px] text-zinc-500">No rank assignments.</div>
                ) : (
                  selectedPlayer.assignments.map((a) => {
                    const revoked = Boolean(a.revoked_at);
                    const expired = Boolean(a.expires_at && Date.parse(a.expires_at) <= Date.now());
                    return (
                      <div
                        key={a.assignment_id}
                        className="px-2.5 py-1.5 flex items-center justify-between gap-2 text-[11.5px]"
                      >
                        <div className="min-w-0">
                          <span className={`font-mono ${revoked || expired ? 'line-through text-zinc-600' : 'text-zinc-200'}`}>
                            {a.rank_id}
                          </span>
                          <span className="ml-1.5 text-[10.5px] text-zinc-500">
                            {a.scope_server_id || 'global'}
                          </span>
                          {a.expires_at && !revoked && (
                            <span className="ml-1.5 text-[10px] font-mono text-zinc-600">
                              exp {fmtDate(a.expires_at).slice(0, 10)}
                            </span>
                          )}
                        </div>
                        {revoked ? (
                          <span className="text-[10.5px] text-zinc-600">revoked</span>
                        ) : expired ? (
                          <span className="text-[10.5px] text-zinc-600">expired</span>
                        ) : (
                          <button
                            type="button"
                            disabled={cmdBusy}
                            onClick={() => {
                              const scopeArg = a.scope_server_id ? `scope=${a.scope_server_id}` : 'scope=global';
                              const reason = sanitizeArg(actionReason) || 'Admin action';
                              setActionReason('');
                              void runCmd(
                                `/rank revoke ${selectedPlayer.card.username} ${a.rank_id} ${scopeArg} ${reason}`,
                              );
                            }}
                            className="px-2 py-0.5 border border-red-900/70 hover:bg-red-800 hover:text-white text-[10.5px] text-red-300 rounded-[2px] cursor-pointer disabled:opacity-50"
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
                className="grid grid-cols-2 gap-1.5"
              >
                <select
                  value={rankId}
                  onChange={(e) => setRankId(e.target.value)}
                  className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                >
                  {rankOptions.map((r) => (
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
                  className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                />
                <input
                  type="text"
                  value={rankScope}
                  onChange={(e) => setRankScope(e.target.value)}
                  placeholder="global or server-id"
                  className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                />
                <input
                  type="text"
                  value={rankReason}
                  onChange={(e) => setRankReason(e.target.value)}
                  placeholder="Reason (optional)"
                  className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] text-zinc-100 rounded-[2px]"
                />
                <button
                  type="submit"
                  disabled={cmdBusy}
                  className="col-span-2 py-1.5 bg-[#1b1b22] border border-[#32323c] hover:border-red-600 text-zinc-100 text-[11.5px] font-medium rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  Grant Rank
                </button>
              </form>
            </div>

            {/* Progression control */}
            <div className="p-4 flex flex-col gap-2">
              <div className="text-[11.5px] font-semibold text-zinc-300">Progression</div>
              <div className="grid grid-cols-2 gap-2">
                <div className="flex gap-1">
                  <input
                    type="number"
                    value={xpAmount}
                    onChange={(e) => setXpAmount(e.target.value)}
                    className="w-full min-w-0 bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                  />
                  <button
                    type="button"
                    disabled={cmdBusy}
                    onClick={() =>
                      void runCmd(`/xp grant ${selectedPlayer.card.username} ${Number(xpAmount) || 0}`)
                    }
                    className="px-2.5 py-1 border border-[#2f2f39] bg-[#18181e] hover:border-red-600 text-[11px] text-zinc-200 rounded-[2px] shrink-0 cursor-pointer"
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
                    className="w-full min-w-0 bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                  />
                  <button
                    type="button"
                    disabled={cmdBusy}
                    onClick={() =>
                      void runCmd(
                        `/xp setlevel ${selectedPlayer.card.username} ${Math.max(1, Number(targetLevel) || 1)}`,
                      )
                    }
                    className="px-2.5 py-1 border border-[#2f2f39] bg-[#18181e] hover:border-red-600 text-[11px] text-zinc-200 rounded-[2px] shrink-0 cursor-pointer"
                  >
                    Set Lvl
                  </button>
                </div>
              </div>
            </div>

            {/* Economy control */}
            <div className="p-4 flex flex-col gap-2">
              <div className="text-[11.5px] font-semibold text-zinc-300">Economy</div>
              <div className="grid grid-cols-2 gap-1.5">
                <input
                  type="number"
                  min={1}
                  value={cashAmount}
                  onChange={(e) => setCashAmount(e.target.value)}
                  className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                />
                <select
                  value={cashBucket}
                  onChange={(e) => setCashBucket(e.target.value === 'carried' ? 'carried' : 'banked')}
                  className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1 text-[11.5px] font-mono text-zinc-100 rounded-[2px]"
                >
                  <option value="banked">banked (safe)</option>
                  <option value="carried">carried (at risk)</option>
                </select>
              </div>
              <div className="flex flex-wrap gap-1.5">
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => {
                    const amt = Math.max(1, Math.floor(Number(cashAmount) || 0));
                    void runCmd(`/economy give ${selectedPlayer.card.username} ${amt} ${cashBucket}`);
                  }}
                  className="px-2.5 py-1 border border-emerald-900/70 bg-[#101914] hover:border-emerald-600 text-[11px] text-emerald-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  + Cash
                </button>
                <button
                  type="button"
                  disabled={cmdBusy}
                  onClick={() => {
                    const amt = Math.max(1, Math.floor(Number(cashAmount) || 0));
                    void runCmd(`/economy give ${selectedPlayer.card.username} -${amt} ${cashBucket}`);
                  }}
                  className="px-2.5 py-1 border border-amber-900/70 bg-[#19140f] hover:border-amber-600 text-[11px] text-amber-300 rounded-[2px] cursor-pointer disabled:opacity-50"
                >
                  - Cash
                </button>
              </div>
            </div>

            {/* Punishment history */}
            <div className="p-4 flex flex-col gap-2">
              <div className="flex items-center justify-between text-[11.5px]">
                <span className="font-semibold text-zinc-300">
                  Moderation History ({selectedPlayer.punishments.length})
                </span>
                <span className="text-[10.5px] text-zinc-600">Issuer not in overview API</span>
              </div>
              {selectedPlayer.punishments.length === 0 ? (
                <div className="text-[11.5px] text-zinc-500">No punishment records.</div>
              ) : (
                <div className="border border-[#222229] bg-[#0e0e12] divide-y divide-[#1d1d23] max-h-40 overflow-auto">
                  {selectedPlayer.punishments.map((pu) => {
                    const active = isPunishmentActive(pu);
                    const st = punishmentStatus(pu);
                    return (
                      <div key={pu.id} className="px-2.5 py-1.5 text-[11.5px] flex items-start justify-between gap-2">
                        <div className="min-w-0">
                          <span className={`font-medium ${active ? 'text-red-400' : 'text-zinc-500'}`}>
                            {punishmentLabel(pu.punishment_type)}
                          </span>
                          <span className="text-zinc-400 ml-1.5 break-words">{pu.reason}</span>
                        </div>
                        <span className="text-[10.5px] font-mono text-zinc-500 shrink-0 whitespace-nowrap">
                          {st} · {fmtDate(pu.created_at).slice(0, 10)}
                        </span>
                      </div>
                    );
                  })}
                </div>
              )}
            </div>
          </aside>
        )}
      </div>
    </div>
  );
}
