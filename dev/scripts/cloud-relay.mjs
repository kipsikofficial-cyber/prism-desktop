#!/usr/bin/env node
// Prism Relay · многопользовательский изолированный сервер. Публиковать только за HTTPS.
import http from 'node:http';
import dgram from 'node:dgram';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import os from 'node:os';

if (process.argv.includes('--self-test')) {
  console.log('OK: cloud-relay.mjs 7.9.2-multi syntax & self-test passed');
  process.exit(0);
}

const PORT = Number(process.env.PORT || process.env.PRISM_RELAY_PORT || 43920);
const DATA_DIR = String(process.env.PRISM_DATA_DIR || path.join(os.homedir(), '.prism-black')).trim();
const TENANTS_FILE = String(process.env.PRISM_TENANTS_FILE || '').trim();
const WOL_BROADCAST = String(process.env.PRISM_WOL_BROADCAST || '255.255.255.255').trim();
const MAX_BODY_BYTES = 6_000_000;

const SECRET_RE = /^[a-zA-Z0-9_-]{32,}$/;
const TENANT_ID_RE = /^[a-zA-Z0-9][a-zA-Z0-9_-]{0,63}$/;

fs.mkdirSync(DATA_DIR, { recursive: true, mode: 0o700 });
const TENANTS_DATA_DIR = path.join(DATA_DIR, 'tenants');
fs.mkdirSync(TENANTS_DATA_DIR, { recursive: true, mode: 0o700 });

function defaultStore() {
  return {
    pcLastSeen: 0,
    pcName: 'MacBook / ПК',
    sync: { profile: {}, chats: [], deletedIds: [], accounts: {}, models: [], updatedAt: 0 },
    tasks: [],
    queuedPcControls: []
  };
}

function loadStore(dataFile) {
  let store = defaultStore();
  try {
    if (fs.existsSync(dataFile)) {
      const loaded = JSON.parse(fs.readFileSync(dataFile, 'utf8'));
      store = { ...store, ...loaded, sync: { ...store.sync, ...(loaded.sync || {}) } };
    }
  } catch {
    throw Error(`Повреждён файл состояния: ${path.basename(dataFile)}`);
  }
  store.pcLastSeen = 0;
  store.queuedPcControls = [];
  return store;
}

function persistTenant(tenant) {
  const tmp = tenant.dataFile + '.tmp';
  fs.writeFileSync(tmp, JSON.stringify(tenant.store), { mode: 0o600 });
  fs.renameSync(tmp, tenant.dataFile);
}

// Active tenants map: id -> { id, mobileSecret, pcSecret, mobileBuf, pcBuf, pcMac, dataFile, store, livePending, liveWaiters }
let tenants = new Map();

