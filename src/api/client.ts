import type {
  AdminEconomyResponse,
  AdminOverviewResponse,
  AuthResponse,
  CatalogResponse,
  CommandOutput,
  DemoRunResponse,
  MeResponse,
  PlatformLogsResponse,
  PlatformStatusResponse,
  RankEvaluationResponse,
  SessionResponse,
  VerifyStaffResponse,
  WorldStateResponse,
} from '../types/aegis';

async function apiRequest<T>(
  path: string,
  options: {
    method?: 'GET' | 'POST';
    token?: string | null;
    body?: unknown;
  } = {},
): Promise<T> {
  const headers: Record<string, string> = {
    'X-Requested-With': 'AegisOps',
  };
  if (options.body !== undefined) {
    headers['Content-Type'] = 'application/json';
  }
  if (options.token) {
    headers['Authorization'] = `Bearer ${options.token}`;
  }

  const resp = await fetch(path, {
    method: options.method ?? 'GET',
    headers,
    credentials: 'same-origin',
    body: options.body !== undefined ? JSON.stringify(options.body) : undefined,
  });

  const text = await resp.text();
  let parsed: unknown = null;
  if (text) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = { error: text };
    }
  }

  if (!resp.ok) {
    const errMsg =
      parsed && typeof parsed === 'object' && 'error' in parsed
        ? String((parsed as { error: unknown }).error)
        : `Request failed with status ${resp.status}`;
    const err = new Error(errMsg) as Error & { status?: number };
    err.status = resp.status;
    throw err;
  }

  return parsed as T;
}

export function restoreSession(): Promise<SessionResponse> {
  return apiRequest<SessionResponse>('/api/platform/session');
}

export function loginSession(username: string, password: string): Promise<SessionResponse> {
  return apiRequest<SessionResponse>('/api/platform/session/login', {
    method: 'POST',
    body: { username, password },
  });
}

export function logoutSession(): Promise<{ ok: boolean }> {
  return apiRequest<{ ok: boolean }>('/api/platform/session/logout', {
    method: 'POST',
    body: {},
  });
}

export function loginOperator(username: string, password: string): Promise<AuthResponse> {
  return apiRequest<AuthResponse>('/api/v1/auth/login', {
    method: 'POST',
    body: { username, password },
  });
}

export function verifyStaff(token?: string | null): Promise<VerifyStaffResponse> {
  return apiRequest<VerifyStaffResponse>('/api/v1/admin/verify-staff', {
    method: 'POST',
    token,
  });
}

export function fetchCurrentOperator(): Promise<MeResponse> {
  return apiRequest<MeResponse>('/api/platform/session');
}

export function fetchWorldState(): Promise<WorldStateResponse> {
  return apiRequest<WorldStateResponse>('/api/v1/world');
}

export function fetchCatalog(): Promise<CatalogResponse> {
  return apiRequest<CatalogResponse>('/api/v1/catalog');
}

export function fetchAdminOverview(): Promise<AdminOverviewResponse> {
  return apiRequest<AdminOverviewResponse>('/api/v1/admin/overview');
}

export function fetchAdminEconomy(): Promise<AdminEconomyResponse> {
  return apiRequest<AdminEconomyResponse>('/api/v1/admin/economy');
}

export function dispatchServerCommand(command: string): Promise<CommandOutput> {
  return apiRequest<CommandOutput>('/api/v1/admin/command', {
    method: 'POST',
    body: { command },
  });
}

export function evaluateRankPermission(payload: {
  username: string;
  permission_node: string;
  server_id?: string;
}): Promise<RankEvaluationResponse> {
  return apiRequest<RankEvaluationResponse>('/api/v1/ranks/evaluate', {
    method: 'POST',
    body: payload,
  });
}

export function fetchPlatformStatus(): Promise<PlatformStatusResponse> {
  return apiRequest<PlatformStatusResponse>('/api/platform/status');
}

export function fetchPlatformLogs(
  source: 'all' | 'http' | 'rust' | 'supervisor',
  limit: number,
): Promise<PlatformLogsResponse> {
  const qs = new URLSearchParams({ source, limit: String(limit) });
  return apiRequest<PlatformLogsResponse>(`/api/platform/logs?${qs.toString()}`);
}

export async function downloadPlatformLog(source: 'http' | 'rust'): Promise<void> {
  const resp = await fetch(`/api/platform/logs/download?source=${source}`, {
    credentials: 'same-origin',
    headers: { 'X-Requested-With': 'AegisOps' },
  });
  if (!resp.ok) {
    throw new Error(`Log download failed with status ${resp.status}`);
  }
  const blob = await resp.blob();
  const url = URL.createObjectURL(blob);
  const a = document.createElement('a');
  a.href = url;
  a.download = source === 'rust' ? 'rust-server.log' : 'http-access.log';
  document.body.appendChild(a);
  a.click();
  document.body.removeChild(a);
  URL.revokeObjectURL(url);
}

export function runHeadlessDemo(): Promise<DemoRunResponse> {
  return apiRequest<DemoRunResponse>('/api/platform/demo', {
    method: 'POST',
    body: {},
  });
}

export function restartRustProcess(): Promise<{ ok: boolean; message: string }> {
  return apiRequest<{ ok: boolean; message: string }>('/api/platform/restart-rust', {
    method: 'POST',
    body: {},
  });
}
