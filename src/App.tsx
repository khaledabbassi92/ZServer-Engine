import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import { Menu, RefreshCw } from 'lucide-react';
import {
  fetchAdminOverview,
  fetchCatalog,
  fetchCurrentOperator,
  fetchPlatformStatus,
  fetchWorldState,
  logoutSession,
  restoreSession,
} from './api/client';
import { LoginView } from './components/LoginView';
import { ConsolePage } from './components/pages/ConsolePage';
import { EconomyPage } from './components/pages/EconomyPage';
import { LogsPage } from './components/pages/LogsPage';
import { ModerationPage } from './components/pages/ModerationPage';
import { OverviewPage } from './components/pages/OverviewPage';
import { PlayersPage } from './components/pages/PlayersPage';
import { SettingsPage } from './components/pages/SettingsPage';
import { Sidebar, type NavSection } from './components/ui/Sidebar';
import { activePunishmentsOf } from './lib/adminUtils';
import type {
  AdminOverviewResponse,
  MeResponse,
  PlatformStatusResponse,
  RankDefinition,
  SessionResponse,
  WorldStateResponse,
} from './types/aegis';

const VALID_SECTIONS: NavSection[] = [
  'overview',
  'players',
  'economy',
  'console',
  'moderation',
  'logs',
  'settings',
];

