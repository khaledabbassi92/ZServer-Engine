import React, { useMemo } from 'react';
import { ArrowRight } from 'lucide-react';
import { fmtTimeOnly, fmtUptime } from '../../lib/adminUtils';
import type {
  AdminOverviewResponse,
  PlatformStatusResponse,
  WorldStateResponse,
} from '../../types/aegis';
import type { NavSection } from '../ui/Sidebar';
import { Notice } from '../ui/Notice';

interface OverviewPageProps {
  platformStatus: PlatformStatusResponse | null;
  world: WorldStateResponse | null;
  overview: AdminOverviewResponse | null;
  adminError: string | null;
  onNavigate: (section: NavSection, selectUsername?: string) => void;
}

export function OverviewPage({
  platformStatus,
  world,
  overview,
  adminError,
  onNavigate,
}: OverviewPageProps) {
  const rustHealthy = Boolean(platformStatus?.rust_healthy);
  const rustRunning = Boolean(platformStatus?.rust_running);
  const onlinePlayers = world?.snapshot.players ?? [];
  const maxPlayers = world?.max_players ?? null;

  const statusLabel = rustHealthy ? 'Online' : rustRunning ? 'Starting' : 'Offline';
  const statusColor = rustHealthy
    ? 'text-emerald-400'
    : rustRunning
      ? 'text-amber-400'
      : 'text-red-400';

  const recentActivity = useMemo(() => {
    const items: { id: string; time: string; source: string; summary: string; ok: boolean }[] = [];
    for (const audit of (overview?.command_audits ?? []).slice(0, 8)) {
      items.push({
        id: `audit-${audit.id}`,
        time: fmtTimeOnly(audit.created_at),
        source: audit.actor_label,
        summary: `${audit.raw_command} — ${audit.outcome_summary || (audit.succeeded ? 'OK' : 'Failed')}`,
        ok: audit.succeeded,
      });
    }
    const tailLogs = (platformStatus?.logs ?? []).slice(-6).reverse();
    tailLogs.forEach((line, idx) => {
      const isoMatch = line.match(/\d{4}-\d{2}-\d{2}[T ](\d{2}:\d{2}:\d{2})/);
      const isErr = /\b(error|fatal|panic|failed|500|403|401)\b/i.test(line);
      items.push({
        id: `log-${idx}`,
        time: isoMatch ? isoMatch[1] : '—',
        source: 'server',
        summary: line.length > 140 ? `${line.slice(0, 140)}…` : line,
        ok: !isErr,
      });
    });
    return items.slice(0, 12);
  }, [overview, platformStatus]);

  const worldRows: [string, string][] = world
    ? [
        ['Server ID', world.server_id],
        ['Display Name', world.display_name],
        ['Region / Mode', `${world.region} / ${world.mode}`],
        ['Map', world.map_name],
        [
          world.snapshot.open_sector_mode ? 'Threat Level' : 'Wave',
          world.snapshot.open_sector_mode
            ? `Level ${world.snapshot.threat_level ?? Math.max(1, world.snapshot.wave_number)}`
            : `#${world.snapshot.wave_number}`,
        ],
        [
          'Loop Mode',
          world.snapshot.open_sector_mode
            ? 'Open Sector'
            : world.snapshot.phase.replace('_', ' '),
        ],
        ['Difficulty', world.snapshot.difficulty.replace('_', ' ')],
        ['Active Infected', String(world.snapshot.alive_zombies)],
        ['Pending Spawns', String(world.snapshot.pending_spawns)],
        ['XP Multiplier', `${world.global_xp_multiplier}x`],
        ...(world.sector
          ? ([
              [
                'Sector',
                `${world.sector.safe_zone ? 'Safe Zone' : 'Quarantine'} (T${world.sector.sector_tier})`,
              ],
              ['Loot Multiplier', `${world.sector.loot_multiplier.toFixed(2)}x`],
              [
                'Death Loss (Carried / Bag)',
                `${Math.round((world.sector.death_carried_loss_pct ?? 0.4) * 100)}% / ${Math.round((world.sector.death_bag_loss_pct ?? 0.35) * 100)}%`,
              ],
              ['Supply Crates', String(world.snapshot.supply_crates?.length ?? 0)],
              [
                'Extract Zone',
                world.snapshot.extract_zone
                  ? `(${Math.round(world.snapshot.extract_zone.x)}, ${Math.round(world.snapshot.extract_zone.z)}) r=${Math.round(world.snapshot.extract_radius ?? 8)}m`
                  : 'Anywhere',
              ],
            ] as [string, string][])
          : []),
      ]
    : [];

  return (
    <div className="flex flex-col gap-4">
      {adminError && (
        <Notice tone="error" title="Overview API error">
          {adminError}
        </Notice>
      )}

      {!rustHealthy && (
        <Notice tone="warn" title="Rust server unavailable">
          Live world state and player commands will resume once the Rust backend responds to health checks.
        </Notice>
      )}

      {/* Primary status strip */}
      <div className="grid grid-cols-2 md:grid-cols-4 border border-[#24242b] bg-[#121216] divide-y md:divide-y-0 md:divide-x divide-[#24242b]">
        <div className="px-4 py-3">
          <div className="text-[11px] text-zinc-500">Server Status</div>
          <div className={`text-[15px] font-semibold mt-0.5 flex items-center gap-2 ${statusColor}`}>
            <span
              className={`w-1.5 h-1.5 rounded-full ${
                rustHealthy ? 'bg-emerald-500' : rustRunning ? 'bg-amber-500' : 'bg-red-500'
              }`}
            />
            {statusLabel}
          </div>
          <div className="text-[10.5px] font-mono text-zinc-500 mt-0.5">
            {platformStatus?.http_bind || '127.0.0.1:8090'}
          </div>
        </div>

        <div className="px-4 py-3">
          <div className="text-[11px] text-zinc-500">Uptime</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {platformStatus ? fmtUptime(platformStatus.uptime_secs) : '—'}
          </div>
          <div className="text-[10.5px] font-mono text-zinc-500 mt-0.5">
            PID {platformStatus?.rust_pid ?? '—'}
          </div>
        </div>

        <div className="px-4 py-3">
          <div className="text-[11px] text-zinc-500">Players Online</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {world ? `${onlinePlayers.length} / ${maxPlayers ?? '—'}` : '—'}
          </div>
          <div className="text-[10.5px] text-zinc-500 mt-0.5 tabular-nums">
            {overview ? `${overview.players.length} registered accounts` : 'Accounts unavailable'}
          </div>
        </div>

        <div className="px-4 py-3">
          <div className="text-[11px] text-zinc-500">Tick Rate</div>
          <div className="text-[15px] font-semibold font-mono tabular-nums text-zinc-100 mt-0.5">
            {world ? `${world.tick_rate_hz} Hz` : '—'}
          </div>
          <div className="text-[10.5px] font-mono text-zinc-500 mt-0.5 tabular-nums">
            {world ? `Tick #${world.snapshot.tick}` : 'World offline'}
          </div>
        </div>
      </div>

      {/* Main two-column operational layout */}
      <div className="grid grid-cols-1 xl:grid-cols-12 gap-4 items-start">
        {/* Left: World & Online Players */}
        <div className="xl:col-span-5 flex flex-col gap-4">
          <section className="border border-[#24242b] bg-[#121216]">
            <div className="px-3.5 py-2.5 border-b border-[#24242b] flex items-center justify-between">
              <h2 className="text-[12px] font-semibold text-zinc-200">World Information</h2>
              <button
                type="button"
                onClick={() => onNavigate('settings')}
                className="text-[11px] text-zinc-400 hover:text-zinc-200 flex items-center gap-1 cursor-pointer whitespace-nowrap"
              >
                Config <ArrowRight className="w-3 h-3" />
              </button>
            </div>
            {world ? (
              <dl className="divide-y divide-[#1d1d23]">
                {worldRows.map(([label, value]) => (
                  <div
                    key={label}
                    className="px-3.5 py-1.5 flex items-center justify-between gap-4 text-[12px]"
                  >
                    <dt className="text-zinc-500 shrink-0">{label}</dt>
                    <dd className="text-zinc-200 font-mono text-[11.5px] tabular-nums text-right truncate">
                      {value}
                    </dd>
                  </div>
                ))}
              </dl>
            ) : (
              <div className="px-3.5 py-6 text-[12px] text-zinc-500 text-center">
                No live world state available from /api/v1/world.
              </div>
            )}
          </section>

          <section className="border border-[#24242b] bg-[#121216]">
            <div className="px-3.5 py-2.5 border-b border-[#24242b] flex items-center justify-between">
              <h2 className="text-[12px] font-semibold text-zinc-200">
                Online Players ({world ? onlinePlayers.length : '—'})
              </h2>
              <button
                type="button"
                onClick={() => onNavigate('players')}
                className="text-[11px] text-red-400 hover:text-red-300 flex items-center gap-1 cursor-pointer whitespace-nowrap"
              >
                Manage players <ArrowRight className="w-3 h-3" />
              </button>
            </div>

            {!world ? (
              <div className="px-3.5 py-6 text-[12px] text-zinc-500 text-center">
                Waiting for world snapshot.
              </div>
            ) : onlinePlayers.length === 0 ? (
              <div className="px-3.5 py-6 text-[12px] text-zinc-500 text-center">
                No players currently connected.
              </div>
            ) : (
              <div className="overflow-x-auto">
                <table className="w-full text-left border-collapse text-[12px]">
                  <thead className="bg-[#0e0e12] border-b border-[#24242b] text-[10.5px] text-zinc-500">
                    <tr>
                      <th className="px-3.5 py-2 font-medium">Player</th>
                      <th className="px-3 py-2 font-medium text-right">Lvl</th>
                      <th className="px-3 py-2 font-medium text-right">HP</th>
                      <th className="px-3.5 py-2 font-medium">Weapon</th>
                    </tr>
                  </thead>
                  <tbody className="divide-y divide-[#1d1d23]">
                    {onlinePlayers.slice(0, 8).map((p) => (
                      <tr
                        key={p.account_id}
                        onClick={() => onNavigate('players', p.username)}
                        className="hover:bg-[#18181f] cursor-pointer transition-colors"
                      >
                        <td className="px-3.5 py-2 text-zinc-100 font-medium">{p.username}</td>
                        <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                          {p.level}
                        </td>
                        <td className="px-3 py-2 font-mono tabular-nums text-right text-zinc-300">
                          {p.alive ? `${Math.round(p.hp)}/${Math.round(p.max_hp)}` : 'DOWN'}
                        </td>
                        <td className="px-3.5 py-2 font-mono text-[11px] text-zinc-400">
                          {p.equipped_weapon || '—'}
                        </td>
                      </tr>
                    ))}
                  </tbody>
                </table>
              </div>
            )}
          </section>
        </div>

        {/* Right: Recent Activity */}
        <section className="xl:col-span-7 border border-[#24242b] bg-[#121216]">
          <div className="px-3.5 py-2.5 border-b border-[#24242b] flex items-center justify-between gap-2">
            <h2 className="text-[12px] font-semibold text-zinc-200">Recent Activity</h2>
            <div className="flex items-center gap-3">
              <button
                type="button"
                onClick={() => onNavigate('console')}
                className="text-[11px] text-zinc-400 hover:text-zinc-200 cursor-pointer whitespace-nowrap"
              >
                Open console
              </button>
              <button
                type="button"
                onClick={() => onNavigate('logs')}
                className="text-[11px] text-red-400 hover:text-red-300 flex items-center gap-1 cursor-pointer whitespace-nowrap"
              >
                All logs <ArrowRight className="w-3 h-3" />
              </button>
            </div>
          </div>

          {recentActivity.length === 0 ? (
            <div className="px-3.5 py-8 text-[12px] text-zinc-500 text-center">
              No recent command audits or server log entries.
            </div>
          ) : (
            <div className="overflow-x-auto">
              <table className="w-full text-left border-collapse text-[12px]">
                <thead className="bg-[#0e0e12] border-b border-[#24242b] text-[10.5px] text-zinc-500">
                  <tr>
                    <th className="px-3.5 py-2 font-medium w-20">Time</th>
                    <th className="px-3 py-2 font-medium w-28">Source</th>
                    <th className="px-3.5 py-2 font-medium">Event</th>
                  </tr>
                </thead>
                <tbody className="divide-y divide-[#1d1d23]">
                  {recentActivity.map((item) => (
                    <tr key={item.id} className="hover:bg-[#17171d]">
                      <td className="px-3.5 py-2 font-mono text-[11px] tabular-nums text-zinc-500 whitespace-nowrap align-top">
                        {item.time}
                      </td>
                      <td className="px-3 py-2 font-mono text-[11px] text-zinc-400 whitespace-nowrap align-top">
                        {item.source}
                      </td>
                      <td
                        className={`px-3.5 py-2 font-mono text-[11.5px] break-words ${
                          item.ok ? 'text-zinc-300' : 'text-red-300'
                        }`}
                      >
                        {item.summary}
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
