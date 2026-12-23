import React, { useState } from 'react';
import { loginOperator, verifyStaff } from '../api/client';
import type { AuthResponse, PlatformStatusResponse } from '../types/aegis';

interface LoginViewProps {
  platformStatus: PlatformStatusResponse | null;
  onAuthenticated: (auth: AuthResponse, staffPriority: number) => void;
}

export function LoginView({ platformStatus, onAuthenticated }: LoginViewProps) {
  const [username, setUsername] = useState('');
  const [password, setPassword] = useState('');
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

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
    <div className="min-h-screen bg-[#050507] text-zinc-100 flex items-center justify-center px-4 py-10">
      <div className="w-full max-w-sm border border-zinc-800 bg-[#0b0b0f]">
        <div className="px-6 py-5 border-b border-zinc-800 flex items-baseline justify-between gap-4">
          <div>
            <h1 className="text-3xl font-bold uppercase text-white leading-none">
              Aegis <span className="text-red-500">Ops</span>
            </h1>
            <p className="text-[11px] text-zinc-500 mt-1">Staff Login</p>
          </div>
          <span
            className={`text-[11px] font-semibold uppercase ${
              platformStatus?.rust_healthy ? 'text-red-400' : 'text-zinc-500'
            }`}
          >
            {platformStatus?.rust_healthy ? 'RUST UP' : 'RUST WAIT'}
          </span>
        </div>

        <form onSubmit={(e) => void handleSubmit(e)} className="p-6 flex flex-col gap-4">
          <label className="flex flex-col gap-1.5 text-xs">
            <span className="text-zinc-400 uppercase tracking-wider text-[11px]">Username</span>
            <input
              type="text"
              autoComplete="username"
              value={username}
              onChange={(e) => setUsername(e.target.value)}
              placeholder="Admin username"
              autoFocus
              className="bg-[#050507] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-2 text-xs text-zinc-100"
            />
          </label>

          <label className="flex flex-col gap-1.5 text-xs">
            <span className="text-zinc-400 uppercase tracking-wider text-[11px]">Password</span>
            <input
              type="password"
              autoComplete="current-password"
              value={password}
              onChange={(e) => setPassword(e.target.value)}
              placeholder="Password"
              className="bg-[#050507] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-2 text-xs text-zinc-100"
            />
          </label>

          {error && (
            <div className="border border-red-700 bg-red-950/40 px-3 py-2 text-xs text-red-200">
              {error}
            </div>
          )}

          <button
            type="submit"
            disabled={busy}
            className="w-full py-2.5 bg-red-600 hover:bg-red-500 disabled:opacity-50 text-white text-xs font-semibold uppercase tracking-widest cursor-pointer transition-colors"
          >
            {busy ? 'Signing In...' : 'Sign In'}
          </button>

          <div className="text-[11px] text-zinc-500 leading-relaxed pt-2 border-t border-zinc-900">
            Accounts are authenticated by the Rust server and initialized from{' '}
            <span className="text-zinc-300">
              {platformStatus?.admin_config_path || 'config/admin.toml'}
            </span>
            . Tokens stay in memory only.
          </div>
        </form>
      </div>
    </div>
  );
}