function readInitialSection(): NavSection {
  const hash = window.location.hash.replace(/^#/, '').toLowerCase() as NavSection;
  return VALID_SECTIONS.includes(hash) ? hash : 'overview';
}

const SECTION_META: Record<NavSection, { title: string; description: string }> = {
  overview: {
    title: 'Overview',
    description: 'Live server status, world counters, online players, and recent activity.',
  },
  players: {
    title: 'Players',
    description: 'Search accounts, inspect profiles and permissions, manage ranks, and moderate players.',
  },
  economy: {
    title: 'Economy',
    description: 'Sector rules, persistent cash & item totals, quick cash adjustments, and market listings.',
  },
  console: {
    title: 'Console',
    description: 'Execute authorized server commands directly through the Rust AdminApi.',
  },
  moderation: {
    title: 'Moderation',
    description: 'Review active bans, mutes, warnings, and historical punishment records.',
  },
  logs: {
    title: 'Logs',
    description: 'Unified server, HTTP, supervisor, and administrator audit events.',
  },
  settings: {
    title: 'Settings',
    description: 'Server configuration, database health, storage info, and access diagnostics.',
  },
};

export default function App() {
  // Authentication is backed by an HttpOnly session cookie verified server-side.
  const [authChecking, setAuthChecking] = useState(true);
  const [authenticated, setAuthenticated] = useState(false);
  const [operator, setOperator] = useState<MeResponse | null>(null);
  const [activeSection, setActiveSection] = useState<NavSection>(readInitialSection);
  const [mobileNavOpen, setMobileNavOpen] = useState(false);
  const [autoRefresh, setAutoRefresh] = useState(true);
  const [refreshing, setRefreshing] = useState(false);
  const [pendingPlayerUsername, setPendingPlayerUsername] = useState<string | null>(null);

  const [platformStatus, setPlatformStatus] = useState<PlatformStatusResponse | null>(null);
  const [world, setWorld] = useState<WorldStateResponse | null>(null);
  const [catalogRanks, setCatalogRanks] = useState<RankDefinition[]>([]);
  const [overview, setOverview] = useState<AdminOverviewResponse | null>(null);
  const [adminError, setAdminError] = useState<string | null>(null);
  const sessionEpochRef = useRef(0);

  const loadPublicStatus = useCallback(async () => {
    const [plat, w] = await Promise.all([
      fetchPlatformStatus().catch(() => null),
      fetchWorldState().catch(() => null),
    ]);
    if (plat) setPlatformStatus(plat);
    if (w) setWorld(w);
  }, []);

  const loadPrivateData = useCallback(async () => {
    const epoch = sessionEpochRef.current;
    const [meRes, adminRes] = await Promise.allSettled([
      fetchCurrentOperator(),
      fetchAdminOverview(),
    ]);

    if (epoch !== sessionEpochRef.current) return;

    if (meRes.status === 'fulfilled') {
      setOperator(meRes.value);
    } else {
      const status = (meRes.reason as Error & { status?: number })?.status;
      if (status === 401) {
        setAuthenticated(false);
        setOperator(null);
        setOverview(null);
        setAdminError(null);
        return;
      }
      const msg =
        meRes.reason instanceof Error ? meRes.reason.message : 'Failed to verify active session';
      setAdminError(msg);
    }

    if (adminRes.status === 'fulfilled') {
      setOverview(adminRes.value);
      if (meRes.status === 'fulfilled') {
        setAdminError(null);
      }
    } else {
      const msg =
        adminRes.reason instanceof Error ? adminRes.reason.message : 'Failed to fetch admin overview';
      setAdminError(msg);
    }
  }, []);

  const refreshAll = useCallback(async () => {
    setRefreshing(true);
    try {
      await Promise.all([
        loadPublicStatus(),
        authenticated ? loadPrivateData() : Promise.resolve(),
      ]);
    } finally {
      setRefreshing(false);
    }
  }, [loadPublicStatus, loadPrivateData, authenticated]);

  // Restore session from HttpOnly cookie on page load / reload.
  useEffect(() => {
    let cancelled = false;
    const startEpoch = sessionEpochRef.current;

    const attemptRestore = async () => {
      const maxAttempts = 3;
      for (let attempt = 1; attempt <= maxAttempts; attempt++) {
        try {
          const session = await restoreSession();
          if (cancelled || sessionEpochRef.current !== startEpoch) return;
          if (session.authenticated && session.is_staff) {
            setAuthenticated(true);
            setOperator({
              card: session.card,
              is_staff: true,
              staff_priority: session.staff_priority,
            });
          }
          return;
        } catch (err) {
          if (cancelled || sessionEpochRef.current !== startEpoch) return;
          const status = (err as Error & { status?: number })?.status;
          // Authoritative auth rejection — go straight to LoginView without retrying.
          if (status === 401 || status === 403) {
            return;
          }
          // Transient Rust startup/restart error — wait briefly and retry before giving up.
          if (attempt < maxAttempts) {
            await new Promise((resolve) => window.setTimeout(resolve, attempt * 1000));
          }
        }
      }
    };

    void attemptRestore().finally(() => {
      if (!cancelled) setAuthChecking(false);
    });

    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    void loadPublicStatus();
    const timer = window.setInterval(() => {
      void loadPublicStatus();
    }, 10000);
    return () => window.clearInterval(timer);
  }, [loadPublicStatus]);

  useEffect(() => {
    if (!authenticated) return;
    void loadPrivateData();
    void fetchCatalog()
      .then((res) => {
        if (Array.isArray(res.ranks)) {
          setCatalogRanks(res.ranks);
        }
      })
      .catch(() => {
        // Fallback rank list in PlayersPage handles offline/unavailable catalog.
      });

    if (!autoRefresh) return;
    const timer = window.setInterval(() => {
      void loadPrivateData();
    }, 10000);
    return () => window.clearInterval(timer);
  }, [authenticated, autoRefresh, loadPrivateData]);

  // Keep active section synced with URL hash so reloads land on the same page.
  useEffect(() => {
    if (authenticated && window.location.hash !== `#${activeSection}`) {
      window.history.replaceState(null, '', `#${activeSection}`);
    }
  }, [authenticated, activeSection]);

  const activeSanctionCount = useMemo(() => {
    if (!overview) return 0;
    return overview.players.reduce((sum, p) => {
      const active = activePunishmentsOf(p).filter(
        (pu) => pu.punishment_type === 'perm_ban' || pu.punishment_type === 'temp_ban' || pu.punishment_type === 'mute',
      );
      return sum + active.length;
    }, 0);
  }, [overview]);

  function handleAuthenticated(session: SessionResponse) {
    sessionEpochRef.current += 1;
    setAuthenticated(true);
    setOperator({
      card: session.card,
      is_staff: true,
      staff_priority: session.staff_priority,
    });
    setActiveSection(readInitialSection());
    setAdminError(null);
  }

  async function handleSignOut() {
    sessionEpochRef.current += 1;
    try {
      await logoutSession();
    } catch {
      // Clear local UI state even if server is unreachable.
    }
    setAuthenticated(false);
    setOperator(null);
    setOverview(null);
    setAdminError(null);
    setMobileNavOpen(false);
  }

  function handleNavigate(section: NavSection, selectUsername?: string) {
    if (selectUsername) {
      setPendingPlayerUsername(selectUsername);
    }
    setActiveSection(section);
  }

  if (authChecking) {
    return (
      <div className="min-h-screen bg-[#0c0c0e] text-zinc-400 flex items-center justify-center p-4 text-[12px] font-mono">
        Checking session...
      </div>
    );
  }

  if (!authenticated) {
    return (
      <LoginView
        platformStatus={platformStatus}
        onAuthenticated={handleAuthenticated}
      />
    );
  }

  const meta = SECTION_META[activeSection];

  return (
    <div className="min-h-screen bg-[#0c0c0e] text-zinc-200 flex">
      <Sidebar
        activeSection={activeSection}
        onSelect={(section) => handleNavigate(section)}
        platformStatus={platformStatus}
        operator={operator}
        activeSanctionCount={activeSanctionCount}
        onlinePlayerCount={world ? world.snapshot.players.length : null}
        onSignOut={() => void handleSignOut()}
        mobileOpen={mobileNavOpen}
        onCloseMobile={() => setMobileNavOpen(false)}
      />

      <div className="flex-1 min-w-0 flex flex-col">
        {/* Compact top utility bar */}
        <header className="sticky top-0 z-20 h-12 bg-[#101014] border-b border-[#24242b] px-4 flex items-center justify-between gap-3 shrink-0">
          <div className="flex items-center gap-3 min-w-0">
            <button
              type="button"
              onClick={() => setMobileNavOpen(true)}
              aria-label="Open navigation menu"
              className="lg:hidden p-1 text-zinc-400 hover:text-zinc-100 cursor-pointer shrink-0"
            >
              <Menu className="w-4 h-4" />
            </button>
            <div className="min-w-0 flex items-baseline gap-2.5">
              <h1 className="text-[14px] font-semibold text-zinc-100 whitespace-nowrap">
                {meta.title}
              </h1>
              <span className="hidden md:inline text-[11.5px] text-zinc-500 truncate">
                {meta.description}
              </span>
            </div>
          </div>

          <div className="flex items-center gap-2 shrink-0">
            <button
              type="button"
              onClick={() => setAutoRefresh((prev) => !prev)}
              className={`px-2.5 py-1 text-[11px] font-mono border rounded-[2px] cursor-pointer whitespace-nowrap transition-colors ${
                autoRefresh
                  ? 'border-red-900/70 bg-[#1a1315] text-red-300'
                  : 'border-[#2a2a33] bg-[#141418] text-zinc-400 hover:text-zinc-200'
              }`}
              title="Toggle 10-second auto-refresh"
            >
              Auto: {autoRefresh ? 'ON' : 'OFF'}
            </button>
            <button
              type="button"
              disabled={refreshing}
              onClick={() => void refreshAll()}
              className="flex items-center gap-1.5 px-2.5 py-1 text-[11.5px] border border-[#2c2c35] bg-[#16161c] hover:border-zinc-500 text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
            >
              <RefreshCw className={`w-3 h-3 ${refreshing ? 'animate-spin' : ''}`} />
              <span className="hidden sm:inline">Refresh</span>
            </button>
          </div>
        </header>

        {/* Active section content */}
        <main className="flex-1 p-4 lg:p-5 min-w-0">
          {activeSection === 'overview' && (
            <OverviewPage
              platformStatus={platformStatus}
              world={world}
              overview={overview}
              adminError={adminError}
              onNavigate={handleNavigate}
            />
          )}

          {activeSection === 'players' && (
            <PlayersPage
              overview={overview}
              world={world}
              catalogRanks={catalogRanks}
              error={adminError}
              initialUsername={pendingPlayerUsername}
              onClearInitialUsername={() => setPendingPlayerUsername(null)}
              onRefresh={refreshAll}
            />
          )}

          {activeSection === 'economy' && (
            <EconomyPage onRefresh={refreshAll} />
          )}

          {activeSection === 'console' && (
            <ConsolePage onAfterCommand={() => loadPrivateData()} />
          )}

          {activeSection === 'moderation' && (
            <ModerationPage
              overview={overview}
              error={adminError}
              onInspectPlayer={(username) => handleNavigate('players', username)}
              onRefresh={refreshAll}
            />
          )}

          {activeSection === 'logs' && <LogsPage overview={overview} />}

          {activeSection === 'settings' && (
            <SettingsPage
              operator={operator}
              platformStatus={platformStatus}
              world={world}
              overview={overview}
              adminError={adminError}
              onRefresh={refreshAll}
            />
          )}
        </main>
      </div>
    </div>
  );
}
