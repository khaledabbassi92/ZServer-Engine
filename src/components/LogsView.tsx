import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { downloadPlatformLog, fetchPlatformLogs } from '../api/client';
import type { PlatformLogsResponse } from '../types/aegis';

interface LogsViewProps {
  token: string;
}

type LogSource = 'all' | 'http' | 'rust' | 'supervisor';

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function LogsView({ token }: LogsViewProps) {
  const [source, setSource] = useState<LogSource>('all');
  const [limit, setLimit] = useState(160);
  const [filter, setFilter] = useState('');
  const [data, setData] = useState<PlatformLogsResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);

  const load = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      const res = await fetchPlatformLogs(token, source, limit);
      setData(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to load persisted logs');
    } finally {
      setBusy(false);
    }
  }, [token, source, limit]);

  useEffect(() => {
    void load();
  }, [load]);

  const visibleLines = useMemo(() => {
    const entries = data?.entries ?? [];
    const q = filter.trim().toLowerCase();
    if (!q) return entries;
    return entries.filter((line) => line.toLowerCase().includes(q));
  }, [data, filter]);

  async function handleDownload(kind: 'http' | 'rust') {
    setError(null);
    try {
      await downloadPlatformLog(token, kind);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Download failed');
    }
  }

  async function handleCopy() {
    const text = visibleLines.join('\n');
    try {
      await navigator.clipboard.writeText(text);
    } catch {
      const ta = document.createElement('textarea');
      ta.value = text;
      document.body.appendChild(ta);
      ta.select();
      document.execCommand('copy');
      document.body.removeChild(ta);
    }
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1600);
  }

  return (
    <div className="flex flex-col gap-4">
      <div className="flex flex-wrap items-center justify-between gap-3 border-b border-zinc-800 pb-3">
        <div>
          <h2 className="text-2xl font-bold uppercase text-white">Server-Side Logs</h2>
          <p className="text-[11px] text-zinc-500">
            Stored locally on disk in{' '}
            <span className="text-zinc-300">{data?.log_dir || 'data/logs'}</span> (
            http-access.log: {formatBytes(data?.http_size_bytes ?? 0)}, rust-server.log:{' '}
            {formatBytes(data?.rust_size_bytes ?? 0)}). Tokens &amp; passwords are never logged.
          </p>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <button
            type="button"
            onClick={() => void handleDownload('http')}
            className="px-3 py-1.5 text-xs uppercase border border-zinc-700 bg-[#0b0b0f] hover:border-red-500 text-zinc-200 cursor-pointer"
          >
            Download HTTP Log
          </button>
          <button
            type="button"
            onClick={() => void handleDownload('rust')}
            className="px-3 py-1.5 text-xs uppercase border border-zinc-700 bg-[#0b0b0f] hover:border-red-500 text-zinc-200 cursor-pointer"
          >
            Download Rust Log
          </button>
          <button
            type="button"
            onClick={() => void load()}
            disabled={busy}
            className="px-3 py-1.5 text-xs uppercase bg-red-600 hover:bg-red-500 text-white font-semibold cursor-pointer disabled:opacity-50"
          >
            {busy ? 'Loading...' : 'Refresh Logs'}
          </button>
        </div>
      </div>

      {error && (
        <div className="border border-red-700 bg-red-950/40 px-4 py-2.5 text-xs text-red-200">
          {error}
        </div>
      )}

      <div className="flex flex-wrap items-center justify-between gap-3">
        <div className="flex flex-wrap gap-1">
          {(['all', 'http', 'rust', 'supervisor'] as LogSource[]).map((s) => (
            <button
              key={s}
              type="button"
              onClick={() => setSource(s)}
              className={`px-3 py-1.5 text-xs uppercase border cursor-pointer ${
                source === s
                  ? 'bg-red-600 border-red-600 text-white font-semibold'
                  : 'bg-[#0b0b0f] border-zinc-800 text-zinc-400 hover:text-zinc-100'
              }`}
            >
              {s}
            </button>
          ))}
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <select
            value={limit}
            onChange={(e) => setLimit(Number(e.target.value))}
            className="bg-[#0b0b0f] border border-zinc-800 px-2.5 py-1.5 text-xs text-zinc-200"
          >
            <option value={80}>Last 80</option>
            <option value={160}>Last 160</option>
            <option value={300}>Last 300</option>
            <option value={500}>Last 500</option>
          </select>
          <input
            type="text"
            value={filter}
            onChange={(e) => setFilter(e.target.value)}
            placeholder="Filter text..."
            className="bg-[#0b0b0f] border border-zinc-800 focus:border-red-500 focus:outline-none px-3 py-1.5 text-xs text-zinc-100 w-48"
          />
          <button
            type="button"
            onClick={() => void handleCopy()}
            className="px-3 py-1.5 text-xs uppercase border border-zinc-700 bg-[#0b0b0f] text-zinc-200 cursor-pointer"
          >
            {copied ? 'Copied' : 'Copy'}
          </button>
        </div>
      </div>

      <pre className="border border-zinc-800 bg-[#050507] p-4 text-[11px] leading-5 text-zinc-300 max-h-[520px] overflow-auto whitespace-pre-wrap">
        {visibleLines.length ? visibleLines.join('\n') : 'No matching log lines stored yet.'}
      </pre>
    </div>
  );
}
