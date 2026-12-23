import React, { useCallback, useEffect, useMemo, useState } from 'react';
import { Check, Copy, Download, RefreshCw, Search } from 'lucide-react';
import { downloadPlatformLog, fetchPlatformLogs } from '../../api/client';
import {
  classifyRawLogLine,
  copyText,
  fmtBytes,
  fmtDate,
  type UnifiedLogCategory,
} from '../../lib/adminUtils';
import type { AdminOverviewResponse, PlatformLogsResponse } from '../../types/aegis';
import { Notice } from '../ui/Notice';

interface LogsPageProps {
  token: string;
  overview: AdminOverviewResponse | null;
}

type FilterCategory = 'all' | UnifiedLogCategory;

interface UnifiedLogRow {
  id: string;
  timestamp: string;
  sortKey: number;
  category: UnifiedLogCategory;
  severity: 'info' | 'warn' | 'error';
  source: string;
  identifier: string;
  message: string;
}

const FILTER_OPTIONS: { id: FilterCategory; label: string }[] = [
  { id: 'all', label: 'All' },
  { id: 'server', label: 'Server events' },
  { id: 'player', label: 'Player activity' },
  { id: 'admin', label: 'Admin actions' },
  { id: 'auth', label: 'Authentication' },
  { id: 'error', label: 'Errors & warnings' },
];