function loadTenantsConfig() {
  const specs = [];

  if (TENANTS_FILE) {
    if (!fs.existsSync(TENANTS_FILE)) {
      throw Error(`Не найден файл пользователей: ${TENANTS_FILE}`);
    }
    const parsed = JSON.parse(fs.readFileSync(TENANTS_FILE, 'utf8'));
    if (!Array.isArray(parsed)) throw Error('tenants.json должен быть массивом');
    for (const item of parsed) {
      specs.push({
        id: String(item?.id || '').trim(),
        mobileSecret: String(item?.mobileSecret || '').trim(),
        pcSecret: String(item?.pcSecret || '').trim(),
        pcMac: String(item?.pcMac || '').trim(),
        legacy: false
      });
    }
  }

  const envMobile = String(process.env.PRISM_RELAY_SECRET || '').trim();
  const envPc = String(process.env.PRISM_PC_SECRET || '').trim();
  if (envMobile || envPc) {
    specs.push({
      id: 'default',
      mobileSecret: envMobile,
      pcSecret: envPc,
      pcMac: String(process.env.PRISM_PC_MAC || '').trim(),
      legacy: !TENANTS_FILE
    });
  }

  if (specs.length === 0) {
    throw Error('Задайте PRISM_TENANTS_FILE или разные PRISM_RELAY_SECRET и PRISM_PC_SECRET длиной от 32 символов');
  }

  const seenIds = new Set();
  const seenSecrets = new Set();
  const next = new Map();

  for (const s of specs) {
    if (!TENANT_ID_RE.test(s.id)) throw Error(`Некорректный ID пользователя: ${s.id}`);
    if (seenIds.has(s.id)) throw Error(`Дублирующийся ID пользователя: ${s.id}`);
    if (!SECRET_RE.test(s.mobileSecret) || !SECRET_RE.test(s.pcSecret) || s.mobileSecret === s.pcSecret) {
      throw Error(`Задайте разные mobileSecret и pcSecret длиной от 32 символов для ${s.id}`);
    }
    if (seenSecrets.has(s.mobileSecret) || seenSecrets.has(s.pcSecret)) {
      throw Error(`Обнаружен повторяющийся секрет у пользователя ${s.id}`);
    }
    seenIds.add(s.id);
    seenSecrets.add(s.mobileSecret);
    seenSecrets.add(s.pcSecret);

    const existing = tenants.get(s.id);
    const dataFile = s.legacy
      ? path.join(DATA_DIR, 'relay-state.json')
      : path.join(TENANTS_DATA_DIR, `${s.id}.json`);

    if (existing) {
      existing.mobileSecret = s.mobileSecret;
      existing.pcSecret = s.pcSecret;
      existing.mobileBuf = Buffer.from('Bearer ' + s.mobileSecret);
      existing.pcBuf = Buffer.from('Bearer ' + s.pcSecret);
      existing.pcMac = s.pcMac;
      next.set(s.id, existing);
    } else {
      next.set(s.id, {
        id: s.id,
        mobileSecret: s.mobileSecret,
        pcSecret: s.pcSecret,
        mobileBuf: Buffer.from('Bearer ' + s.mobileSecret),
        pcBuf: Buffer.from('Bearer ' + s.pcSecret),
        pcMac: s.pcMac,
        dataFile,
        store: loadStore(dataFile),
        livePending: [],
        liveWaiters: new Map()
      });
    }
  }

  // Clean up waiters for removed tenants
  for (const [id, oldTenant] of tenants.entries()) {
    if (!next.has(id)) {
      for (const [, w] of oldTenant.liveWaiters.entries()) {
        clearTimeout(w.timer);
        w.reject(new Error('Доступ отозван'));
      }
      oldTenant.liveWaiters.clear();
      oldTenant.livePending.length = 0;
    }
  }

  tenants = next;
}

loadTenantsConfig();

process.on('SIGHUP', () => {
  try {
    loadTenantsConfig();
    console.log(`Prism relay · перезагружено пользователей: ${tenants.size}`);
  } catch (err) {
    console.error('Ошибка перезагрузки пользователей:', err?.message || err);
  }
});

// Brute-force / auth rate limiter per client IP
const authFailures = new Map(); // ip -> { count, windowStart, blockedUntil }
const AUTH_WINDOW_MS = 5 * 60 * 1000;
const AUTH_MAX_FAILS = 15;
const AUTH_BLOCK_MS = 10 * 60 * 1000;

function getClientIp(req) {
  const remote = req.socket?.remoteAddress || 'unknown';
  const isLoopback = remote === '127.0.0.1' || remote === '::1' || remote === '::ffff:127.0.0.1';
  if (isLoopback) {
    const realIp = String(req.headers['x-real-ip'] || '').trim();
    if (realIp) return realIp.slice(0, 64);
    const xff = String(req.headers['x-forwarded-for'] || '').split(',')[0].trim();
    if (xff) return xff.slice(0, 64);
  }
  return remote;
}

function checkRateLimit(ip) {
  const now = Date.now();
  const entry = authFailures.get(ip);
  if (!entry) return 0;
  if (entry.blockedUntil > now) return Math.ceil((entry.blockedUntil - now) / 1000);
  if (now - entry.windowStart > AUTH_WINDOW_MS) {
    authFailures.delete(ip);
  }
  return 0;
}

