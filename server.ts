import { execFile, spawn } from 'node:child_process';
import type { ChildProcess } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';
import { promisify } from 'node:util';
import dotenv from 'dotenv';
import express from 'express';
import type { NextFunction, Request, Response } from 'express';
import { WebSocket, WebSocketServer } from 'ws';

dotenv.config();

const execFileAsync = promisify(execFile);

const PORT = Number(process.env.PORT || 3000);
const RUST_HTTP_BIND = process.env.AEGIS_HTTP_BIND || '127.0.0.1:8090';
const RUST_QUIC_BIND = process.env.AEGIS_QUIC_BIND || '127.0.0.1:9000';
const RUST_HTTP_ORIGIN = `http://${RUST_HTTP_BIND}`;
const RUST_WS_ORIGIN = `ws://${RUST_HTTP_BIND}`;
const ADMIN_CONFIG_PATH = process.env.AEGIS_ADMIN_CONFIG || 'config/admin.toml';
function loadOrCreateSessionSecret(): string {
  const envSecret = process.env.AEGIS_TOKEN_SECRET?.trim();
  if (envSecret && envSecret.length >= 16) {
    return envSecret;
  }
  const secretFile = path.resolve(process.cwd(), 'data', '.session_secret');
  try {
    const existing = fs.readFileSync(secretFile, 'utf8').trim();
    if (existing.length >= 32) {
      return existing;
    }
  } catch {
    // Secret file does not exist yet; generate and persist one below.
  }
  const generated = crypto.randomBytes(32).toString('hex');
  try {
    fs.mkdirSync(path.dirname(secretFile), { recursive: true });
    fs.writeFileSync(secretFile, generated, { encoding: 'utf8', mode: 0o600 });
  } catch {
    // Fall back to in-memory secret if disk is read-only.
  }
  return generated;
}

const SESSION_SIGNING_SECRET = loadOrCreateSessionSecret();

const LOG_DIR = path.resolve(process.cwd(), 'data', 'logs');
const HTTP_LOG_FILE = resolveLogFile('http-access.log');
const RUST_LOG_FILE = resolveLogFile('rust-server.log');
const MAX_LOG_FILE_BYTES = 2 * 1024 * 1024;
const MAX_MEMORY_LOG_LINES = 240;

const logBuffer: string[] = [];
const httpLogBuffer: string[] = [];
let rustChild: ChildProcess | null = null;
let rustStartedAt: number | null = null;
let rustBinaryUsed = 'none';
let isShuttingDown = false;

function resolveLogFile(filename: string): string {
  const resolved = path.resolve(LOG_DIR, filename);
  if (!resolved.startsWith(LOG_DIR + path.sep)) {
    throw new Error(`Refused unsafe log path: ${filename}`);
  }
  return resolved;
}

function ensureLogDir() {
  fs.mkdirSync(LOG_DIR, { recursive: true });
}

function rotateIfNeeded(filePath: string) {
  try {
    const stat = fs.statSync(filePath);
    if (stat.size >= MAX_LOG_FILE_BYTES) {
      const backup = `${filePath}.1`;
      if (fs.existsSync(backup)) {
        fs.rmSync(backup, { force: true });
      }
      fs.renameSync(filePath, backup);
    }
  } catch {
    // file does not exist yet
  }
}

function appendLogFile(filePath: string, line: string) {
  try {
    ensureLogDir();
    rotateIfNeeded(filePath);
    fs.appendFileSync(filePath, `${line}\n`, 'utf8');
  } catch {
    // avoid crashing the supervisor if disk logging fails transiently
  }
}

function readTailFromFile(filePath: string, limit: number): { lines: string[]; sizeBytes: number; totalLines: number } {
  try {
    const stat = fs.statSync(filePath);
    const content = fs.readFileSync(filePath, 'utf8');
    const allLines = content.split(/\r?\n/).filter((l) => l.length > 0);
    return {
      lines: allLines.slice(-limit),
      sizeBytes: stat.size,
      totalLines: allLines.length,
    };
  } catch {
    return { lines: [], sizeBytes: 0, totalLines: 0 };
  }
}

function getFileSize(filePath: string): number {
  try {
    return fs.statSync(filePath).size;
  } catch {
    return 0;
  }
}

