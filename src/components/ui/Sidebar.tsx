import React from 'react';
import {
  Coins,
  LayoutDashboard,
  LogOut,
  ScrollText,
  Settings,
  ShieldAlert,
  Terminal,
  Users,
  X,
} from 'lucide-react';
import type { MeResponse, PlatformStatusResponse } from '../../types/aegis';

export type NavSection =
  | 'overview'
  | 'players'
  | 'economy'
  | 'console'
  | 'moderation'
  | 'logs'
  | 'settings';

export const NAV_ITEMS: {
  id: NavSection;
  label: string;
  icon: React.ComponentType<{ className?: string }>;
}[] = [
  { id: 'overview', label: 'Overview', icon: LayoutDashboard },
  { id: 'players', label: 'Players', icon: Users },
  { id: 'economy', label: 'Economy', icon: Coins },
  { id: 'console', label: 'Console', icon: Terminal },
  { id: 'moderation', label: 'Moderation', icon: ShieldAlert },
  { id: 'logs', label: 'Logs', icon: ScrollText },
  { id: 'settings', label: 'Settings', icon: Settings },
];

interface SidebarProps {
  activeSection: NavSection;
  onSelect: (section: NavSection) => void;
  platformStatus: PlatformStatusResponse | null;
  operator: MeResponse | null;
  activeSanctionCount: number;
  onlinePlayerCount: number | null;
  onSignOut: () => void;
  mobileOpen: boolean;
  onCloseMobile: () => void;
}

export function Sidebar({
  activeSection,
  onSelect,
  platformStatus,
  operator,
  activeSanctionCount,
  onlinePlayerCount,
  onSignOut,
  mobileOpen,
  onCloseMobile,
}: SidebarProps) {
  const isHealthy = Boolean(platformStatus?.rust_healthy);
  const isRunning = Boolean(platformStatus?.rust_running);

  const navContent = (
    <div className="flex h-full flex-col bg-[#101014] border-r border-[#24242b]">
      {/* Brand header */}
      <div className="flex items-center justify-between h-12 px-4 border-b border-[#24242b] shrink-0">
        <div className="flex items-center gap-2 min-w-0">
          <div className="w-2 h-5 bg-red-600 shrink-0" aria-hidden="true" />
          <div className="min-w-0">
            <div className="text-[13px] font-semibold tracking-wide text-zinc-100 leading-none">
              MOLDWARD
            </div>
            <div className="text-[10px] text-zinc-500 font-mono leading-none mt-1">
              Quarantine Ops
            </div>
          </div>
        </div>
        <button
          type="button"
          onClick={onCloseMobile}
          aria-label="Close navigation"
          className="lg:hidden p-1 text-zinc-400 hover:text-zinc-100 cursor-pointer"
        >
          <X className="w-4 h-4" />
        </button>
      </div>

      {/* Live server status strip */}
      <div className="px-4 py-2.5 border-b border-[#24242b] bg-[#0c0c0f] text-[11px] flex items-center justify-between gap-2 shrink-0">
        <span className="flex items-center gap-2 text-zinc-400">
          <span
            className={`w-1.5 h-1.5 rounded-full shrink-0 ${
              isHealthy ? 'bg-emerald-500' : isRunning ? 'bg-amber-500' : 'bg-red-500'
            }`}
          />
          <span className={isHealthy ? 'text-zinc-200 font-medium' : 'text-zinc-400'}>
            {isHealthy ? 'Online' : isRunning ? 'Starting' : 'Offline'}
          </span>
        </span>
        <span className="font-mono text-[10px] text-zinc-500 tabular-nums">
          {platformStatus?.rust_pid ? `PID ${platformStatus.rust_pid}` : 'No PID'}
        </span>
      </div>

      {/* Navigation links */}
      <nav className="flex-1 py-2 overflow-y-auto" aria-label="Main navigation">
        {NAV_ITEMS.map((item) => {
          const Icon = item.icon;
          const active = activeSection === item.id;
          const count =
            item.id === 'players' && onlinePlayerCount !== null
              ? onlinePlayerCount
              : item.id === 'moderation' && activeSanctionCount > 0
                ? activeSanctionCount
                : null;
          return (
            <button
              key={item.id}
              type="button"
              onClick={() => {
                onSelect(item.id);
                onCloseMobile();
              }}
              aria-current={active ? 'page' : undefined}
              className={`w-full flex items-center justify-between gap-2 px-4 py-2 text-[12.5px] transition-colors cursor-pointer whitespace-nowrap shrink-0 border-r-2 ${
                active
                  ? 'bg-[#1a1618] text-zinc-100 font-medium border-red-600'
                  : 'text-zinc-400 hover:bg-[#16161b] hover:text-zinc-200 border-transparent'
              }`}
            >
              <span className="flex items-center gap-2.5 min-w-0">
                <Icon
                  className={`w-3.5 h-3.5 shrink-0 ${
                    active ? 'text-red-500' : 'text-zinc-500'
                  }`}
                />
                <span>{item.label}</span>
              </span>
              {count !== null && (
                <span
                  className={`font-mono text-[10px] tabular-nums ${
                    item.id === 'moderation' && activeSanctionCount > 0
                      ? 'text-red-400'
                      : 'text-zinc-500'
                  }`}
                >
                  {count}
                </span>
              )}
            </button>
          );
        })}
      </nav>

      {/* Signed-in operator footer */}
      <div className="border-t border-[#24242b] p-3 bg-[#0e0e12] shrink-0">
        <div className="flex items-center justify-between gap-2">
          <div className="min-w-0">
            <div className="text-[12px] font-medium text-zinc-200 truncate">
              {operator?.card.username || 'Operator'}
            </div>
            <div className="text-[10px] text-zinc-500 font-mono truncate">
              {operator?.staff_priority !== null && operator?.staff_priority !== undefined
                ? `Staff P${operator.staff_priority}`
                : 'Staff'}
            </div>
          </div>
          <button
            type="button"
            onClick={onSignOut}
            title="Sign out"
            className="flex items-center gap-1.5 px-2 py-1 text-[11px] text-zinc-400 hover:text-red-300 border border-[#2a2a33] hover:border-red-800/70 bg-[#141418] rounded-[2px] cursor-pointer whitespace-nowrap shrink-0 transition-colors"
          >
            <LogOut className="w-3 h-3" />
            <span>Sign out</span>
          </button>
        </div>
      </div>
    </div>
  );

  return (
    <>
      {/* Desktop persistent sidebar */}
      <aside className="hidden lg:block w-52 shrink-0 sticky top-0 h-screen">
        {navContent}
      </aside>

      {/* Mobile slide-over drawer */}
      {mobileOpen && (
        <div className="fixed inset-0 z-50 lg:hidden flex">
          <div
            className="fixed inset-0 bg-black/70"
            onClick={onCloseMobile}
            aria-hidden="true"
          />
          <aside className="relative z-10 w-56 max-w-[80vw] h-full">
            {navContent}
          </aside>
        </div>
      )}
    </>
  );
}