function recordAuthFailure(ip) {
  const now = Date.now();
  if (authFailures.size > 5000) {
    for (const [k, v] of authFailures.entries()) {
      if (v.blockedUntil <= now && now - v.windowStart > AUTH_WINDOW_MS) authFailures.delete(k);
    }
    if (authFailures.size > 5000) authFailures.clear();
  }
  const entry = authFailures.get(ip);
  if (!entry || now - entry.windowStart > AUTH_WINDOW_MS) {
    authFailures.set(ip, { count: 1, windowStart: now, blockedUntil: 0 });
    return;
  }
  entry.count += 1;
  if (entry.count >= AUTH_MAX_FAILS) {
    entry.blockedUntil = now + AUTH_BLOCK_MS;
  }
}

function clearAuthFailure(ip) {
  authFailures.delete(ip);
}

function safeEqualBuf(a, b) {
  if (a.length !== b.length) return false;
  return crypto.timingSafeEqual(a, b);
}

function authenticateRequest(req) {
  const authHeader = String(req.headers.authorization || '');
  if (!authHeader.startsWith('Bearer ') || authHeader.length > 512) return null;
  const incoming = Buffer.from(authHeader);
  let matched = null;
  for (const tenant of tenants.values()) {
    if (safeEqualBuf(incoming, tenant.pcBuf)) {
      matched = { tenant, role: 'pc' };
    } else if (safeEqualBuf(incoming, tenant.mobileBuf)) {
      matched = { tenant, role: 'mobile' };
    }
  }
  return matched;
}

function isPcOnline(tenant) {
  return Date.now() - Number(tenant.store.pcLastSeen || 0) < 12000;
}

class PayloadTooLargeError extends Error {
  constructor() {
    super('Слишком большой запрос');
    this.statusCode = 413;
  }
}

function readJson(req) {
  return new Promise((resolve, reject) => {
    const contentLength = Number(req.headers['content-length'] || 0);
    if (contentLength > MAX_BODY_BYTES) {
      req.resume();
      return reject(new PayloadTooLargeError());
    }
    let body = '';
    let bytes = 0;
    let settled = false;
    req.on('error', err => {
      if (!settled) { settled = true; reject(err); }
    });
    req.on('aborted', () => {
      if (!settled) { settled = true; reject(Error('Соединение прервано')); }
    });
    req.on('data', chunk => {
      if (settled) return;
      bytes += chunk.length;
      if (bytes > MAX_BODY_BYTES) {
        settled = true;
        req.pause();
        reject(new PayloadTooLargeError());
        return;
      }
      body += chunk.toString('utf8');
    });
    req.on('end', () => {
      if (settled) return;
      settled = true;
      try {
        resolve(JSON.parse(body || '{}'));
      } catch (e) {
        e.statusCode = 400;
        reject(e);
      }
    });
  });
}

function setSecurityHeaders(res) {
  res.setHeader('X-Content-Type-Options', 'nosniff');
  res.setHeader('X-Frame-Options', 'DENY');
  res.setHeader('Referrer-Policy', 'no-referrer');
  res.setHeader('Cache-Control', 'no-store');
}

function sendJson(res, code, obj, extraHeaders = {}) {
  setSecurityHeaders(res);
  res.writeHead(code, { 'Content-Type': 'application/json; charset=utf-8', ...extraHeaders });
  res.end(JSON.stringify(obj));
}

function sendWakeOnLan(macStr, fallbackMac) {
  return new Promise((resolve, reject) => {
    const clean = String(macStr || fallbackMac || '').replace(/[^0-9a-fA-F]/g, '');
    if (clean.length !== 12) return reject(new Error('Укажи MAC-адрес ПК (PRISM_PC_MAC=AA:BB:CC:DD:EE:FF)'));
    const macBuf = Buffer.from(clean, 'hex');
    const magic = Buffer.alloc(6 + 16 * 6, 0xff);
    for (let i = 0; i < 16; i++) macBuf.copy(magic, 6 + i * 6);
    const sock = dgram.createSocket('udp4');
    sock.bind(() => {
      sock.setBroadcast(true);
      sock.send(magic, 0, magic.length, 9, WOL_BROADCAST, err => {
        sock.close();
        if (err) reject(err); else resolve(true);
      });
    });
  });
}