function sanitizeLogPath(rawUrl: string): string {
  const withoutQuery = rawUrl.split('?')[0] || '/';
  return withoutQuery.replace(/[\r\n\t]/g, '').slice(0, 180);
}

function pushLog(source: string, chunk: Buffer | string) {
  const text = chunk.toString('utf8');
  for (const rawLine of text.split(/\r?\n/)) {
    const line = rawLine.trimEnd();
    if (!line) continue;
    const entry = `[${new Date().toISOString()}] [${source}] ${line}`;
    logBuffer.push(entry);
    if (logBuffer.length > MAX_MEMORY_LOG_LINES) {
      logBuffer.shift();
    }
    appendLogFile(RUST_LOG_FILE, entry);
  }
}

function pushHttpLog(entry: string) {
  httpLogBuffer.push(entry);
  if (httpLogBuffer.length > MAX_MEMORY_LOG_LINES) {
    httpLogBuffer.shift();
  }
  appendLogFile(HTTP_LOG_FILE, entry);
}

function resolveRustBinary(): { cmd: string; args: string[]; label: string } {
  const ext = process.platform === 'win32' ? '.exe' : '';
  const releaseRel = `target/release/zs-server${ext}`;
  const debugRel = `target/debug/zs-server${ext}`;
  const releaseBin = path.resolve(process.cwd(), releaseRel);
  const debugBin = path.resolve(process.cwd(), debugRel);
  if (fs.existsSync(releaseBin)) {
    return { cmd: releaseBin, args: [], label: releaseRel };
  }
  if (fs.existsSync(debugBin)) {
    return { cmd: debugBin, args: [], label: debugRel };
  }
  const homeCargo = path.join(os.homedir(), '.cargo', 'bin', `cargo${ext}`);
  const appuserCargo = '/home/appuser/.cargo/bin/cargo';
  const cargoBin = fs.existsSync(homeCargo)
    ? homeCargo
    : fs.existsSync(appuserCargo)
      ? appuserCargo
      : 'cargo';
  return { cmd: cargoBin, args: ['run', '-p', 'zs-server', '--'], label: 'cargo run -p zs-server' };
}

function buildRustEnv(): NodeJS.ProcessEnv {
  const existingPath = process.env.PATH || '';
  const extraCargoDirs = [
    path.join(os.homedir(), '.cargo', 'bin'),
    ...(process.platform !== 'win32' ? ['/home/appuser/.cargo/bin'] : []),
  ];
  const pathParts = existingPath.split(path.delimiter).filter(Boolean);
  for (const dir of extraCargoDirs) {
    if (fs.existsSync(dir) && !pathParts.includes(dir)) {
      pathParts.unshift(dir);
    }
  }
  const nextPath = pathParts.join(path.delimiter);

  fs.mkdirSync(path.resolve(process.cwd(), 'data'), { recursive: true });
  ensureLogDir();
  return {
    ...process.env,
    PATH: nextPath,
    AEGIS_HTTP_BIND: RUST_HTTP_BIND,
    AEGIS_QUIC_BIND: RUST_QUIC_BIND,
    AEGIS_TOKEN_SECRET: SESSION_SIGNING_SECRET,
    AEGIS_ADMIN_CONFIG: ADMIN_CONFIG_PATH,
    RUST_LOG: process.env.RUST_LOG || 'info,sqlx=warn',
  };
}

function startRustServer() {
  if (rustChild || isShuttingDown) return;
  const resolved = resolveRustBinary();
  rustBinaryUsed = resolved.label;
  pushLog('supervisor', `Launching authoritative Rust server (${resolved.label}) on ${RUST_HTTP_BIND}`);

  const child = spawn(resolved.cmd, resolved.args, {
    cwd: process.cwd(),
    env: buildRustEnv(),
    stdio: ['pipe', 'pipe', 'pipe'],
  });

  rustChild = child;
  rustStartedAt = Date.now();

  child.stdout?.on('data', (d) => pushLog('zs-server', d));
  child.stderr?.on('data', (d) => pushLog('zs-server:err', d));

  child.on('exit', (code, signal) => {
    pushLog('supervisor', `Rust server exited (code=${code ?? 'null'}, signal=${signal ?? 'none'})`);
    rustChild = null;
    rustStartedAt = null;
    if (!isShuttingDown) {
      setTimeout(() => {
        if (!isShuttingDown && !rustChild) {
          startRustServer();
        }
      }, 2500);
    }
  });

  child.on('error', (err) => {
    pushLog('supervisor', `Failed to spawn Rust server: ${err.message}`);
    rustChild = null;
    rustStartedAt = null;
  });
}

