import type { AdminPlayerRow, PunishmentRecord } from '../types/aegis';

export const KNOWN_RANKS = [
  'OVERSEER',
  'SITE-DIRECTOR',
  'SECTOR-WARDEN',
  'WATCH-OFFICER',
  'VANGUARD-CLASSIFIED',
  'CONTAGION-SPECIALIST',
  'SECTOR-ZERO-SURVIVOR',
  'BLACKWATCH-APEX',
  'HAZMAT-VETERAN',
  'FIELD-OPERATIVE',
  'RECON-ASSET',
  'OMEGA-SPONSOR',
  'BLACKSITE-UNDERWRITER',
  'BIO-PATRON',
];

export const STAFF_RANK_SET = new Set([
  'OVERSEER',
  'SITE-DIRECTOR',
  'SECTOR-WARDEN',
  'WATCH-OFFICER',
]);

export const DIFFICULTIES = ['containment', 'hazard', 'protocol_zero', 'extinction'] as const;
export type DifficultyPreset = (typeof DIFFICULTIES)[number];

export function fmtDate(iso?: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toISOString().replace('T', ' ').slice(0, 19);
}

export function fmtTimeOnly(iso?: string | null): string {
  if (!iso) return '—';
  const d = new Date(iso);
  if (Number.isNaN(d.getTime())) return iso;
  return d.toISOString().slice(11, 19);
}

export function fmtUptime(secs?: number | null): string {
  if (secs === null || secs === undefined || secs < 0) return '—';
  const d = Math.floor(secs / 86400);
  const h = Math.floor((secs % 86400) / 3600);
  const m = Math.floor((secs % 3600) / 60);
  const s = secs % 60;
  if (d > 0) return `${d}d ${h}h ${m}m`;
  if (h > 0) return `${h}h ${m}m ${s}s`;
  return `${m}m ${s}s`;
}

export function fmtBytes(bytes?: number | null): string {
  if (bytes === null || bytes === undefined) return '—';
  if (bytes === 0) return '0 B';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
}

export function sanitizeArg(raw: string): string {
  return raw.replace(/[\r\n]+/g, ' ').trim();
}

export function activeRanksOf(player: AdminPlayerRow) {
  const now = Date.now();
  return player.assignments.filter(
    (a) => !a.revoked_at && (!a.expires_at || new Date(a.expires_at).getTime() > now),
  );
}

export function isPunishmentActive(p: PunishmentRecord, now = Date.now()): boolean {
  if (p.lifted_at) return false;
  if (p.punishment_type === 'kick') return false;
  if (p.expires_at && new Date(p.expires_at).getTime() <= now) return false;
  return true;
}

export function punishmentStatus(p: PunishmentRecord, now = Date.now()): 'active' | 'lifted' | 'expired' | 'logged' {
  if (p.lifted_at) return 'lifted';
  if (p.punishment_type === 'kick') return 'logged';
  if (p.expires_at && new Date(p.expires_at).getTime() <= now) return 'expired';
  return 'active';
}

export function activePunishmentsOf(player: AdminPlayerRow) {
  const now = Date.now();
  return player.punishments.filter((p) => isPunishmentActive(p, now));
}

export function punishmentLabel(kind: PunishmentRecord['punishment_type']): string {
  switch (kind) {
    case 'perm_ban':
      return 'Perm Ban';
    case 'temp_ban':
      return 'Temp Ban';
    case 'mute':
      return 'Mute';
    case 'warn':
      return 'Warning';
    case 'kick':
      return 'Kick';
  }
}

export async function copyText(text: string): Promise<void> {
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
}

export type UnifiedLogCategory =
  | 'server'
  | 'player'
  | 'admin'
  | 'auth'
  | 'error';

export function classifyRawLogLine(line: string): {
  category: UnifiedLogCategory;
  severity: 'info' | 'warn' | 'error';
  source: 'http' | 'rust' | 'supervisor';
  timestamp: string;
  sortKey: number;
} {
  const lower = line.toLowerCase();

  let source: 'http' | 'rust' | 'supervisor' = 'rust';
  if (line.includes('[http]') || /\b(GET|POST|PUT|DELETE|WS)\s+\//.test(line)) {
    source = 'http';
  } else if (lower.includes('[supervisor]') || lower.includes('aegis ops') || lower.includes('spawning rust')) {
    source = 'supervisor';
  }

  let severity: 'info' | 'warn' | 'error' = 'info';
  if (
    /\b(error|fatal|panic|failed|500|502|503|504|unauthorized|forbidden)\b/i.test(line) ||
    /\s(401|403|404|5\d{2})\s/.test(line)
  ) {
    severity = 'error';
  } else if (/\b(warn|warning|timeout|retry|disconnected|sigterm)\b/i.test(line)) {
    severity = 'warn';
  }

  let category: UnifiedLogCategory = 'server';
  if (severity === 'error' || severity === 'warn') {
    category = 'error';
  } else if (
    lower.includes('/api/v1/auth') ||
    lower.includes('/api/v1/admin/verify-staff') ||
    lower.includes('login') ||
    lower.includes('authenticated')
  ) {
    category = 'auth';
  } else if (
    lower.includes('/api/v1/admin/command') ||
    lower.includes('/api/platform/restart') ||
    lower.includes('/api/platform/demo') ||
    lower.includes('adminapi')
  ) {
    category = 'admin';
  } else if (
    lower.includes('/ws') ||
    lower.includes('player') ||
    lower.includes('joined') ||
    lower.includes('disconnected') ||
    lower.includes('kick') ||
    lower.includes('ban')
  ) {
    category = 'player';
  }

  const isoMatch = line.match(/\d{4}-\d{2}-\d{2}[T ]\d{2}:\d{2}:\d{2}(?:\.\d+)?Z?/);
  const timestamp = isoMatch ? isoMatch[0].replace('T', ' ').slice(0, 19) : '—';
  const parsedMs = isoMatch ? Date.parse(isoMatch[0]) : NaN;
  const sortKey = Number.isNaN(parsedMs) ? 0 : parsedMs;

  return { category, severity, source, timestamp, sortKey };
}
