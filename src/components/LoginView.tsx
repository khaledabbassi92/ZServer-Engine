import React, { useState } from 'react';
import { loginOperator, verifyStaff } from '../api/client';
import type { AuthResponse, PlatformStatusResponse } from '../types/aegis';
import { Notice } from './ui/Notice';

interface LoginViewProps {
  platformStatus: PlatformStatusResponse | null;
  onAuthenticated: (auth: AuthResponse, staffPriority: number) => void;
}

export function LoginView({ platformStatus, onAuthenticated }: LoginViewProps) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const rustHealthy = Boolean(platformStatus?.rust_healthy);
  const rustRunning = Boolean(platformStatus?.rust_running);

  async function handleSubmit(e: React.FormEvent) {
    e.preventDefault();
    setError(null);
    const cleanUser = username.trim();
    if (!cleanUser || !password) {
      setError('Enter both username and password.');
      return;
    }

    setBusy(true);
    try {
      const auth = await loginOperator(cleanUser, password);
      const staffCheck = await verifyStaff(auth.token).catch((err: unknown) => {
        const msg = err instanceof Error ? err.message : 'Not a staff account';
        throw new Error(msg.toLowerCase().includes('staff') ? 'Not a staff account.' : msg);
      });

      if (!staffCheck.authorized) {
        throw new Error('Not a staff account.');
      }

      onAuthenticated(auth, staffCheck.staff_priority);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Authentication failed.');
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className="min-h-screen bg-[#0c0c0e] text-zinc-200 flex items-center justify-center p-4">
      <div className="w-full max-w-sm bg-[#121216] border border-[#26262e] rounded-[3px]">
        <div className="px-5 py-4 border-b border-[#24242b] flex items-center justify-between gap-3">
          <div className="flex items-center gap-2.5">
            <div className="w-2 h-6 bg-red-600 shrink-0" aria-hidden="true" />
            <div>
              <h1 className="text-[15px] font-semibold text-zinc-100 leading-none">
                Aegis Ops
              </h1>
              <p className="text-[11px] text-zinc-500 mt-1">ZServer-Engine Staff Console</p>
            </div>
          </div>
          <span className="flex items-center gap-1.5 text-[11px] text-zinc-400">
            <span
              className={`w-1.5 h-1.5 rounded-full ${
                rustHealthy ? 'bg-emerald-500' : rustRunning ? 'bg-amber-500' : 'bg-red-500'
              }`}
            />
            {rustHealthy ? 'Online' : rustRunning ? 'Starting' : 'Offline'}
          </span>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="p-5 flex flex-col gap-3.5">
          {!rustHealthy && (
            <Notice tone="warn">
              Rust server is currently unreachable. Start the server before signing in.
            </Notice>
          )}

          <label className="flex flex-col gap-1 text-[11.5px]">
            <span className="text-zinc-300 font-medium">Username</span>
            <input
              type="text"
              autoComplete="username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder="Staff username"
              autoFocus
              className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-3 py-2 text-[12.5px] text-zinc-100 rounded-[2px]"
            />
          </label>

          <label className="flex flex-col gap-1 text-[11.5px]">
            <span className="text-zinc-300 font-medium">Password</span>
            <input
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="Password"
              className="bg-[#0c0c0e] border border-[#2c2c35] focus:border-red-600 focus:outline-none px-3 py-2 text-[12.5px] text-zinc-100 rounded-[2px]"
            />
          </label>

          {error && <Notice tone="error">{error}</Notice>}

          <button
            type="submit"
            disabled={busy}
            className="w-full py-2 bg-red-700 hover:bg-red-600 disabled:opacity-50 text-white text-[12.5px] font-medium rounded-[2px] cursor-pointer transition-colors"
          >
            {busy ? 'Authenticating...' : 'Sign In'}
          </button>

          <p className="text-[11px] text-zinc-500 leading-relaxed pt-2 border-t border-[#202026]">
            Authenticated directly by the Rust server using accounts configured in{' '}
            <span className="font-mono text-zinc-400">
              {platformStatus?.admin_config_path || 'config/admin.toml'}
            </span>
            . Session tokens remain in memory only.
          </p>
        </form>
      </div>
    </div>
  );
}