const SESSION_COOKIE_NAME = 'aegis_session';
const SESSION_COOKIE_MAX_AGE_SECS = 60 * 60 * 24 * 7; // 7 days; Rust still enforces token expiration.

function parseCookies(cookieHeader?: string): Record<string, string> {
  const out: Record<string, string> = {};
  if (!cookieHeader) return out;
  for (const part of cookieHeader.split(';')) {
    const eq = part.indexOf('=');
    if (eq === -1) continue;
    const key = part.slice(0, eq).trim();
    const rawVal = part.slice(eq + 1).trim();
    if (!key) continue;
    try {
      out[key] = decodeURIComponent(rawVal);
    } catch {
      out[key] = rawVal;
    }
  }
  return out;
}

function getSessionCookieToken(req: Request): string | null {
  const cookies = parseCookies(req.header('cookie'));
  const val = cookies[SESSION_COOKIE_NAME];
  if (!val || /[\r\n\t\s;]/.test(val)) return null;
  return val;
}

function sessionCookieAttrs(req?: Request): string {
  const forwardedProto = req?.header('x-forwarded-proto')?.split(',')[0]?.trim().toLowerCase();
  const proto = forwardedProto || (req?.protocol || '').toLowerCase();
  const isHttps = proto === 'https' || Boolean(req?.secure);
  return isHttps
    ? 'Path=/; HttpOnly; Secure; SameSite=None; Partitioned'
    : 'Path=/; HttpOnly; SameSite=Lax';
}

function setSessionCookie(
  res: Response,
  token: string,
  req?: Request,
  maxAgeSecs: number = SESSION_COOKIE_MAX_AGE_SECS,
) {
  const safeVal = encodeURIComponent(token);
  const clampedMaxAge = Math.max(60, Math.floor(maxAgeSecs));
  res.setHeader(
    'Set-Cookie',
    `${SESSION_COOKIE_NAME}=${safeVal}; ${sessionCookieAttrs(req)}; Max-Age=${clampedMaxAge}`,
  );
}

function clearSessionCookie(res: Response, req?: Request) {
  res.setHeader('Set-Cookie', `${SESSION_COOKIE_NAME}=; ${sessionCookieAttrs(req)}; Max-Age=0`);
}

function isMutatingMethod(method: string): boolean {
  return method === 'POST' || method === 'PUT' || method === 'PATCH' || method === 'DELETE';
}

function isValidCsrfForCookie(req: Request): boolean {
  const origin = req.header('origin');
  const forwardedHost = req.header('x-forwarded-host')?.split(',')[0]?.trim().toLowerCase();
  const host = (req.header('host') || '').trim().toLowerCase();
  if (origin) {
    try {
      const originHost = new URL(origin).host.toLowerCase();
      return Boolean(
        originHost &&
          ((forwardedHost && originHost === forwardedHost) || (host && originHost === host)),
      );
    } catch {
      return false;
    }
  }
  return req.header('x-requested-with') === 'AegisOps';
}

function resolveRequestAuth(req: Request): {
  authHeader: string | null;
  viaCookie: boolean;
  csrfOk: boolean;
} {
  const headerAuth = req.header('authorization');
  if (headerAuth && headerAuth.toLowerCase().startsWith('bearer ')) {
    return { authHeader: headerAuth, viaCookie: false, csrfOk: true };
  }
  const cookieToken = getSessionCookieToken(req);
  if (!cookieToken) {
    return { authHeader: null, viaCookie: false, csrfOk: true };
  }
  const csrfOk = !isMutatingMethod(req.method) || isValidCsrfForCookie(req);
  return { authHeader: `Bearer ${cookieToken}`, viaCookie: true, csrfOk };
}

