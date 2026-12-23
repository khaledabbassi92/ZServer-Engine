import React, { useMemo, useState } from 'react';
import { Plus, Search } from 'lucide-react';
import { dispatchServerCommand } from '../../api/client';
import {
  fmtDate,
  isPunishmentActive,
  punishmentLabel,
  punishmentStatus,
  sanitizeArg,
} from '../../lib/adminUtils';
import type { AdminOverviewResponse, PunishmentRecord } from '../../types/aegis';
import { ConfirmDialog } from '../ui/ConfirmDialog';
import { Notice } from '../ui/Notice';

interface ModerationPageProps {
  token: string;
  overview: AdminOverviewResponse | null;
  error: string | null;
  onInspectPlayer: (username: string) => void;
  onRefresh: () => Promise<void>;
}

type ModTab = 'bans' | 'mutes' | 'warnings' | 'history';

interface FlatPunishment extends PunishmentRecord {
  username: string;
  account_id: string;
  status: 'active' | 'lifted' | 'expired' | 'logged';
  active: boolean;
}

export function ModerationPage({
  token,
  overview,
  error,
  onInspectPlayer,
  onRefresh,
}: ModerationPageProps) {
  const [tab, setTab] = useState<ModTab>('bans');
  const [query, setQuery] = useState('');
  const [showNewForm, setShowNewForm] = useState(false);

  // New sanction form
  const [targetUser, setTargetUser] = useState('');
  const [action, setAction] = useState<'warn' | 'mute' | 'kick' | 'tempban' | 'ban'>('warn');
  const [duration, setDuration] = useState('1h');
  const [reason, setReason] = useState('');
  const [confirmBanDlg, setConfirmBanDlg] = useState<{
    kind: 'ban' | 'tempban' | 'kick';
    username: string;
    duration: string;
    reason: string;
  } | null>(null);

  const [cmdBusy, setCmdBusy] = useState(false);
  const [cmdOutput, setCmdOutput] = useState<{
    command: string;
    ok: boolean;
    lines: string[];
  } | null>(null);

  const allRecords = useMemo<FlatPunishment[]>(() => {
    const now = Date.now();
    const rows: FlatPunishment[] = [];
    for (const player of overview?.players ?? []) {
      for (const pu of player.punishments) {
        rows.push({
          ...pu,
          username: player.card.username,
          account_id: player.card.account_id,
          status: punishmentStatus(pu, now),
          active: isPunishmentActive(pu, now),
        });
      }
    }
    rows.sort((a, b) => Date.parse(b.created_at) - Date.parse(a.created_at));
    return rows;
  }, [overview]);

  const counts = useMemo(
    () => ({
      bans: allRecords.filter(
        (r) => r.active && (r.punishment_type === 'perm_ban' || r.punishment_type === 'temp_ban'),
      ).length,
      mutes: allRecords.filter((r) => r.active && r.punishment_type === 'mute').length,
      warnings: allRecords.filter((r) => r.punishment_type === 'warn').length,
      history: allRecords.length,
    }),
    [allRecords],
  );

  const visibleRows = useMemo(() => {
    const q = query.trim().toLowerCase();
    return allRecords.filter((r) => {
      if (tab === 'bans' && !(r.active && (r.punishment_type === 'perm_ban' || r.punishment_type === 'temp_ban'))) {
        return false;
      }
      if (tab === 'mutes' && !(r.active && r.punishment_type === 'mute')) {
        return false;
      }
      if (tab === 'warnings' && r.punishment_type !== 'warn') {
        return false;
      }
      if (!q) return true;
      return (
        r.username.toLowerCase().includes(q) ||
        r.reason.toLowerCase().includes(q) ||
        r.punishment_type.toLowerCase().includes(q) ||
        (r.scope_server_id || 'global').toLowerCase().includes(q)
      );
    });
  }, [allRecords, tab, query]);

  async function runCmd(command: string) {
    setCmdBusy(true);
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
      setCmdBusy(false);
    }
  }

  function handleNewSubmit(e: React.FormEvent) {
    e.preventDefault();
    const user = sanitizeArg(targetUser);
    const cleanReason = sanitizeArg(reason) || 'Admin moderation action';
    const cleanDur = sanitizeArg(duration) || '1h';
    if (!user) return;

    if (action === 'ban' || action === 'tempban' || action === 'kick') {
      setConfirmBanDlg({ kind: action, username: user, duration: cleanDur, reason: cleanReason });
      return;
    }

    if (action === 'warn') {
      void runCmd(`/warn ${user} ${cleanReason}`);
    } else if (action === 'mute') {
      void runCmd(`/mute ${user} ${cleanDur} ${cleanReason}`);
    }
    setReason('');
    setShowNewForm(false);
  }

  async function handleConfirmedSanction({ reason: finalReason, duration: finalDur }: { reason: string; duration: string }) {
    if (!confirmBanDlg) return;
    const dlg = confirmBanDlg;
    setConfirmBanDlg(null);
    const r = sanitizeArg(finalReason) || dlg.reason;
    const d = sanitizeArg(finalDur) || dlg.duration;
    if (dlg.kind === 'kick') {
      await runCmd(`/kick ${dlg.username} ${r}`);
    } else if (dlg.kind === 'tempban') {
      await runCmd(`/tempban ${dlg.username} ${d} ${r}`);
    } else {
      await runCmd(`/ban ${dlg.username} ${r} --confirm`);
    }
    setReason('');
    setShowNewForm(false);
  }

  return (
    <div className="flex flex-col gap-4">
      {error && (
        <Notice tone="error" title="Moderation API error">
          {error}
        </Notice>
      )}

      {cmdOutput && (
        <Notice
          tone={cmdOutput.ok ? 'info' : 'error'}
          title={`${cmdOutput.ok ? 'Action completed' : 'Action failed'}: ${cmdOutput.command}`}
          onDismiss={() => setCmdOutput(null)}
        >
          <pre className="font-mono text-[11px] leading-5 whitespace-pre-wrap max-h-36 overflow-auto mt-1">
            {cmdOutput.lines.join('\n')}
          </pre>
        </Notice>
      )}

      {/* Sub-navigation + controls */}
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-1">
          {(
            [
              ['bans', `Active Bans (${counts.bans})`],
              ['mutes', `Active Mutes (${counts.mutes})`],
              ['warnings', `Warnings (${counts.warnings})`],
              ['history', `History (${counts.history})`],
            ] as [ModTab, string][]
          ).map(([id, label]) => (
            <button
              key={id}
              type="button"
              onClick={() => setTab(id)}
              className={`px-2.5 py-1 text-[11.5px] border rounded-[2px] cursor-pointer whitespace-nowrap transition-colors ${
                tab === id
                  ? 'bg-[#211517] border-red-700/80 text-zinc-100 font-medium'
                  : 'bg-[#121216] border-[#26262e] text-zinc-400 hover:text-zinc-200'
              }`}
            >
              {label}
            </button>
          ))}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <div className="relative">
            <Search className="w-3.5 h-3.5 text-zinc-500 absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Filter player or reason..."
              className="w-52 bg-[#121216] border border-[#26262e] focus:border-red-600 focus:outline-none pl-8 pr-2.5 py-1 text-[12px] text-zinc-100 rounded-[2px]"
            />
          </div>
          <button
            type="button"
            onClick={() => setShowNewForm((prev) => !prev)}
            className="flex items-center gap-1.5 px-3 py-1 bg-red-700 hover:bg-red-600 text-white text-[12px] font-medium rounded-[2px] cursor-pointer whitespace-nowrap"
          >
            <Plus className="w-3.5 h-3.5" />
            <span>Issue Action</span>
          </button>
        </div>
      </div>

      {/* Inline quick sanction form */}
      {showNewForm && (
        <form
          onSubmit={handleNewSubmit}
          className="border border-[#2f2f39] bg-[#121216] p-3.5 grid grid-cols-1 sm:grid-cols-12 gap-2.5 items-end"
        >
          <label className="sm:col-span-3 flex flex-col gap-1 text-[11px] text-zinc-400">
            <span>Target Username</span>
            <input
              type="text"
              list="mod-player-usernames"
              value={targetUser}
              onChange={(e) => setTargetUser(e.target.value)}
              placeholder="username"
              required
              className="bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
            />
            <datalist id="mod-player-usernames">
              {(overview?.players ?? []).map((p) => (
                <option key={p.card.account_id} value={p.card.username} />
              ))}
            </datalist>
          </label>

          <label className="sm:col-span-2 flex flex-col gap-1 text-[11px] text-zinc-400">
            <span>Action</span>
            <select
              value={action}
              onChange={(e) => setAction(e.target.value as typeof action)}
              className="bg-[#0c0c0e] border border-[#2a2a33] px-2 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
            >
              <option value="warn">warn</option>
              <option value="mute">mute</option>
              <option value="kick">kick</option>
              <option value="tempban">tempban</option>
              <option value="ban">ban (perm)</option>
            </select>
          </label>

          <label className="sm:col-span-2 flex flex-col gap-1 text-[11px] text-zinc-400">
            <span>Duration</span>
            <input
              type="text"
              value={duration}
              onChange={(e) => setDuration(e.target.value)}
              disabled={action !== 'mute' && action !== 'tempban'}
              placeholder="1h / 7d"
              className="bg-[#0c0c0e] border border-[#2a2a33] px-2.5 py-1.5 text-[12px] font-mono text-zinc-100 rounded-[2px] disabled:opacity-40"
            />
          </label>

          <label className="sm:col-span-3 flex flex-col gap-1 text-[11px] text-zinc-400">
            <span>Reason</span>
            <input
              type="text"
              value={reason}
              onChange={(e) => setReason(e.target.value)}
              placeholder="Reason for audit trail..."
              className="bg-[#0c0c0e] border border-[#2a2a33] focus:border-red-600 focus:outline-none px-2.5 py-1.5 text-[12px] text-zinc-100 rounded-[2px]"
            />
          </label>

          <div className="sm:col-span-2 flex gap-1.5">
            <button
              type="submit"
              disabled={cmdBusy}
              className="flex-1 py-1.5 bg-red-700 hover:bg-red-600 text-white text-[12px] font-medium rounded-[2px] cursor-pointer disabled:opacity-50"
            >
              Apply
            </button>
            <button
              type="button"
              onClick={() => setShowNewForm(false)}
              className="px-2.5 py-1.5 border border-[#2f2f39] text-zinc-400 hover:text-zinc-200 text-[12px] rounded-[2px] cursor-pointer"
            >
              Cancel
            </button>
          </div>
        </form>
      )}

      {/* Records table */}
      <div className="border border-[#24242b] bg-[#121216] overflow-x-auto">
        <table className="w-full text-left border-collapse text-[12px]">
          <thead className="bg-[#0e0e12] border-b border-[#24242b] text-[10.5px] text-zinc-500">
            <tr>
              <th className="px-3 py-2 font-medium whitespace-nowrap">Player</th>
              <th className="px-3 py-2 font-medium whitespace-nowrap">Type</th>
              <th className="px-3 py-2 font-medium">Reason</th>
              <th
                className="px-3 py-2 font-medium whitespace-nowrap"
                title="Responsible administrator ID is not returned by /api/v1/admin/overview"
              >
                Issued By
              </th>
              <th className="px-3 py-2 font-medium whitespace-nowrap">Scope</th>
              <th className="px-3 py-2 font-medium whitespace-nowrap">Created (UTC)</th>
              <th className="px-3 py-2 font-medium whitespace-nowrap">Expires (UTC)</th>
              <th className="px-3 py-2 font-medium whitespace-nowrap">Status</th>
              <th className="px-3 py-2 font-medium text-right whitespace-nowrap">Actions</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[#1d1d23]">
            {visibleRows.length === 0 ? (
              <tr>
                <td colSpan={9} className="px-3 py-8 text-center text-zinc-500">
                  {overview
                    ? `No ${tab === 'history' ? 'moderation records' : tab} match the current filter.`
                    : 'Waiting for admin overview data...'}
                </td>
              </tr>
            ) : (
              visibleRows.map((row) => (
                <tr key={row.id} className="hover:bg-[#17171d]">
                  <td className="px-3 py-2 whitespace-nowrap">
                    <button
                      type="button"
                      onClick={() => onInspectPlayer(row.username)}
                      className="text-zinc-100 font-medium hover:text-red-400 cursor-pointer"
                    >
                      {row.username}
                    </button>
                  </td>
                  <td className="px-3 py-2 whitespace-nowrap">
                    <span
                      className={
                        row.active
                          ? 'text-red-400 font-medium'
                          : 'text-zinc-400'
                      }
                    >
                      {punishmentLabel(row.punishment_type)}
                    </span>
                  </td>
                  <td className="px-3 py-2 text-zinc-300 max-w-[260px] break-words">
                    {row.reason || '—'}
                  </td>
                  <td
                    className="px-3 py-2 text-[11px] text-zinc-600 whitespace-nowrap"
                    title="Not exposed in /api/v1/admin/overview PunishmentRecord payload"
                  >
                    Not exposed
                  </td>
                  <td className="px-3 py-2 font-mono text-[11px] text-zinc-400 whitespace-nowrap">
                    {row.scope_server_id || 'global'}
                  </td>
                  <td className="px-3 py-2 font-mono text-[11px] tabular-nums text-zinc-500 whitespace-nowrap">
                    {fmtDate(row.created_at)}
                  </td>
                  <td className="px-3 py-2 font-mono text-[11px] tabular-nums text-zinc-500 whitespace-nowrap">
                    {row.punishment_type === 'perm_ban' ? 'Never' : fmtDate(row.expires_at)}
                  </td>
                  <td className="px-3 py-2 whitespace-nowrap">
                    <span
                      className={`font-mono text-[11px] ${
                        row.status === 'active'
                          ? 'text-red-400'
                          : row.status === 'lifted'
                            ? 'text-emerald-400/80'
                            : 'text-zinc-500'
                      }`}
                    >
                      {row.status}
                    </span>
                  </td>
                  <td className="px-3 py-2 text-right whitespace-nowrap">
                    <div className="inline-flex items-center gap-1.5">
                      {row.active &&
                        (row.punishment_type === 'perm_ban' || row.punishment_type === 'temp_ban') && (
                          <button
                            type="button"
                            disabled={cmdBusy}
                            onClick={() =>
                              void runCmd(`/unban ${row.username} Unbanned via moderation panel`)
                            }
                            className="px-2 py-0.5 border border-[#2f2f39] hover:border-emerald-600 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                          >
                            Unban
                          </button>
                        )}
                      {row.active && row.punishment_type === 'mute' && (
                        <button
                          type="button"
                          disabled={cmdBusy}
                          onClick={() =>
                            void runCmd(`/unmute ${row.username} Unmuted via moderation panel`)
                          }
                          className="px-2 py-0.5 border border-[#2f2f39] hover:border-emerald-600 text-[11px] text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                        >
                          Unmute
                        </button>
                      )}
                      <button
                        type="button"
                        disabled={cmdBusy}
                        onClick={() => void runCmd(`/history ${row.username}`)}
                        className="px-2 py-0.5 border border-[#26262e] hover:border-zinc-500 text-[11px] text-zinc-400 hover:text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50"
                      >
                        History
                      </button>
                    </div>
                  </td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>

      <div className="text-[11px] text-zinc-500">
        Punishment records are sourced directly from the server overview API. Individual command audit records with actor labels are available in the Logs section.
      </div>

      <ConfirmDialog
        open={confirmBanDlg !== null}
        busy={cmdBusy}
        title={
          confirmBanDlg?.kind === 'kick'
            ? `Kick ${confirmBanDlg.username}`
            : confirmBanDlg?.kind === 'tempban'
              ? `Temporarily ban ${confirmBanDlg.username}`
              : confirmBanDlg?.kind === 'ban'
                ? `Permanently ban ${confirmBanDlg.username}`
                : ''
        }
        description="Confirm this moderation action. It executes immediately through the Rust command engine and is recorded in the audit log."
        confirmLabel={
          confirmBanDlg?.kind === 'kick'
            ? 'Kick Player'
            : confirmBanDlg?.kind === 'tempban'
              ? 'Apply Tempban'
              : 'Confirm Permanent Ban'
        }
        requireReason
        defaultReason={confirmBanDlg?.reason || ''}
        showDuration={confirmBanDlg?.kind === 'tempban'}
        defaultDuration={confirmBanDlg?.duration || '1d'}
        onCancel={() => setConfirmBanDlg(null)}
        onConfirm={(vals) => void handleConfirmedSanction(vals)}
      />
    </div>
  );
}
