// Prism v9.3.0 — Hardened Prism ID Auth & Lossless Cloud Sync
// - Zero provider secrets, API keys, or CLI credentials ever enter cloud payloads
// - HTTPS-only transport (loopback http://127.0.0.1 allowed only for local mock testing)
// - Closable login modal ("Продолжить локально", Close button, Escape) — never blocks offline use
// - Real Google OAuth ID-token contract (honest "не настроено" if no OAuth client registered)
// - Strict per-account history isolation (Account A vs B) via PrismHistoryStore
// - Separate authState & syncState (HTTP 503 / timeout never shows false "Синхронизировано")
(function () {
  'use strict';

  const SESSION_KEY = 'prism_id_session_v2';
  const LEGACY_SESSION_KEY = 'prism_id_session_v1';
  const THREE_DAYS_MS = 3 * 24 * 60 * 60 * 1000;

  let session = loadSession();
  let authMode = 'login';
  let syncState = 'idle'; // 'idle' | 'syncing' | 'synced' | 'error'
  let lastSyncError = '';
  let syncing = false;

  function loadSession() {
    try {
      const raw = localStorage.getItem(SESSION_KEY) || localStorage.getItem(LEGACY_SESSION_KEY);
      if (raw) {
        const parsed = JSON.parse(raw);
        if (parsed && typeof parsed === 'object') {
          return {
            hubUrl: String(parsed.hubUrl || '').trim(),
            token: String(parsed.token || '').trim(),
            user: parsed.user && typeof parsed.user === 'object' ? parsed.user : null,
            cloudVersion: Number(parsed.cloudVersion) || 0,
            lastSyncAt: Number(parsed.lastSyncAt) || 0,
            dismissedWelcome: Boolean(parsed.dismissedWelcome)
          };
        }
      }
    } catch {}
    return { hubUrl: '', token: '', user: null, cloudVersion: 0, lastSyncAt: 0, dismissedWelcome: false };
  }

  function saveSession() {
    try {
      // Never store passwords or provider secrets in localStorage
      localStorage.setItem(SESSION_KEY, JSON.stringify({
        hubUrl: session.hubUrl || '',
        token: session.token || '',
        user: session.user || null,
        cloudVersion: Number(session.cloudVersion) || 0,
        lastSyncAt: Number(session.lastSyncAt) || 0,
        dismissedWelcome: Boolean(session.dismissedWelcome)
      }));
    } catch {}
  }

  function esc(s) {
    return String(s || '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }

  function getAccountKey() {
    if (session.token && session.user) {
      return window.PrismHistoryStore?.normalizeAccountKey?.(session.user)
        || `user:${String(session.user.id || session.user.login || 'default').toLowerCase()}`;
    }
    return 'local';
  }

  function validateHubUrl(raw) {
    const u = String(raw || '').trim().replace(/\/+$/, '');
    if (!u) throw new Error('Укажите HTTPS-адрес сервера Prism Hub.');
    let parsed;
    try { parsed = new URL(u); } catch { throw new Error('Некорректный URL сервера Prism Hub.'); }
    const isLoopback = ['127.0.0.1', 'localhost', '[::1]'].includes(parsed.hostname);
    if (parsed.protocol !== 'https:' && !(parsed.protocol === 'http:' && isLoopback)) {
      throw new Error('Для облачной авторизации и синхронизации требуется HTTPS (TLS).');
    }
    return parsed.origin;
  }

  function activeHub() {
    return validateHubUrl(session.hubUrl);
  }

  async function apiCall(path, method = 'GET', body = null) {
    const base = activeHub();
    const url = base + path;
    const tauriInvoke = window.__TAURI__?.core?.invoke || window.__TAURI_INTERNALS__?.invoke;
    if (typeof tauriInvoke === 'function') {
      return await tauriInvoke('prism_hub_request', {
        payload: { url, method, token: session.token || null, body: body || null }
      });
    }
    const headers = { 'Content-Type': 'application/json' };
    if (session.token) headers.Authorization = 'Bearer ' + session.token;
    const ctrl = typeof AbortController !== 'undefined' ? new AbortController() : null;
    const timer = ctrl ? setTimeout(() => ctrl.abort(), 12000) : 0;
    try {
      const resp = await fetch(url, {
        method,
        headers,
        body: body ? JSON.stringify(body) : undefined,
        signal: ctrl?.signal
      });
      const data = await resp.json().catch(() => ({}));
      if (!resp.ok) {
        const err = new Error(data?.error || `HTTP ${resp.status}`);
        err.status = resp.status;
        err.data = data;
        throw err;
      }
      return data;
    } finally {
      if (timer) clearTimeout(timer);
    }
  }

  // Lossless, secret-free cloud snapshot (NO 80-chat / 60-message cap, NO provider credentials)
  function buildCloudSnapshot() {
    const st = window.state || {};
    const s = st.s || {};
    const convs = Array.isArray(st.convs) ? st.convs : [];
    const now = Date.now();
    const rawSnap = {
      version: 930,
      exportedAt: now,
      device: { platform: navigator.userAgent.includes('Mac') ? 'macOS' : 'Windows', appVersion: '9.3.9' },
      profile: {
        userName: s.userName || session.user?.name || '',
        avatar: s.userAvatar || '',
        uiLang: s.uiLang || 'ru'
      },
      settings: {
        systemPrompt: s.systemPrompt || '',
        prompterMode: s.prompterMode || 'pro',
        prompterLang: s.prompterLang || 'ru',
        autoEffort: s.autoEffort !== false,
        effort: st.effort ?? 1,
        modelId: st.modelId || ''
      },
      convs: convs.map(c => ({
        id: c.id,
        title: c.title,
        pinned: Boolean(c.pinned),
        space: c.space === 'work' ? 'work' : 'personal',
        projectId: c.projectId || null,
        modelId: c.modelId || '',
        effort: c.effort ?? 1,
        createdMs: c.createdMs || now,
        updatedMs: c.updatedMs || now,
        revision: Number(c.revision) || 1,
        summary: c.summary || '',
        msgs: Array.isArray(c.msgs) ? c.msgs.map(m => ({
          id: m.id,
          role: m.role,
          text: m.text || '',
          time: m.time || '',
          modelId: m.modelId || '',
          effort: m.effort
        })) : []
      })),
      deletedIds: Array.isArray(st.deletedIds) ? st.deletedIds : [],
      projects: Array.isArray(st.projects) ? st.projects : []
    };
    return window.PrismHistoryStore?.stripSecretsDeep
      ? window.PrismHistoryStore.stripSecretsDeep(rawSnap)
      : rawSnap;
  }

  async function switchHistoryNamespace(accountKey, { mergeLocal = false } = {}) {
    if (!window.PrismHistoryStore || !window.state) return;
    const prevConvs = Array.isArray(window.state.convs) ? [...window.state.convs] : [];
    const rec = await window.PrismHistoryStore.loadAccount(accountKey);
    const nextConvs = mergeLocal
      ? window.PrismHistoryStore.mergeConversations(rec.convs, prevConvs, rec.deletedIds)
      : rec.convs;
    window.state.convs = nextConvs;
    window.state.activeConvId = nextConvs[0]?.id || null;
    await window.PrismHistoryStore.saveAccount(accountKey, nextConvs);
    try {
      window.renderSidebar?.();
      window.renderChat?.();
      window.save?.();
    } catch {}
  }

  let pendingCloudSnapshot = null;

  async function applyCloudSnapshot(snap) {
    if (!snap || typeof snap !== 'object' || !window.state) return false;
    const st = window.state;
    // Normalize legacy Hub v2 format (data.chats) into unified v9.3.10 snapshot.convs
    const remoteConvs = Array.isArray(snap.convs)
      ? snap.convs
      : (Array.isArray(snap.chats) ? snap.chats : null);
    // Defer replacing active streaming conversation objects so live tokens are never detached!
    const streamingConvIds = new Set(
      (st.convs || []).filter(c => c && window.isConvStreaming?.(c.id)).map(c => c.id)
    );
    if (streamingConvIds.size > 0) {
      pendingCloudSnapshot = snap;
      return true;
    }
    const s = st.s || (st.s = {});
    if (snap.profile) {
      if (snap.profile.userName) s.userName = snap.profile.userName;
      if (snap.profile.uiLang) s.uiLang = snap.profile.uiLang;
    }
    if (Array.isArray(remoteConvs)) {
      const mergedDeleted = Array.from(new Set([...(st.deletedIds || []), ...(snap.deletedIds || [])].map(String)));
      st.deletedIds = mergedDeleted;
      const merged = window.PrismHistoryStore?.mergeConversations
        ? window.PrismHistoryStore.mergeConversations(st.convs || [], remoteConvs, mergedDeleted)
        : remoteConvs;
      st.convs = merged;
      if (window.PrismHistoryStore?.saveAccount) {
        await window.PrismHistoryStore.saveAccount(getAccountKey(), merged, { deletedIds: mergedDeleted });
      }
    }
    try { window.renderSidebar?.(); window.renderChat?.(); window.save?.(); } catch {}
    return true;
  }

  async function flushPendingCloudSnapshot() {
    if (!pendingCloudSnapshot) return false;
    const snap = pendingCloudSnapshot;
    pendingCloudSnapshot = null;
    return applyCloudSnapshot(snap);
  }

  async function syncNow(direction = 'both', silent = false) {
    if (!session.token || syncing) return { ok: false, syncState, error: 'Не выполнен вход' };
    syncing = true;
    syncState = 'syncing';
    lastSyncError = '';
    updateSidebarPill();
    try {
      if (direction === 'pull' || direction === 'both') {
        const pulled = await apiCall('/api/cloud/pull', 'GET');
        if (typeof pulled?.version === 'number') session.cloudVersion = pulled.version;
        if (pulled?.snapshot) await applyCloudSnapshot(pulled.snapshot);
      }
      if (direction === 'push' || direction === 'both') {
        const snap = buildCloudSnapshot();
        try {
          const pushed = await apiCall('/api/cloud/push', 'POST', {
            baseVersion: session.cloudVersion || 0,
            snapshot: snap
          });
          if (typeof pushed?.version === 'number') session.cloudVersion = pushed.version;
        } catch (err) {
          // Handle optimistic concurrency 409 by pulling, merging losslessly, and retrying once
          if (err?.status === 409 && err?.data?.snapshot) {
            session.cloudVersion = Number(err.data.serverVersion) || session.cloudVersion;
            await applyCloudSnapshot(err.data.snapshot);
            const mergedSnap = buildCloudSnapshot();
            const retry = await apiCall('/api/cloud/push', 'POST', {
              baseVersion: session.cloudVersion,
              snapshot: mergedSnap
            });
            if (typeof retry?.version === 'number') session.cloudVersion = retry.version;
          } else {
            throw err;
          }
        }
      }
      session.lastSyncAt = Date.now();
      syncState = 'synced';
      lastSyncError = '';
      saveSession();
      updateSidebarPill();
      if (!silent) window.toast?.('Облако Prism синхронизировано');
      return { ok: true, syncState };
    } catch (e) {
      // Honest failure state: NEVER mark as "Синхронизировано" on 503/timeout/network error
      syncState = 'error';
      lastSyncError = String(e?.message || e || 'Ошибка синхронизации');
      updateSidebarPill();
      if (!silent) window.toast?.('Ошибка синхронизации: ' + lastSyncError);
      return { ok: false, syncState, error: lastSyncError };
    } finally {
      syncing = false;
    }
  }

  const PRISM_SVG = '<svg width="24" height="24" viewBox="0 0 24 24" fill="none"><path d="M12 2.5L21 19.5H3L12 2.5Z" stroke="#fff" stroke-width="1.8" stroke-linejoin="round"/><path d="M12 2.5V19.5" stroke="rgba(255,255,255,0.4)" stroke-width="1.3"/></svg>';
  const GOOGLE_SVG = '<svg width="17" height="17" viewBox="0 0 24 24"><path fill="#4285F4" d="M23.745 12.27c0-.7-.06-1.4-.19-2.07H12v4.51h6.6c-.29 1.52-1.14 2.82-2.4 3.68v3.05h3.88c2.27-2.09 3.665-5.17 3.665-9.17z"/><path fill="#34A853" d="M12 24c3.24 0 5.95-1.08 7.93-2.91l-3.88-3.05c-1.08.72-2.45 1.16-4.05 1.16-3.12 0-5.77-2.11-6.72-4.96H1.29v3.14C3.26 21.3 7.31 24 12 24z"/><path fill="#FBBC05" d="M5.28 14.24c-.24-.72-.38-1.49-.38-2.24s.14-1.52.38-2.24V6.62H1.29C.47 8.24 0 10.06 0 12s.47 3.76 1.29 5.38l3.99-3.14z"/><path fill="#EA4335" d="M12 4.75c1.77 0 3.35.61 4.6 1.8l3.42-3.42C17.95 1.19 15.24 0 12 0 7.31 0 3.26 2.7 1.29 6.62l3.99 3.14c.95-2.85 3.6-4.96 6.72-4.96z"/></svg>';

  function openAccountModal() {
    let modal = document.getElementById('prismAccountModal');
    if (!modal) {
      modal = document.createElement('div');
      modal.id = 'prismAccountModal';
      modal.className = 'pa-backdrop';
      modal.style.cssText = 'position:fixed;inset:0;z-index:99995;display:flex;align-items:center;justify-content:center;padding:20px;background:rgba(0,0,0,0.78);backdrop-filter:blur(10px);';
      modal.addEventListener('click', (e) => { if (e.target === modal) closeModal(); });
      document.body.appendChild(modal);
    }

    if (window.__prismAccEscHandler) {
      document.removeEventListener('keydown', window.__prismAccEscHandler);
    }
    function onEsc(e) {
      if (e.key === 'Escape') closeModal();
    }
    window.__prismAccEscHandler = onEsc;
    document.addEventListener('keydown', onEsc);

    function closeModal() {
      if (window.__prismAccEscHandler) {
        document.removeEventListener('keydown', window.__prismAccEscHandler);
        window.__prismAccEscHandler = null;
      }
      session.dismissedWelcome = true;
      saveSession();
      modal.remove();
    }

    if (session.token && session.user) {
      const statusText = syncState === 'synced'
        ? `Синхронизировано (${new Date(session.lastSyncAt).toLocaleTimeString()})`
        : syncState === 'syncing'
          ? 'Синхронизация…'
          : syncState === 'error'
            ? `Ошибка синхронизации: ${lastSyncError}`
            : 'Вход выполнен (синхронизация не запускалась)';

      modal.innerHTML = `<div class="pa-card" style="position:relative">
        <button type="button" id="paClose" aria-label="Закрыть" style="position:absolute;top:14px;right:14px;background:transparent;border:0;color:inherit;font-size:18px;cursor:pointer">✕</button>
        <div class="pa-brand">
          <div class="pa-logo">${PRISM_SVG}</div>
          <div class="pa-title">${esc(session.user.name || session.user.login)}</div>
          <div class="pa-sub">${esc(statusText)}</div>
        </div>
        <div style="font-size:12px;opacity:.75;margin:10px 0 14px;line-height:1.45">
          Секреты и API-ключи провайдеров хранятся только локально и никогда не передаются в облако.
        </div>
        <button type="button" class="pa-google-btn" id="paSyncNow">${syncState === 'error' ? 'Повторить синхронизацию' : 'Синхронизировать сейчас'}</button>
        <button type="button" class="pa-submit" id="paLogout" style="margin-top:8px;color:#f87171;border-color:rgba(248,113,113,0.28)">Выйти из аккаунта</button>
      </div>`;
      document.getElementById('paClose').onclick = closeModal;
      document.getElementById('paSyncNow').onclick = async (e) => {
        e.currentTarget.textContent = 'Синхронизация…';
        await syncNow('both', false);
        openAccountModal();
      };
      document.getElementById('paLogout').onclick = async () => {
        // Save current account history before isolating back to local namespace
        if (window.PrismHistoryStore && window.state) {
          await window.PrismHistoryStore.saveAccount(getAccountKey(), window.state.convs || []);
        }
        session = { hubUrl: session.hubUrl, token: '', user: null, cloudVersion: 0, lastSyncAt: 0, dismissedWelcome: true };
        syncState = 'idle';
        lastSyncError = '';
        saveSession();
        await switchHistoryNamespace('local', { mergeLocal: false });
        updateSidebarPill();
        window.toast?.('Вышли из Prism ID — история аккаунта изолирована');
        closeModal();
      };
      return;
    }

    const isReg = authMode === 'register';
    modal.innerHTML = `<div class="pa-card" style="position:relative">
      <button type="button" id="paClose" aria-label="Закрыть" style="position:absolute;top:14px;right:14px;background:transparent;border:0;color:inherit;font-size:18px;cursor:pointer">✕</button>
      <div class="pa-brand">
        <div class="pa-logo">${PRISM_SVG}</div>
        <div class="pa-title">Prism ID</div>
        <div class="pa-sub">Синхронизация чатов и настроек (HTTPS). Можно работать полностью локально.</div>
      </div>
      <div class="pa-seg">
        <button type="button" class="pa-seg-btn${!isReg ? ' active' : ''}" id="paTabLogin">Вход</button>
        <button type="button" class="pa-seg-btn${isReg ? ' active' : ''}" id="paTabReg">Регистрация</button>
      </div>
      <button type="button" class="pa-google-btn" id="paDoGoogle">${GOOGLE_SVG}<span>Войти через Google</span></button>
      <div class="pa-div">или по логину и паролю</div>
      <div class="pa-field"><input id="paHub" class="pa-inp" placeholder="HTTPS URL сервера Prism Hub" value="${esc(session.hubUrl || '')}"></div>
      ${isReg ? `<div class="pa-field"><input id="paName" class="pa-inp" placeholder="Твоё имя"></div>` : ''}
      <div class="pa-field"><input id="paLogin" class="pa-inp" placeholder="Логин или email" autocomplete="username"></div>
      <div class="pa-field">
        <input id="paPass" type="password" class="pa-inp" placeholder="Пароль (от 6 символов)" style="padding-right:38px" autocomplete="${isReg ? 'new-password' : 'current-password'}">
        <button type="button" class="pa-eye" id="paToggleEye" title="Показать пароль">👁</button>
      </div>
      <div class="pa-err" id="paErr" style="display:none"></div>
      <button type="button" class="pa-submit" id="paSubmit">${isReg ? 'Создать Prism ID' : 'Войти в Prism'}</button>
      <button type="button" class="pa-google-btn" id="paContinueLocal" style="margin-top:8px;opacity:0.88">Продолжить локально</button>
    </div>`;

    document.getElementById('paClose').onclick = closeModal;
    document.getElementById('paContinueLocal').onclick = closeModal;
    document.getElementById('paTabLogin').onclick = () => { authMode = 'login'; openAccountModal(); };
    document.getElementById('paTabReg').onclick = () => { authMode = 'register'; openAccountModal(); };
    document.getElementById('paToggleEye').onclick = () => {
      const p = document.getElementById('paPass');
      if (p) p.type = p.type === 'password' ? 'text' : 'password';
    };
    const setErr = (m) => { const e = document.getElementById('paErr'); if (e) { e.textContent = m; e.style.display = m ? 'block' : 'none'; } };

    document.getElementById('paSubmit').onclick = async (ev) => {
      setErr('');
      const hubEl = document.getElementById('paHub');
      if (hubEl) { session.hubUrl = hubEl.value.trim(); saveSession(); }
      const login = document.getElementById('paLogin').value.trim();
      const password = document.getElementById('paPass').value;
      const nameEl = document.getElementById('paName');
      const name = (nameEl?.value || window.state?.s?.userName || login.split('@')[0]).trim();
      if (!login || password.length < 6) return setErr('Введи логин/email и пароль не короче 6 символов.');
      const btn = ev.currentTarget;
      if (btn.disabled) return;
      btn.disabled = true;
      btn.textContent = isReg ? 'Создаю аккаунт…' : 'Вхожу…';
      try {
        const res = await apiCall(isReg ? '/api/auth/register' : '/api/auth/login', 'POST', { login, password, name });
        // Save local workspace before switching to authenticated account namespace
        const localCount = Array.isArray(window.state?.convs) ? window.state.convs.length : 0;
        if (window.PrismHistoryStore && window.state) {
          await window.PrismHistoryStore.saveAccount('local', window.state.convs || []);
        }
        session.token = res.token;
        session.user = res.user;
        session.cloudVersion = 0;
        session.dismissedWelcome = true;
        syncState = 'idle';
        saveSession();

        // Explicit confirmation before merging existing local chats into newly signed-in account
        const shouldMergeLocal = localCount > 0 && typeof window.confirm === 'function'
          ? window.confirm(`На этом устройстве найдено локальных чатов: ${localCount}. Объединить их с аккаунтом ${res.user.name || res.user.login}?`)
          : false;
        await switchHistoryNamespace(getAccountKey(), { mergeLocal: shouldMergeLocal });
        updateSidebarPill();

        const syncRes = await syncNow('both', true);
        if (syncRes.ok) {
          window.toast?.('Вход выполнен и облако синхронизировано');
        } else {
          window.toast?.(`Вход выполнен, но синхронизация не удалась (${syncRes.error}). Повтори в Prism ID.`);
        }
        closeModal();
      } catch (e) {
        btn.textContent = isReg ? 'Создать Prism ID' : 'Войти в Prism';
        setErr(e?.message || String(e));
      } finally {
        btn.disabled = false;
      }
    };

    document.getElementById('paDoGoogle').onclick = async () => {
      setErr('Вход через Google не настроен: требуется зарегистрированный Google OAuth Client ID и серверная проверка ID-токена. Используйте вход по логину и паролю или «Продолжить локально».');
    };
  }

  function updateSidebarPill() {
    const btn = document.getElementById('prismCloudBtn');
    if (!btn) return;
    if (session.token && session.user) {
      const dotCol = syncState === 'synced' ? '#34d399' : (syncState === 'error' ? '#f87171' : '#facc15');
      const subLbl = syncState === 'synced' ? 'Синхронизировано' : (syncState === 'error' ? 'Ошибка синхр.' : 'Prism ID');
      btn.innerHTML = `<span style="display:flex;align-items:center;gap:7px;min-width:0"><span style="width:7px;height:7px;border-radius:50%;background:${dotCol};flex-shrink:0"></span><span style="overflow:hidden;text-overflow:ellipsis;white-space:nowrap">${esc(session.user.name || session.user.login)}</span></span><span style="font-size:10.5px;color:rgba(255,255,255,0.52)">${esc(subLbl)}</span>`;
    } else {
      btn.innerHTML = `<span style="display:flex;align-items:center;gap:7px"><span>✦</span><span>Prism ID</span></span><span style="font-size:10.5px;color:rgba(255,255,255,0.48)">Локально</span>`;
    }
  }

  function mountSidebarPill() {
    const footer = document.querySelector('.sidebar-footer');
    if (!footer || document.getElementById('prismCloudBtn')) return;
    const btn = document.createElement('button');
    btn.id = 'prismCloudBtn';
    btn.type = 'button';
    btn.className = 'pa-sb-pill';
    btn.onclick = (e) => { e.stopPropagation(); openAccountModal(); };
    btn.style.width = 'calc(100% - 16px)';
    btn.style.margin = '0 8px 6px';
    footer.parentNode.insertBefore(btn, footer);
    updateSidebarPill();
  }

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', mountSidebarPill);
  } else {
    mountSidebarPill();
  }
  window.addEventListener('splash:complete', mountSidebarPill, { once: true });
  document.addEventListener('click', (e) => {
    if (e.target?.closest?.('#prismCloudBtn')) {
      e.preventDefault();
      e.stopPropagation();
      openAccountModal();
    }
  }, true);

  window.PrismAccount = {
    open: openAccountModal,
    syncNow,
    flushPendingCloudSnapshot,
    buildCloudSnapshot,
    validateHubUrl,
    getAccountKey,
    getSyncState: () => ({ syncState, lastSyncError }),
    getSession: () => session
  };
})();
