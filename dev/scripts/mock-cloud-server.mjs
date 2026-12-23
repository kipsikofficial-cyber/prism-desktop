#!/usr/bin/env node
/**
 * Prism v9.3.0 — Standalone Local Mock Cloud Server (Contract Verification Only)
 * Implements /api/auth/register, /api/auth/login, /api/auth/google (strict token validation),
 * /api/cloud/pull, /api/cloud/push (optimistic version concurrency + 409 conflict),
 * and /api/test/fault (503 / timeout simulation).
 * NEVER connects to any real VPS or external service.
 */
import http from 'node:http';
import crypto from 'node:crypto';

export function createMockCloudServer() {
  const users = new Map();       // login -> { id, login, name, passHash }
  const tokens = new Map();      // token -> userId
  const vaults = new Map();      // userId -> { version, snapshot, updatedAt }
  const receivedPayloads = [];   // audit log for tests
  let faultMode = null;          // null | '503' | 'timeout'

  const hashPass = (pw) => crypto.createHash('sha256').update(String(pw)).digest('hex');

  function sendJson(res, status, obj) {
    res.writeHead(status, {
      'Content-Type': 'application/json; charset=utf-8',
      'Access-Control-Allow-Origin': '*',
      'Access-Control-Allow-Headers': 'Content-Type, Authorization',
      'Access-Control-Allow-Methods': 'GET, POST, OPTIONS'
    });
    res.end(JSON.stringify(obj));
  }

  async function readJson(req) {
    const chunks = [];
    for await (const c of req) chunks.push(c);
    const raw = Buffer.concat(chunks).toString('utf8').trim();
    return raw ? JSON.parse(raw) : {};
  }

  function getAuthUser(req) {
    const auth = String(req.headers.authorization || '');
    const tok = auth.startsWith('Bearer ') ? auth.slice(7).trim() : '';
    const uid = tokens.get(tok);
    if (!uid) return null;
    for (const u of users.values()) if (u.id === uid) return u;
    return null;
  }

  const server = http.createServer(async (req, res) => {
    if (req.method === 'OPTIONS') return sendJson(res, 204, {});
    const url = new URL(req.url, 'http://127.0.0.1');

    if (url.pathname === '/api/test/fault' && req.method === 'POST') {
      const body = await readJson(req);
      faultMode = body.mode || null;
      return sendJson(res, 200, { ok: true, faultMode });
    }

    if (url.pathname.startsWith('/api/cloud/')) {
      if (faultMode === '503') {
        return sendJson(res, 503, { ok: false, error: 'Service temporarily unavailable (simulated 503)' });
      }
      if (faultMode === 'timeout') {
        await new Promise(r => setTimeout(r, 3000));
        return sendJson(res, 504, { ok: false, error: 'Gateway timeout (simulated)' });
      }
    }

    try {
      if (url.pathname === '/api/auth/register' && req.method === 'POST') {
        const body = await readJson(req);
        const login = String(body.login || '').trim().toLowerCase();
        const password = String(body.password || '');
        const name = String(body.name || login.split('@')[0] || 'User').trim();
        if (!login || password.length < 6) return sendJson(res, 400, { ok: false, error: 'Invalid credentials' });
        if (users.has(login)) return sendJson(res, 409, { ok: false, error: 'Account already exists' });
        const user = { id: 'u_' + crypto.randomBytes(6).toString('hex'), login, name, passHash: hashPass(password) };
        users.set(login, user);
        const token = 'tok_' + crypto.randomBytes(16).toString('hex');
        tokens.set(token, user.id);
        return sendJson(res, 200, { ok: true, token, user: { id: user.id, login: user.login, name: user.name } });
      }

      if (url.pathname === '/api/auth/login' && req.method === 'POST') {
        const body = await readJson(req);
        const login = String(body.login || '').trim().toLowerCase();
        const password = String(body.password || '');
        const user = users.get(login);
        if (!user || user.passHash !== hashPass(password)) {
          return sendJson(res, 401, { ok: false, error: 'Invalid login or password' });
        }
        const token = 'tok_' + crypto.randomBytes(16).toString('hex');
        tokens.set(token, user.id);
        return sendJson(res, 200, { ok: true, token, user: { id: user.id, login: user.login, name: user.name } });
      }

      if (url.pathname === '/api/auth/google' && req.method === 'POST') {
        const body = await readJson(req);
        const idToken = String(body.idToken || '').trim();
        // Reject email-only payloads or malformed/forged ID tokens strictly
        if (!idToken || idToken.split('.').length !== 3 || !idToken.startsWith('valid_mock_google.')) {
          return sendJson(res, 401, { ok: false, error: 'Invalid or missing Google OAuth ID token' });
        }
        const email = idToken.split('.')[1] + '@gmail.com';
        let user = users.get(email);
        if (!user) {
          user = { id: 'g_' + crypto.randomBytes(6).toString('hex'), login: email, name: body.name || 'Google User', passHash: '' };
          users.set(email, user);
        }
        const token = 'tok_' + crypto.randomBytes(16).toString('hex');
        tokens.set(token, user.id);
        return sendJson(res, 200, { ok: true, token, user: { id: user.id, login: user.login, name: user.name } });
      }

      if (url.pathname === '/api/cloud/pull' && req.method === 'GET') {
        const user = getAuthUser(req);
        if (!user) return sendJson(res, 401, { ok: false, error: 'Unauthorized' });
        const vault = vaults.get(user.id) || { version: 0, snapshot: null, updatedAt: 0 };
        return sendJson(res, 200, { ok: true, version: vault.version, snapshot: vault.snapshot, updatedAt: vault.updatedAt });
      }

      if (url.pathname === '/api/cloud/push' && req.method === 'POST') {
        const user = getAuthUser(req);
        if (!user) return sendJson(res, 401, { ok: false, error: 'Unauthorized' });
        const body = await readJson(req);
        receivedPayloads.push({ userId: user.id, body });
        const current = vaults.get(user.id) || { version: 0, snapshot: null, updatedAt: 0 };
        const baseVersion = typeof body.baseVersion === 'number' ? body.baseVersion : current.version;
        if (current.version > 0 && baseVersion < current.version) {
          return sendJson(res, 409, {
            ok: false,
            error: 'Version conflict',
            serverVersion: current.version,
            snapshot: current.snapshot
          });
        }
        const nextVersion = current.version + 1;
        vaults.set(user.id, { version: nextVersion, snapshot: body.snapshot || null, updatedAt: Date.now() });
        return sendJson(res, 200, { ok: true, version: nextVersion });
      }

      return sendJson(res, 404, { ok: false, error: 'Not found' });
    } catch (err) {
      return sendJson(res, 500, { ok: false, error: String(err?.message || err) });
    }
  });

  return {
    server,
    receivedPayloads,
    setFault(mode) { faultMode = mode; },
    async listen(port = 0) {
      await new Promise((resolve) => server.listen(port, '127.0.0.1', resolve));
      return `http://127.0.0.1:${server.address().port}`;
    },
    async close() {
      await new Promise((resolve) => server.close(resolve));
    }
  };
}

if (import.meta.url === `file://${process.argv[1]}`) {
  const mock = createMockCloudServer();
  mock.listen(Number(process.env.MOCK_PORT || 43999)).then((url) => {
    console.log(`Prism Mock Cloud Contract Server listening on ${url}`);
  });
}