export function LogsPage({ token, overview }: LogsPageProps) {
  const [category, setCategory] = useState<FilterCategory>('all');
  const [limit, setLimit] = useState(160);
  const [query, setQuery] = useState('');
  const [data, setData] = useState<PlatformLogsResponse | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [copied, setCopied] = useState(false);

  const loadLogs = useCallback(async () => {
    setBusy(true);
    setError(null);
    try {
      const res = await fetchPlatformLogs(token, 'all', limit);
      setData(res);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Failed to load server logs.');
    } finally {
      setBusy(false);
    }
  }, [token, limit]);

  useEffect(() => {
    void loadLogs();
  }, [loadLogs]);

  const unifiedRows = useMemo<UnifiedLogRow[]>(() => {
    const rows: UnifiedLogRow[] = [];

    // 1. Persisted platform & rust logs
    (data?.entries ?? []).forEach((line, idx) => {
      const meta = classifyRawLogLine(line);
      rows.push({
        id: `raw-${idx}`,
        timestamp: meta.timestamp,
        sortKey: meta.sortKey,
        category: meta.category,
        severity: meta.severity,
        source: meta.source,
        identifier: meta.source.toUpperCase(),
        message: line,
      });
    });

    // 2. Structured admin command audits from overview
    for (const audit of overview?.command_audits ?? []) {
      const ts = Date.parse(audit.created_at);
      rows.push({
        id: `audit-${audit.id}`,
        timestamp: fmtDate(audit.created_at),
        sortKey: Number.isNaN(ts) ? 0 : ts,
        category: audit.succeeded ? 'admin' : 'error',
        severity: audit.succeeded ? 'info' : 'error',
        source: 'audit',
        identifier: audit.actor_label,
        message: `${audit.raw_command} → ${audit.succeeded ? 'OK' : 'FAIL'}${audit.outcome_summary ? ` (${audit.outcome_summary})` : ''}`,
      });
    }

    // Sort newest first when timestamps exist; preserve tail ordering for untimestamped entries
    rows.sort((a, b) => {
      if (a.sortKey && b.sortKey) return b.sortKey - a.sortKey;
      if (a.sortKey && !b.sortKey) return -1;
      if (!a.sortKey && b.sortKey) return 1;
      return 0;
    });

    return rows;
  }, [data, overview]);

  const filteredRows = useMemo(() => {
    const q = query.trim().toLowerCase();
    return unifiedRows.filter((row) => {
      if (category === 'error') {
        if (row.severity !== 'error' && row.severity !== 'warn') return false;
      } else if (category !== 'all' && row.category !== category) {
        return false;
      }
      if (!q) return true;
      return (
        row.message.toLowerCase().includes(q) ||
        row.identifier.toLowerCase().includes(q) ||
        row.source.toLowerCase().includes(q)
      );
    });
  }, [unifiedRows, category, query]);

  async function handleCopy() {
    const text = filteredRows
      .map((r) => `[${r.timestamp}] [${r.source}] [${r.identifier}] ${r.message}`)
      .join('\n');
    await copyText(text);
    setCopied(true);
    window.setTimeout(() => setCopied(false), 1500);
  }

  async function handleDownload(kind: 'http' | 'rust') {
    setError(null);
    try {
      await downloadPlatformLog(token, kind);
    } catch (err) {
      setError(err instanceof Error ? err.message : 'Log download failed.');
    }
  }

  return (
    <div className="flex flex-col gap-3.5">
      {error && (
        <Notice tone="error" title="Logs error" onDismiss={() => setError(null)}>
          {error}
        </Notice>
      )}

      {/* Disk log metadata + download bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5 border border-[#24242b] bg-[#121216] px-3.5 py-2.5 text-[11.5px]">
        <div className="flex flex-wrap items-center gap-x-4 gap-y-1 text-zinc-400">
          <span>
            Directory: <span className="font-mono text-zinc-200">{data?.log_dir || 'data/logs'}</span>
          </span>
          <span>
            HTTP log:{' '}
            <span className="font-mono tabular-nums text-zinc-200">
              {fmtBytes(data?.http_size_bytes)}
            </span>
          </span>
          <span>
            Rust log:{' '}
            <span className="font-mono tabular-nums text-zinc-200">
              {fmtBytes(data?.rust_size_bytes)}
            </span>
          </span>
          <span className="text-zinc-500">Tokens and passwords are never logged.</span>
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <button
            type="button"
            onClick={() => void handleDownload('http')}
            className="flex items-center gap-1.5 px-2.5 py-1 border border-[#2c2c35] bg-[#16161c] hover:border-zinc-500 text-zinc-200 rounded-[2px] cursor-pointer whitespace-nowrap"
          >
            <Download className="w-3 h-3" />
            HTTP log
          </button>
          <button
            type="button"
            onClick={() => void handleDownload('rust')}
            className="flex items-center gap-1.5 px-2.5 py-1 border border-[#2c2c35] bg-[#16161c] hover:border-zinc-500 text-zinc-200 rounded-[2px] cursor-pointer whitespace-nowrap"
          >
            <Download className="w-3 h-3" />
            Rust log
          </button>
        </div>
      </div>

      {/* Filter bar */}
      <div className="flex flex-wrap items-center justify-between gap-2.5">
        <div className="flex flex-wrap items-center gap-1">
          {FILTER_OPTIONS.map((opt) => (
            <button
              key={opt.id}
              type="button"
              onClick={() => setCategory(opt.id)}
              className={`px-2.5 py-1 text-[11.5px] border rounded-[2px] cursor-pointer whitespace-nowrap transition-colors ${
                category === opt.id
                  ? 'bg-[#211517] border-red-700/80 text-zinc-100 font-medium'
                  : 'bg-[#121216] border-[#26262e] text-zinc-400 hover:text-zinc-200'
              }`}
            >
              {opt.label}
            </button>
          ))}
        </div>

        <div className="flex flex-wrap items-center gap-1.5">
          <select
            value={limit}
            onChange={(e) => setLimit(Number(e.target.value))}
            className="bg-[#121216] border border-[#26262e] px-2 py-1 text-[11.5px] text-zinc-200 rounded-[2px]"
          >
            <option value={80}>Last 80</option>
            <option value={160}>Last 160</option>
            <option value={300}>Last 300</option>
            <option value={500}>Last 500</option>
          </select>

          <div className="relative">
            <Search className="w-3.5 h-3.5 text-zinc-500 absolute left-2.5 top-1/2 -translate-y-1/2 pointer-events-none" />
            <input
              type="text"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
              placeholder="Search logs..."
              className="w-44 bg-[#121216] border border-[#26262e] focus:border-red-600 focus:outline-none pl-8 pr-2.5 py-1 text-[11.5px] text-zinc-100 rounded-[2px]"
            />
          </div>

          <button
            type="button"
            onClick={() => void handleCopy()}
            className="flex items-center gap-1.5 px-2.5 py-1 text-[11.5px] border border-[#26262e] bg-[#121216] hover:border-zinc-500 text-zinc-300 rounded-[2px] cursor-pointer whitespace-nowrap"
          >
            {copied ? <Check className="w-3 h-3 text-emerald-400" /> : <Copy className="w-3 h-3" />}
            <span>{copied ? 'Copied' : 'Copy'}</span>
          </button>

          <button
            type="button"
            disabled={busy}
            onClick={() => void loadLogs()}
            className="flex items-center gap-1.5 px-2.5 py-1 text-[11.5px] border border-[#2c2c35] bg-[#18181e] hover:border-red-600 text-zinc-200 rounded-[2px] cursor-pointer disabled:opacity-50 whitespace-nowrap"
          >
            <RefreshCw className={`w-3 h-3 ${busy ? 'animate-spin' : ''}`} />
            <span>Refresh</span>
          </button>
        </div>
      </div>

      {/* Log table */}
      <div className="border border-[#24242b] bg-[#0a0a0c] overflow-x-auto max-h-[calc(100vh-300px)] min-h-[320px] overflow-y-auto">
        <table className="w-full text-left border-collapse font-mono text-[11.5px]">
          <thead className="sticky top-0 z-10 bg-[#101014] border-b border-[#24242b] text-[10.5px] text-zinc-500 font-sans">
            <tr>
              <th className="px-3 py-2 font-medium w-36 whitespace-nowrap">Timestamp (UTC)</th>
              <th className="px-2.5 py-2 font-medium w-24 whitespace-nowrap">Source</th>
              <th className="px-2.5 py-2 font-medium w-28 whitespace-nowrap">Actor / ID</th>
              <th className="px-3 py-2 font-medium">Event</th>
            </tr>
          </thead>
          <tbody className="divide-y divide-[#17171d]">
            {filteredRows.length === 0 ? (
              <tr>
                <td colSpan={4} className="px-3 py-8 text-center font-sans text-zinc-500">
                  {busy ? 'Loading log entries...' : 'No matching log entries available.'}
                </td>
              </tr>
            ) : (
              filteredRows.map((row) => (
                <tr key={row.id} className="hover:bg-[#131319] align-top">
                  <td className="px-3 py-1.5 text-zinc-500 tabular-nums whitespace-nowrap text-[11px]">
                    {row.timestamp}
                  </td>
                  <td className="px-2.5 py-1.5 whitespace-nowrap text-[11px]">
                    <span
                      className={
                        row.severity === 'error'
                          ? 'text-red-400'
                          : row.severity === 'warn'
                            ? 'text-amber-400'
                            : row.source === 'audit'
                              ? 'text-zinc-200'
                              : 'text-zinc-500'
                      }
                    >
                      {row.source}
                    </span>
                  </td>
                  <td className="px-2.5 py-1.5 text-zinc-400 whitespace-nowrap text-[11px]">
                    {row.identifier}
                  </td>
                  <td
                    className={`px-3 py-1.5 break-words ${
                      row.severity === 'error'
                        ? 'text-red-300'
                        : row.severity === 'warn'
                          ? 'text-amber-200'
                          : 'text-zinc-300'
                    }`}
                  >
                    {row.message}
                  </td>
                </tr>
              ))
            )}
          </tbody>
        </table>
      </div>
    </div>
  );
}