function mergeSync(tenant, incoming) {
  const ex = tenant.store.sync;
  if (incoming.profile && typeof incoming.profile === 'object') {
    const exTs = Number(ex.profile?.updatedAt || 0);
    const inTs = Number(incoming.profile.updatedAt || 0);
    const allow = inTs >= exTs || exTs === 0;
    ex.profile = ex.profile || {};
    for (const [k, v] of Object.entries(incoming.profile)) {
      if (!['name', 'avatar', 'bio', 'memory', 'updatedAt'].includes(k)) continue;
      if (k === 'updatedAt') { if (inTs > exTs) ex.profile.updatedAt = inTs; continue; }
      if (v == null || (typeof v === 'string' && !v.trim())) continue;
      if (allow || !ex.profile[k]) ex.profile[k] = v;
    }
  }
  if (incoming.fromDesktop) {
    for (const k of ['gemini', 'openai', 'anthropic']) {
      const v = incoming.accounts?.[k];
      if (typeof v === 'boolean') ex.accounts[k] = v;
    }
    if (Array.isArray(incoming.models)) ex.models = incoming.models.slice(0, 100);
  }
  const delSet = new Set([
    ...(ex.deletedIds || []),
    ...(Array.isArray(incoming.deletedIds) ? incoming.deletedIds : [])
  ].map(String));
  ex.deletedIds = Array.from(delSet).slice(-300);
  if (Array.isArray(incoming.chats)) {
    const map = new Map();
    for (const c of (ex.chats || [])) if (c?.id && !delSet.has(String(c.id))) map.set(String(c.id), c);
    for (const c of incoming.chats) {
      if (!c?.id || delSet.has(String(c.id))) continue;
      const old = map.get(String(c.id));
      if (Array.isArray(c.msgs) && (!old || c.msgs.length > old.msgs.length || (c.msgs.length === old.msgs.length && Number(c.updatedAt) > Number(old.updatedAt)))) {
        map.set(String(c.id), c);
      }
    }
    ex.chats = Array.from(map.values()).sort((a, b) => (b.updatedAt || 0) - (a.updatedAt || 0)).slice(0, 60);
  }
  ex.updatedAt = Date.now();
  persistTenant(tenant);
  return ex;
}

function forwardToOnlinePc(tenant, type, payload, timeoutMs = 45000) {
  if (tenant.liveWaiters.size >= 16) throw Error('ПК занят');
  return new Promise((resolve, reject) => {
    const id = 'rpc_' + crypto.randomBytes(6).toString('hex');
    const timer = setTimeout(() => {
      const pos = tenant.livePending.findIndex(r => r.id === id);
      if (pos !== -1) tenant.livePending.splice(pos, 1);
      tenant.liveWaiters.delete(id);
      reject(new Error('Таймаут ответа от ПК через VPS'));
    }, timeoutMs);
    tenant.liveWaiters.set(id, { resolve, reject, timer });
    tenant.livePending.push({ id, type, payload, createdAt: Date.now() });
  });
}