interface ConfigAdminProfile {
  username: string;
  display_name?: string;
  role_id?: string;
}

function buildAdminOperatorCard(admin: ConfigAdminProfile) {
  const username = admin.username || 'admin';
  const displayName = admin.display_name || username;
  const roleId = admin.role_id || 'OVERSEER';
  const accountId = `config-admin:${username}`;
  return {
    account_id: accountId,
    username,
    display_name: displayName,
    bio: 'Independent config/admin.toml console operator',
    identity: {
      account_id: accountId,
      primary_identity: null,
      player_ranks: [],
      staff_roles: [
        {
          rank_id: roleId,
          display_name: roleId,
          short_tag: 'ADMIN',
          color_hex: '#f59e0b',
          badge: 'shield',
          authority_tier: 'staff',
          priority: 1000,
        },
      ],
      unlocked_synergies: [],
      cosmetic_tags: [],
    },
    progression: {
      stats: {
        total_xp: 0,
        level: 0,
        kills: 0,
        headshots: 0,
        deaths: 0,
        waves_survived: 0,
        objectives_completed: 0,
        damage_dealt: 0,
        playtime_secs: 0,
      },
      xp_into_level: 0,
      xp_for_next_level: 100,
      progress_ratio: 0,
    },
  };
}

async function verifyStaffAuthorization(
  req: Request,
  res?: Response,
): Promise<{
  ok: boolean;
  status: number;
  body: unknown;
  username?: string;
  admin?: ConfigAdminProfile;
  authHeader?: string;
}> {
  const { authHeader, viaCookie, csrfOk } = resolveRequestAuth(req);
  if (!authHeader) {
    return { ok: false, status: 401, body: { error: 'missing authentication session' } };
  }
  if (viaCookie && !csrfOk) {
    return { ok: false, status: 403, body: { error: 'CSRF check failed for cookie-authenticated request' } };
  }
  try {
    const resp = await fetch(`${RUST_HTTP_ORIGIN}/api/v1/admin/me`, {
      headers: { Authorization: authHeader },
    });
    const data = (await resp.json().catch(() => ({}))) as {
      admin?: ConfigAdminProfile;
      error?: string;
    };
    return {
      ok: resp.ok,
      status: resp.status,
      body: data,
      username: data.admin?.username,
      admin: data.admin,
      authHeader,
    };
  } catch {
    return { ok: false, status: 503, body: { error: 'Rust server is unavailable' } };
  }
}

async function proxyToRust(req: Request, res: Response, targetPath: string) {
  const url = `${RUST_HTTP_ORIGIN}${targetPath}`;
  const headers: Record<string, string> = {};
  const { authHeader, viaCookie, csrfOk } = resolveRequestAuth(req);
  if (viaCookie && !csrfOk) {
    res.status(403).json({ error: 'CSRF check failed for cookie-authenticated request' });
    return;
  }
  const contentType = req.header('content-type');
  if (authHeader) headers['authorization'] = authHeader;
  if (contentType) headers['content-type'] = contentType;

  try {
    const hasBody = req.method !== 'GET' && req.method !== 'HEAD';
    const upstream = await fetch(url, {
      method: req.method,
      headers,
      body: hasBody ? JSON.stringify(req.body ?? {}) : undefined,
    });
    const text = await upstream.text();
    const ct = upstream.headers.get('content-type') || 'application/json';
    res.status(upstream.status).setHeader('content-type', ct).send(text);
  } catch (err) {
    const msg = err instanceof Error ? err.message : 'Rust upstream unavailable';
    res.status(503).json({ error: `Rust server unreachable: ${msg}` });
  }
}

function shouldPersistHttpLog(reqPath: string): boolean {
  return (
    reqPath.startsWith('/api/') ||
    reqPath === '/health' ||
    reqPath === '/metrics'
  );
}

