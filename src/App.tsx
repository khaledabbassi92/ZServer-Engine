import React, { useCallback, useEffect, useState } from 'react';
import {
  fetchAdminOverview,
  fetchCurrentOperator,
  fetchPlatformStatus,
  fetchWorldState,
} from './api/client';
import { DatabaseView } from './components/DatabaseView';
import { LoginView } from './components/LoginView';
import { LogsView } from './components/LogsView';
import { StatusView } from './components/StatusView';
import { TerminalView } from './components/TerminalView';
import type {
  AdminOverviewResponse,
  AuthResponse,
  MeResponse,
  PlatformStatusResponse,
  WorldStateResponse,
} from './types/aegis';

type ActiveTab = 'status' | 'database' | 'terminal' | 'logs';

export default function App() {
  // Security rule: keep Bearer session token strictly in React memory.
  const [token, setToken] = useState<string | null>(null);
  const [operator, setOperator] = useState<MeResponse | null>(null);
  const [activeTab, setActiveTab] = useState<ActiveTab>('database');
  const [autoRefresh, setAutoRefresh] = useState(true);

  const [platformStatus, setPlatformStatus] = useState<PlatformStatusResponse | null>(null);
  const [world, setWorld] = useState<WorldStateResponse | null>(null);
  const [overview, setOverview] = useState<AdminOverviewResponse | null>(null);
  const [adminError, setAdminError] = useState<string | null>(null);

  const loadPublicStatus = useCallback(async () => {
    const [plat, w] = await Promise.all([
      fetchPlatformStatus().catch(() => null),
      fetchWorldState().catch(() => null),
    ]);
    if (plat) setPlatformStatus(plat);
    if (w) setWorld(w);
  }, []);

  const loadPrivateData = useCallback(async (activeToken: string) => {
    try {
      const [me, admin] = await Promise.all([
        fetchCurrentOperator(activeToken),
        fetchAdminOverview(activeToken),
      ]);
      setOperator(me);
      setOverview(admin);
      setAdminError(null);
    } catch (err) {
      const msg = err instanceof Error ? err.message : 'Failed to fetch admin overview';
      setAdminError(msg);
      const status = (err as Error & { status?: number })?.status;
      if (
        status === 401 ||
        msg.toLowerCase().includes('expired') ||
        msg.toLowerCase().includes('invalid token')
      ) {
        setToken(null);
        setOperator(null);
        setOverview(null);
      }
    }
  }, []);

  useEffect(() => {
    void loadPublicStatus();
    const timer = window.setInterval(() => {
      void loadPublicStatus();
    }, 10000);
    return () => window.clearInterval(timer);
  }, [loadPublicStatus]);

  useEffect(() => {
    if (!token) return;
    void loadPrivateData(token);
    if (!autoRefresh) return;
    const timer = window.setInterval(() => {
      void loadPrivateData(token);
    }, 10000);
    return () => window.clearInterval(timer);
  }, [token, autoRefresh, loadPrivateData]);

  function handleAuthenticated(auth: AuthResponse, staffPriority: number) {
    setToken(auth.token);
    setOperator({
      card: auth.card,
      is_staff: true,
      staff_priority: staffPriority,
    });
    setActiveTab('status');
    setAdminError(null);
  }

  function handleSignOut() {
    setToken(null);
    setOperator(null);
    setOverview(null);
    setAdminError(null);
  }

  if (!token) {
    return (
      <LoginView
        platformStatus={platformStatus}
        onAuthenticated={handleAuthenticated}
      />
    );
  }

  const tabs: { id: ActiveTab; label: string }[] = [
    { id: 'status', label: 'Status' },
    { id: 'database', label: 'Database' },
    { id: 'terminal', label: 'Terminal' },
    { id: 'logs', label: 'Logs' },
  ];

  return (
    <div className="min-h-screen bg-[#050507] text-zinc-100 flex flex-col">
      <header className="sticky top-0 z-20 border-b border-zinc-800 bg-[#050507]/95">
        <div className="max-w-6xl mx-auto px-4 h-14 flex items-center justify-between gap-4">
          <div className="flex items-center gap-4 min-w-0">
            <span className="font-display italic font-bold text-2xl uppercase text-white whitespace-nowrap">
              Aegis <span className="text-red-500">Ops</span>
            </span>
            <nav className="flex items-center gap-1 overflow-x-auto">
              {tabs.map((tab) => (
                <button
                  key={tab.id}
                  type="button"
                  onClick={() => setActiveTab(tab.id)}
                  className={`px-3 py-1.5 text-xs uppercase tracking-wider border cursor-pointer whitespace-nowrap shrink-0 transition-colors ${
                    activeTab === tab.id
                      ? 'bg-red-600 border-red-600 text-white font-semibold'
                      : 'border-transparent text-zinc-400 hover:text-white hover:border-zinc-800'
                  }`}
                >
                  {tab.label}
                </button>
              ))}
            </nav>
          </div>

          <div className="flex items-center gap-3 shrink-0 text-xs">
            <span className="hidden md:inline text-zinc-500 whitespace-nowrap">
              RUST:{' '}
              <span className={platformStatus?.rust_healthy ? 'text-red-400' : 'text-zinc-400'}>
                {platformStatus?.rust_healthy ? 'OK' : 'DOWN'}
              </span>
            </span>
            <span className="hidden sm:inline text-zinc-300 whitespace-nowrap">
              {operator?.card.username}
            </span>
            <button
              type="button"
              onClick={handleSignOut}
              className="px-2.5 py-1 border border-zinc-700 hover:border-red-500 text-zinc-300 text-[11px] uppercase cursor-pointer whitespace-nowrap"
            >
              Sign Out
            </button>
          </div>
        </div>
      </header>

      <main className="flex-1 max-w-6xl w-full mx-auto px-4 py-6">
        {activeTab === 'status' && (
          <StatusView
            token={token}
            platformStatus={platformStatus}
            world={world}
            onRefresh={async () => {
              await Promise.all([loadPublicStatus(), loadPrivateData(token)]);
            }}
          />
        )}

        {activeTab === 'database' && (
          <DatabaseView
            token={token}
            overview={overview}
            error={adminError}
            autoRefresh={autoRefresh}
            onToggleAutoRefresh={() => setAutoRefresh((prev) => !prev)}
            onFetchNow={() => loadPrivateData(token)}
          />
        )}

        {activeTab === 'terminal' && (
          <TerminalView
            token={token}
            onAfterCommand={() => loadPrivateData(token)}
          />
        )}

        {activeTab === 'logs' && <LogsView token={token} />}
      </main>
    </div>
  );
}