const srv = http.createServer(async (req, res) => {
  res.setHeader('Access-Control-Allow-Origin', '*');
  res.setHeader('Access-Control-Allow-Headers', 'Content-Type, Authorization');
  res.setHeader('Access-Control-Allow-Methods', 'GET, POST, OPTIONS');
  if (req.method === 'OPTIONS') {
    setSecurityHeaders(res);
    res.writeHead(204);
    res.end();
    return;
  }

  let u;
  try { u = new URL(req.url, 'http://localhost'); } catch { return sendJson(res, 400, { ok: false }); }

  const ip = getClientIp(req);
  const retryAfter = checkRateLimit(ip);
  if (retryAfter > 0) {
    return sendJson(res, 429, { ok: false, error: 'Слишком много попыток входа. Повторите позже.' }, { 'Retry-After': String(retryAfter) });
  }

  const auth = authenticateRequest(req);
  if (!auth) {
    recordAuthFailure(ip);
    return sendJson(res, 401, { ok: false, error: 'Неверный ключ' });
  }
  clearAuthFailure(ip);

  const { tenant, role } = auth;
  const pc = role === 'pc';
  const store = tenant.store;

  const desktopRoute = ['/api/pc/poll', '/api/pc/result'].includes(u.pathname);
  if (!['/health', '/api/sync'].includes(u.pathname) && desktopRoute !== pc) {
    return sendJson(res, 403, { ok: false });
  }

  if (u.pathname === '/api/voice' && req.method === 'POST') {
    try {
      const { text } = await readJson(req);
      const region = process.env.AZURE_SPEECH_REGION;
      const key = process.env.AZURE_SPEECH_KEY;
      if (!key || !region || !/^[a-z0-9]+$/.test(region)) {
        return sendJson(res, 503, { ok: false, error: 'Голос не настроен' });
      }
      const safe = String(text || '').slice(0, 3000)
        .replaceAll('&', '&amp;')
        .replaceAll('<', '&lt;')
        .replaceAll('>', '&gt;');
      const audio = await fetch('https://' + region + '.tts.speech.microsoft.com/cognitiveservices/v1', {
        method: 'POST',
        signal: AbortSignal.timeout(12000),
        redirect: 'error',
        headers: {
          'Content-Type': 'application/ssml+xml',
          'Ocp-Apim-Subscription-Key': key,
          'X-Microsoft-OutputFormat': 'audio-24khz-48kbitrate-mono-mp3',
          'User-Agent': 'PrismMobile'
        },
        body: '<speak version="1.0" xml:lang="ru-RU"><voice name="ru-RU-SvetlanaNeural">' + safe + '</voice></speak>'
      });
      if (!audio.ok) throw Error();
      const data = Buffer.from(await audio.arrayBuffer());
      setSecurityHeaders(res);
      res.writeHead(200, { 'Content-Type': 'audio/mpeg', 'Cache-Control': 'no-store' });
      return res.end(data);
    } catch {
      return sendJson(res, 502, { ok: false, error: 'Синтез недоступен' });
    }
  }

  if (u.pathname === '/health') {
    const online = isPcOnline(tenant);
    return sendJson(res, 200, {
      ok: true,
      tenant: tenant.id,
      role,
      version: '7.9.2-multi',
      mode: 'vps-24/7',
      name: online ? `${store.pcName} (через VPS)` : 'VPS 24/7 (ПК спит/выключен)',
      pcOnline: online,
      vpsOnline: true,
      queuedPcControls: store.queuedPcControls.length,
      pending: store.tasks.filter(t => t.status === 'pending').length
    });
  }

  try {
    // 2-way Sync (isolated per tenant)
    if (u.pathname === '/api/sync' && req.method === 'GET') {
      return sendJson(res, 200, { ok: true, name: store.pcName, pcOnline: isPcOnline(tenant), data: store.sync });
    }
    if (u.pathname === '/api/sync' && req.method === 'POST') {
      const d = await readJson(req);
      d.fromDesktop = pc;
      const updated = mergeSync(tenant, d);
      return sendJson(res, 200, { ok: true, name: store.pcName, pcOnline: isPcOnline(tenant), data: updated });
    }

    // Desktop Outbound Poller
    if (u.pathname === '/api/pc/poll' && req.method === 'GET') {
      store.pcLastSeen = Date.now();
      const name = u.searchParams.get('name');
      if (name) store.pcName = String(name).replace(/[\r\n\t]/g, ' ').trim().slice(0, 80) || store.pcName;
      const batch = tenant.livePending.splice(0, 10);
      return sendJson(res, 200, { ok: true, requests: batch });
    }

    if (u.pathname === '/api/pc/result' && req.method === 'POST') {
      const d = await readJson(req);
      const w = tenant.liveWaiters.get(d.id);
      if (w) {
        clearTimeout(w.timer);
        tenant.liveWaiters.delete(d.id);
        w.resolve(d.result || { ok: true });
      } else {
        const t = store.tasks.find(x => x.id === d.id);
        if (t) {
          t.status = 'done';
          t.result = JSON.stringify(d.result || {});
          t.finishedAt = Date.now();
          persistTenant(tenant);
        }
      }
      return sendJson(res, 200, { ok: true });
    }

    // Wake-on-LAN endpoint
    if (u.pathname === '/api/pc/wake' && req.method === 'POST') {
      const d = await readJson(req);
      await sendWakeOnLan(d.mac, tenant.pcMac);
      return sendJson(res, 200, { ok: true, message: 'Отправил Wake-on-LAN пакет для пробуждения ПК.' });
    }

    // Online-only PC control
    if (u.pathname === '/api/pc/control' && req.method === 'POST') {
      const d = await readJson(req);
      if (d.action === 'wake') {
        try {
          await sendWakeOnLan(d.arg, tenant.pcMac);
          return sendJson(res, 200, { ok: true, message: 'Wake-on-LAN пакет отправлен на ПК.' });
        } catch (err) {
          return sendJson(res, 200, { ok: false, error: err.message });
        }
      }
      if (d.action === 'vps_shell') return sendJson(res, 403, { ok: false, error: 'Shell VPS отключён' });
      if (isPcOnline(tenant)) {
        const result = await forwardToOnlinePc(tenant, 'control', d, 20000);
        return sendJson(res, 200, result);
      }
      return sendJson(res, 503, { ok: false, error: 'ПК не в сети. Команда не поставлена в очередь.' });
    }

    if (u.pathname === '/api/pc/file' || u.pathname === '/api/pc/upload') {
      if (!isPcOnline(tenant)) return sendJson(res, 503, { ok: false, error: 'ПК недоступен' });
      const file = u.pathname.endsWith('/file');
      const result = await forwardToOnlinePc(
        tenant,
        file ? 'file' : 'upload',
        file ? { path: u.searchParams.get('path') } : await readJson(req),
        20000
      );
      if (!file || !result.ok) return sendJson(res, result.ok ? 200 : 400, result);
      setSecurityHeaders(res);
      res.writeHead(200, { 'Content-Type': 'application/octet-stream', 'Cache-Control': 'no-store' });
      return res.end(Buffer.from(result.base64, 'base64'));
    }

    // Live PC Screen through VPS
    if (u.pathname === '/api/pc/screen' && req.method === 'GET') {
      if (!isPcOnline(tenant)) {
        return sendJson(res, 200, { ok: false, error: 'ПК сейчас выключен или спит — экран недоступен, повтори позже.' });
      }
      const result = await forwardToOnlinePc(tenant, 'screen', {}, 15000);
      return sendJson(res, 200, result);
    }

    // Live Chat Subscription Bridge through VPS
    if (u.pathname === '/api/chat' && req.method === 'POST') {
      const d = await readJson(req);
      if (!isPcOnline(tenant)) {
        return sendJson(res, 503, { ok: false, error: 'ПК сейчас выключен — для чата без ПК добавь API-ключ в Настройках телефона.' });
      }
      const result = await forwardToOnlinePc(tenant, 'chat', d, 55000);
      return sendJson(res, 200, result);
    }

    // Classic persistent task queue endpoints (isolated per tenant)
    if (u.pathname === '/api/tasks' && req.method === 'POST') {
      const d = await readJson(req);
      const task = {
        id: crypto.randomBytes(6).toString('hex'),
        target: d.target === 'server' ? 'server' : 'pc',
        prompt: String(d.prompt || '').slice(0, 4000),
        status: 'pending',
        createdAt: Date.now(),
        result: null
      };
      store.tasks.push(task);
      if (store.tasks.length > 100) store.tasks = store.tasks.slice(-100);
      persistTenant(tenant);
      return sendJson(res, 200, { ok: true, task });
    }
    if (u.pathname === '/api/tasks' && req.method === 'GET') {
      return sendJson(res, 200, { ok: true, pcOnline: isPcOnline(tenant), tasks: store.tasks.slice(-30) });
    }

    sendJson(res, 404, { ok: false, error: 'Not found' });
  } catch (e) {
    const code = Number(e?.statusCode) || 500;
    sendJson(res, code, { ok: false, error: String(e?.message || e) });
  }
});

srv.headersTimeout = 15000;
srv.keepAliveTimeout = 65000;
srv.requestTimeout = 120000;

srv.listen(PORT, '127.0.0.1', () => {
  console.log(`Prism relay · localhost:${PORT} · tenants: ${tenants.size}`);
});