async function bootstrap() {
  ensureLogDir();
  pushLog('supervisor', `Local persistent log storage enabled at ${LOG_DIR}`);
  startRustServer();

  const app = express();
  app.use(express.json({ limit: '512kb' }));

  // Persist API/control HTTP requests locally on disk (never logs tokens, cookies, or request bodies/passwords).
  app.use((req: Request, res: Response, next: NextFunction) => {
    const reqPath = sanitizeLogPath(req.originalUrl || req.url);
    if (!shouldPersistHttpLog(reqPath)) {
      next();
      return;
    }
    const started = Date.now();
    const hasBearer = Boolean(req.header('authorization')?.toLowerCase().startsWith('bearer '));
    const hasCookie = Boolean(getSessionCookieToken(req));
    const authLabel = hasBearer ? 'bearer' : hasCookie ? 'cookie' : 'none';
    const clientIp = (req.ip || req.socket.remoteAddress || 'unknown').replace(/[\r\n\t]/g, '').slice(0, 64);

    res.on('finish', () => {
      const durationMs = Date.now() - started;
      const entry = `[${new Date().toISOString()}] [http] ${req.method} ${reqPath} -> ${res.statusCode} (${durationMs}ms) ip=${clientIp} auth=${authLabel}`;
      pushHttpLog(entry);
    });
    next();
  });

  // Supervisor status & concise tail (full persisted logs are served via staff-only /api/platform/logs)
  app.get('/api/platform/status', async (_req: Request, res: Response) => {
    let rustHealthy = false;
    let rustHealthPayload: unknown = null;
    try {
      const r = await fetch(`${RUST_HTTP_ORIGIN}/health`);
      if (r.ok) {
        rustHealthy = true;
        rustHealthPayload = await r.json();
      }
    } catch {
      rustHealthy = false;
    }

    res.json({
      rust_running: Boolean(rustChild),
      rust_healthy: rustHealthy,
      rust_pid: rustChild?.pid ?? null,
      rust_binary: rustBinaryUsed,
      http_bind: RUST_HTTP_BIND,
      quic_bind: RUST_QUIC_BIND,
      admin_config_path: ADMIN_CONFIG_PATH,
      log_dir: 'data/logs',
      http_log_size_bytes: getFileSize(HTTP_LOG_FILE),
      rust_log_size_bytes: getFileSize(RUST_LOG_FILE),
      uptime_secs: rustStartedAt ? Math.floor((Date.now() - rustStartedAt) / 1000) : 0,
      health: rustHealthPayload,
      logs: logBuffer.slice(-80),
    });
  });

  // Restore active independent config/admin.toml session from HttpOnly cookie (or Bearer token)
  app.get('/api/platform/session', async (req: Request, res: Response) => {
    const authCheck = await verifyStaffAuthorization(req, res);
    if (!authCheck.ok || !authCheck.admin) {
      res.status(authCheck.status).json(authCheck.body);
      return;
    }
    res.json({
      authenticated: true,
      card: buildAdminOperatorCard(authCheck.admin),
      is_staff: true,
      staff_priority: 1000,
    });
  });

  // Authenticate website admin directly against config/admin.toml (independent of game accounts)
  app.post('/api/platform/session/login', async (req: Request, res: Response) => {
    const { username, password } = (req.body ?? {}) as { username?: unknown; password?: unknown };
    const cleanUser = typeof username === 'string' ? username.trim() : '';
    const cleanPass = typeof password === 'string' ? password : '';
    if (!cleanUser || !cleanPass) {
      res.status(400).json({ error: 'Enter both username and password.' });
      return;
    }

    try {
      const loginResp = await fetch(`${RUST_HTTP_ORIGIN}/api/v1/admin/login`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ username: cleanUser, password: cleanPass }),
      });
      const loginData = (await loginResp.json().catch(() => ({}))) as {
        token?: string;
        admin?: ConfigAdminProfile & { expires_at?: string };
        error?: string;
      };
      if (!loginResp.ok || !loginData.token || !loginData.admin) {
        res.status(loginResp.status || 401).json({
          error: loginData.error || 'Invalid admin username or password.',
        });
        return;
      }

      const expiresAtMs = loginData.admin.expires_at ? Date.parse(loginData.admin.expires_at) : NaN;
      const cookieMaxAgeSecs = Number.isFinite(expiresAtMs)
        ? Math.max(60, Math.floor((expiresAtMs - Date.now()) / 1000))
        : SESSION_COOKIE_MAX_AGE_SECS;
      setSessionCookie(res, loginData.token, req, cookieMaxAgeSecs);
      res.json({
        authenticated: true,
        card: buildAdminOperatorCard(loginData.admin),
        is_staff: true,
        staff_priority: 1000,
      });
    } catch {
      res.status(503).json({ error: 'Rust server is unavailable' });
    }
  });

  // Clear HttpOnly staff session cookie
  app.post('/api/platform/session/logout', (req: Request, res: Response) => {
    const hasCookie = Boolean(getSessionCookieToken(req));
    if (hasCookie && !isValidCsrfForCookie(req)) {
      res.status(403).json({ error: 'CSRF check failed for logout request' });
      return;
    }
    clearSessionCookie(res, req);
    res.json({ ok: true });
  });

  // Read persisted server-side logs (staff-only)
  app.get('/api/platform/logs', async (req: Request, res: Response) => {
    const authCheck = await verifyStaffAuthorization(req, res);
    if (!authCheck.ok) {
      res.status(authCheck.status).json(authCheck.body);
      return;
    }

    const rawSource = typeof req.query.source === 'string' ? req.query.source.toLowerCase() : 'all';
    const rawLimit = typeof req.query.limit === 'string' ? Number(req.query.limit) : 160;
    const limit = Number.isFinite(rawLimit) ? Math.min(Math.max(Math.floor(rawLimit), 10), 500) : 160;

    const httpTail = readTailFromFile(HTTP_LOG_FILE, limit);
    const rustTail = readTailFromFile(RUST_LOG_FILE, limit);

    let entries: string[] = [];
    if (rawSource === 'http') {
      entries = httpTail.lines;
    } else if (rawSource === 'rust') {
      entries = rustTail.lines.filter((line) => line.includes('[zs-server'));
    } else if (rawSource === 'supervisor') {
      entries = rustTail.lines.filter((line) => line.includes('[supervisor]'));
    } else {
      entries = [...httpTail.lines, ...rustTail.lines].sort().slice(-limit);
    }

    res.json({
      source: rawSource,
      log_dir: 'data/logs',
      entries,
      http_size_bytes: httpTail.sizeBytes,
      rust_size_bytes: rustTail.sizeBytes,
      total_http_lines: httpTail.totalLines,
      total_rust_lines: rustTail.totalLines,
    });
  });

  // Download persisted log file (staff-only, strict allowlist)
  app.get('/api/platform/logs/download', async (req: Request, res: Response) => {
    const authCheck = await verifyStaffAuthorization(req, res);
    if (!authCheck.ok) {
      res.status(authCheck.status).json(authCheck.body);
      return;
    }

    const rawSource = typeof req.query.source === 'string' ? req.query.source.toLowerCase() : 'http';
    const targetFile = rawSource === 'rust' ? RUST_LOG_FILE : rawSource === 'http' ? HTTP_LOG_FILE : null;
    if (!targetFile) {
      res.status(400).json({ error: 'invalid log source; expected http or rust' });
      return;
    }

    const downloadName = rawSource === 'rust' ? 'rust-server.log' : 'http-access.log';
    const content = fs.existsSync(targetFile) ? fs.readFileSync(targetFile, 'utf8') : '';
    res.setHeader('Content-Type', 'text/plain; charset=utf-8');
    res.setHeader('Content-Disposition', `attachment; filename="${downloadName}"`);
    res.send(content);
  });

  // Execute the real compiled `zs-server demo` verification suite (staff-only)
  app.post('/api/platform/demo', async (req: Request, res: Response) => {
    const authCheck = await verifyStaffAuthorization(req, res);
    if (!authCheck.ok) {
      res.status(authCheck.status).json(authCheck.body);
      return;
    }

    pushLog('supervisor', `Demo verification invoked by staff user ${authCheck.username ?? 'unknown'}`);
    const resolved = resolveRustBinary();
    const demoArgs = [...resolved.args, 'demo'];
    try {
      const { stdout, stderr } = await execFileAsync(resolved.cmd, demoArgs, {
        cwd: process.cwd(),
        env: buildRustEnv(),
        timeout: 60000,
        maxBuffer: 1024 * 1024,
      });
      res.json({
        ok: true,
        exit_code: 0,
        output: stdout + (stderr ? `\n${stderr}` : ''),
      });
    } catch (err: unknown) {
      const e = err as { code?: number; stdout?: string; stderr?: string; message?: string };
      res.status(200).json({
        ok: false,
        exit_code: typeof e.code === 'number' ? e.code : 1,
        output: `${e.stdout || ''}\n${e.stderr || e.message || 'Demo failed'}`.trim(),
      });
    }
  });

  // Restart supervised Rust server process (staff-only)
  app.post('/api/platform/restart-rust', async (req: Request, res: Response) => {
    const authCheck = await verifyStaffAuthorization(req, res);
    if (!authCheck.ok) {
      res.status(authCheck.status).json(authCheck.body);
      return;
    }
    pushLog('supervisor', `Restart requested by staff user ${authCheck.username ?? 'unknown'}`);
    if (rustChild) {
      rustChild.kill('SIGTERM');
    }
    res.json({ ok: true, message: 'Restarting authoritative Rust server process...' });
  });

  // Proxy Rust HTTP gateway routes
  app.get('/health', (req, res) => void proxyToRust(req, res, '/health'));
  app.get('/metrics', (req, res) => void proxyToRust(req, res, '/metrics'));
  app.use('/api/v1', (req, res) => {
    void proxyToRust(req, res, `/api/v1${req.url}`);
  });

  const server = http.createServer(app);

  // Proxy /ws upgrades transparently to Rust Axum WebSocket gateway
  const wss = new WebSocketServer({ noServer: true });
  server.on('upgrade', (req, socket, head) => {
    const reqPath = (req.url ?? '').split('?')[0];
    if (reqPath === '/ws') {
      wss.handleUpgrade(req, socket, head, (clientWs) => {
        const upstreamWs = new WebSocket(`${RUST_WS_ORIGIN}/ws`);
        const pendingMessages: string[] = [];

        upstreamWs.on('open', () => {
          while (pendingMessages.length > 0) {
            const msg = pendingMessages.shift();
            if (msg !== undefined) upstreamWs.send(msg);
          }
        });

        clientWs.on('message', (data) => {
          const text = data.toString();
          if (upstreamWs.readyState === WebSocket.OPEN) {
            upstreamWs.send(text);
          } else if (upstreamWs.readyState === WebSocket.CONNECTING) {
            pendingMessages.push(text);
          }
        });

        upstreamWs.on('message', (data) => {
          if (clientWs.readyState === WebSocket.OPEN) {
            clientWs.send(data.toString());
          }
        });

        const closeBoth = () => {
          if (clientWs.readyState === WebSocket.OPEN) clientWs.close();
          if (upstreamWs.readyState === WebSocket.OPEN) upstreamWs.close();
        };

        clientWs.on('close', closeBoth);
        upstreamWs.on('close', closeBoth);
        upstreamWs.on('error', closeBoth);
        clientWs.on('error', closeBoth);
      });
    } else if (process.env.NODE_ENV === 'production') {
      socket.destroy();
    }
  });

  if (process.env.NODE_ENV !== 'production') {
    const { createServer: createViteServer } = await import('vite');
    const vite = await createViteServer({
      server: {
        middlewareMode: true,
        hmr: process.env.DISABLE_HMR !== 'true' ? { server } : false,
      },
      appType: 'spa',
    });
    app.use(vite.middlewares);
  } else {
    const distDir = path.resolve(process.cwd(), 'dist');
    app.use(express.static(distDir));
    app.get('*', (_req, res) => {
      res.sendFile(path.join(distDir, 'index.html'));
    });
  }

  server.listen(PORT, '0.0.0.0', () => {
    pushLog('supervisor', `MOLDWARD Ops Console listening on http://0.0.0.0:${PORT}`);
    console.log(`MOLDWARD Ops Console listening on http://0.0.0.0:${PORT}`);
  });

  const shutdown = () => {
    isShuttingDown = true;
    pushLog('supervisor', 'Supervisor shutting down');
    if (rustChild) {
      rustChild.kill('SIGTERM');
    }
    server.close(() => process.exit(0));
  };
  process.on('SIGINT', shutdown);
  process.on('SIGTERM', shutdown);
}

void bootstrap();
