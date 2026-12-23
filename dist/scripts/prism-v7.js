// Prism Black 7.5 — Monochrome Editorial Controller:
//   - ChatGPT-style User Profile (lower-left corner: avatar, name, bio, memory, quick menu)
//   - Smart Auto-Switcher & Personal Provider Bar (crisp vector logos, ONLY working/verified AI)
//   - Human-friendly Russian UI: clear to any newcomer without technical jargon
(function () {
  'use strict';

  const LS_PERSONAL_PREFS = 'prism_v7_personal_prefs_v1';
  const LS_USER_PROFILE = 'prism_v7_user_profile_v1';

  const PROV_LABELS = {
    openai: 'ChatGPT',
    anthropic: 'Claude',
    gemini: 'Gemini',
    openai_compatible: 'Свой API'
  };

  // Pure monochrome architectural avatar presets (background + ink)
  const AVATAR_PRESETS = {
    alabaster: { bg: '#f4f4f5', fg: '#09090b', label: 'Светлый' },
    obsidian: { bg: '#18181b', fg: '#ffffff', label: 'Обсидиан' },
    graphite: { bg: 'linear-gradient(135deg, #3f3f46 0%, #18181b 100%)', fg: '#ffffff', label: 'Графит' },
    silver: { bg: 'linear-gradient(135deg, #e4e4e7 0%, #a1a1aa 100%)', fg: '#09090b', label: 'Серебро' },
    carbon: { bg: 'linear-gradient(135deg, #27272a 0%, #09090b 100%)', fg: '#f4f4f5', label: 'Карбон' },
    chalk: { bg: '#ffffff', fg: '#000000', label: 'Белый' }
  };

  // High-precision vector brand marks (adapted cleanly to monochrome currentColor)
  const SVG_MARKS = {
    openai: (s) => `<svg width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" aria-hidden="true" style="display:block;flex-shrink:0"><path fill="currentColor" d="M22.2819 9.8211a5.9847 5.9847 0 0 0-.5157-4.9108 6.0462 6.0462 0 0 0-6.5098-2.9A6.0651 6.0651 0 0 0 4.9807 4.1818a5.9847 5.9847 0 0 0-3.9977 2.9 6.0462 6.0462 0 0 0 .7427 7.0966 5.98 5.98 0 0 0 .511 4.9107 6.051 6.051 0 0 0 6.5146 2.9001A5.9847 5.9847 0 0 0 13.2599 24a6.0557 6.0557 0 0 0 5.7718-4.2058 5.9894 5.9894 0 0 0 3.9977-2.9001 6.0557 6.0557 0 0 0-.7475-7.0729zm-9.022 12.6081a4.4755 4.4755 0 0 1-2.8764-1.0408l.1419-.0804 4.7783-2.7582a.7948.7948 0 0 0 .3927-.6813v-6.7369l2.02 1.1686a.071.071 0 0 1 .038.052v5.5826a4.504 4.504 0 0 1-4.4945 4.4944zm-9.6607-4.1254a4.4708 4.4708 0 0 1-.5346-3.0137l.142.0852 4.783 2.7582a.7712.7712 0 0 0 .7806 0l5.8428-3.3685v2.3324a.0804.0804 0 0 1-.0332.0615L9.74 19.9502a4.4992 4.4992 0 0 1-6.1408-1.6464zM2.3408 7.8956a4.485 4.485 0 0 1 2.3655-1.9728V11.6a.7664.7664 0 0 0 .3879.6765l5.8144 3.3543-2.0201 1.1685a.0757.0757 0 0 1-.071 0l-4.8303-2.7865A4.504 4.504 0 0 1 2.3408 7.872zm16.5963 3.8558L13.1038 8.364 15.1192 7.2a.0757.0757 0 0 1 .071 0l4.8303 2.7913a4.4944 4.4944 0 0 1-.6765 8.1042v-5.6772a.79.79 0 0 0-.407-.667zm2.0107-3.0231l-.142-.0852-4.7735-2.7818a.7759.7759 0 0 0-.7854 0L9.409 9.2297V6.8974a.0662.0662 0 0 1 .0284-.0615l4.8303-2.7866a4.4992 4.4992 0 0 1 6.6802 4.66zM8.3065 12.863l-2.02-1.1638a.0804.0804 0 0 1-.038-.0567V6.0742a4.4992 4.4992 0 0 1 7.3757-3.4537l-.142.0805L8.704 5.459a.7948.7948 0 0 0-.3927.6813zm1.0976-2.3654l2.602-1.4998 2.6069 1.4998v2.9994l-2.5974 1.4997-2.6067-1.4997Z"/></svg>`,
    anthropic: (s) => `<svg width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" aria-hidden="true" style="display:block;flex-shrink:0"><path fill="currentColor" d="M12 2.2 13.7 8.4 18.8 4.4 15.4 9.9 21.8 10.6 15.8 13.1 20.2 17.8 14.3 15.2 14.4 21.6 11.4 15.9 7.2 20.8 9.2 14.7 2.8 14.6 8.5 11.7 3.8 7.3 9.9 9.5 9.2 3.1 12 8.9Z"/></svg>`,
    gemini: (s) => `<svg width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" aria-hidden="true" style="display:block;flex-shrink:0"><path fill="currentColor" d="M12 1.8c.55 4.9 4.3 8.65 9.2 9.2-4.9.55-8.65 4.3-9.2 9.2-.55-4.9-4.3-8.65-9.2-9.2 4.9-.55 8.65-4.3 9.2-9.2Z"/></svg>`,
    openai_compatible: (s) => `<svg width="${s}" height="${s}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true" style="display:block;flex-shrink:0"><path d="M12 2 3 7v10l9 5 9-5V7l-9-5Z"/><path d="M3 7l9 5 9-5M12 12v10"/></svg>`
  };

  const brandIconCache = new Map();
  function getBrandSvg(provider, size = 15) {
    const key = String(provider || 'openai').toLowerCase();
    const cacheKey = `${key}:${size}`;
    if (brandIconCache.has(cacheKey)) return brandIconCache.get(cacheKey);
    const fn = SVG_MARKS[key] || SVG_MARKS.openai_compatible;
    const html = fn(size);
    brandIconCache.set(cacheKey, html);
    return html;
  }

  const v7State = {
    accounts: [],
    activeByProvider: {},
    globalActiveAccountId: null,
    routing: {
      auto_failover: true,
      cross_provider_fallback: true,
      provider_fallback_order: ['openai', 'anthropic', 'gemini'],
      max_switches_per_turn: 5,
      max_switches_per_task: 12,
      default_cooldown_secs: 60,
      notify_on_switch: true
    },
    servicesCatalog: [],
    serviceAccounts: [],
    serviceOauthApps: {},
    memory: { config: { enabled: true, auto_update: true, max_items: 120, max_context_tokens: 700, authorized_providers: ['openai', 'anthropic', 'gemini'] }, profile: {}, items: [] },
    recoverableTasks: [],
    workspaceState: null,
    personalProvider: 'openai',
    personalReasoning: false,
    userProfile: {
      displayName: 'Профиль',
      handle: 'Личный кабинет',
      bio: '',
      avatarPreset: 'alabaster',
      avatarEmoji: '',
      avatarDataUrl: ''
    },
    hubTab: 'profile',
    switcherOpen: false,
    hubOpen: false,
    verifying: false
  };

  function loadUserProfile() {
    try {
      const raw = localStorage.getItem(LS_USER_PROFILE);
      if (raw) {
        const p = JSON.parse(raw);
        if (p && typeof p === 'object') {
          v7State.userProfile = Object.assign({}, v7State.userProfile, p);
          if (!AVATAR_PRESETS[v7State.userProfile.avatarPreset]) {
            v7State.userProfile.avatarPreset = 'alabaster';
          }
        }
      }
    } catch (_) {}
  }

  function saveUserProfile(patch) {
    if (patch && typeof patch === 'object') {
      v7State.userProfile = Object.assign({}, v7State.userProfile, patch);
    }
    try {
      localStorage.setItem(LS_USER_PROFILE, JSON.stringify(v7State.userProfile));
    } catch (_) {}
    renderFooterChip();
    if (v7State.switcherOpen) renderSwitcherDropdown();
    if (v7State.hubOpen && v7State.hubTab === 'profile') renderHubContent();
  }

  function loadPersonalPrefs() {
    try {
      const raw = localStorage.getItem(LS_PERSONAL_PREFS);
      if (raw) {
        const p = JSON.parse(raw);
        if (p && ['openai', 'anthropic', 'gemini', 'openai_compatible'].includes(p.provider)) v7State.personalProvider = p.provider;
        if (typeof p?.reasoning === 'boolean') v7State.personalReasoning = p.reasoning;
      }
    } catch (_) {}
  }

  function savePersonalPrefs() {
    try {
      localStorage.setItem(LS_PERSONAL_PREFS, JSON.stringify({
        provider: v7State.personalProvider,
        reasoning: v7State.personalReasoning
      }));
    } catch (_) {}
  }

  function esc(str) {
    return String(str == null ? '' : str)
      .replace(/&/g, '&amp;')
      .replace(/</g, '&lt;')
      .replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;')
      .replace(/'/g, '&#39;');
  }

  function call(cmd, payload) {
    if (typeof window.nativeCall === 'function') {
      return window.nativeCall(cmd, payload);
    }
    return Promise.reject(new Error('Tauri bridge unavailable'));
  }

  function notify(msg) {
    if (typeof window.toast === 'function') window.toast(msg);
  }

  // ===== WORKING / VERIFIED PROVIDERS ONLY =====
  function getWorkingAccounts() {
    return v7State.accounts.filter(a =>
      a && a.enabled !== false && a.connection_status === 'connected'
    );
  }

  function getWorkingProviders() {
    const set = new Set();
    for (const acc of getWorkingAccounts()) {
      const p = String(acc.provider || '').toLowerCase();
      if (p) set.add(p);
    }
    if (typeof window.getConnectedIndependentProviders === 'function') {
      try {
        const coreConnected = window.getConnectedIndependentProviders();
        if (Array.isArray(coreConnected)) {
          coreConnected.forEach(p => { if (p) set.add(String(p).toLowerCase()); });
        }
      } catch (_) {}
    }
    const order = Array.isArray(v7State.routing?.provider_fallback_order) && v7State.routing.provider_fallback_order.length
      ? v7State.routing.provider_fallback_order
      : ['openai', 'anthropic', 'gemini', 'openai_compatible'];
    const ordered = [];
    for (const p of order) {
      if (set.has(p)) ordered.push(p);
    }
    for (const p of set) {
      if (!ordered.includes(p)) ordered.push(p);
    }
    return ordered;
  }

  async function verifyAllConnections() {
    if (v7State.verifying) return;
    v7State.verifying = true;
    renderPersonalProviderBar();
    try {
      const tasks = [];
      if (typeof window.refreshCliBrowserSessions === 'function') tasks.push(window.refreshCliBrowserSessions(true));
      if (typeof window.refreshAvailableModels === 'function') tasks.push(window.refreshAvailableModels(true));
      if (window.IS_TAURI && v7State.accounts.length) {
        for (const acc of v7State.accounts.filter(a => a.enabled !== false)) {
          tasks.push(call('accountsCheckHealth', { account_id: acc.id }).catch(() => null));
        }
      }
      await Promise.allSettled(tasks);
      await refreshAll();
      const working = getWorkingProviders();
      notify(working.length
        ? `Проверено: работают ${working.map(p => PROV_LABELS[p] || p).join(', ')}`
        : 'Нет подключённых ИИ — добавьте аккаунт или ключ в разделе «Мои ИИ»');
    } finally {
      v7State.verifying = false;
      renderPersonalProviderBar();
    }
  }

  function pickPersonalEconomicalModel(provider, availableModels) {
    const prov = String(provider || 'openai').toLowerCase();
    const list = (Array.isArray(availableModels) ? availableModels : []).filter(m => m && !m.unavailable);
    const matchesProv = m => {
      const mp = String(m.provider || '').toLowerCase();
      if (prov === 'openai') return mp === 'openai';
      if (prov === 'anthropic') return mp === 'anthropic';
      if (prov === 'gemini') return mp === 'gemini';
      return mp === prov;
    };
    const pool = list.filter(matchesProv);
    if (!pool.length) return null;

    const preferredByProvider = {
      openai: ['gpt-6.2-instant', 'gpt-6.2-sol', 'gpt-6.1-terra', 'gpt-6-luna', 'gpt-5.4-mini', 'gpt-5-mini', 'gpt-5-nano', 'gpt-5.4', 'gpt-5.2-mini', 'gpt-4.1-mini', 'gpt-4.1-nano', 'gpt-4o-mini', 'o4-mini'],
      anthropic: ['claude-haiku-4-5', 'claude-3-5-haiku', 'claude-sonnet-4-5'],
      gemini: ['gemini-helium', 'gemini-4-neon', 'gemini-4-carbon', 'gemini-3.5-flash-lite', 'gemini-3.8-flash', 'gemini-2.5-flash', 'gemini-2.0-flash']
    };
    const wanted = preferredByProvider[prov] || [];

    for (const slug of wanted) {
      const hit = pool.find(m => {
        const id = String(m.id || m.api || '').toLowerCase();
        const nm = String(m.name || '').toLowerCase();
        return id === slug || id.startsWith(slug + '-') || nm === slug.replace(/-/g, ' ');
      });
      if (hit) return hit;
    }

    const econKeywords = ['instant', 'luna', 'neon', 'hydrogen', 'flash-lite', 'nano', 'mini', 'haiku', 'flash', 'lite', 'fast', 'chat'];
    for (const kw of econKeywords) {
      const hit = pool.find(m => String(m.id || m.name || '').toLowerCase().includes(kw));
      if (hit) return hit;
    }
    const nonHeavy = pool.find(m => !/(astra|codex|ultra|max|pro)/i.test(`${m.id || ''} ${m.name || ''}`));
    return nonHeavy || pool[0];
  }

  function getActiveAccountForProvider(provider) {
    const prov = String(provider || '').toLowerCase();
    const activeId = v7State.activeByProvider[prov];
    if (activeId) {
      const found = v7State.accounts.find(a => a.id === activeId && a.enabled && a.connection_status === 'connected');
      if (found) return found;
    }
    return v7State.accounts.find(a => a.provider === prov && a.enabled && a.connection_status === 'connected') || null;
  }

  function getGlobalActiveAccount() {
    if (v7State.globalActiveAccountId) {
      const found = v7State.accounts.find(a => a.id === v7State.globalActiveAccountId && a.enabled && a.connection_status === 'connected');
      if (found) return found;
    }
    return v7State.accounts.find(a => a.enabled && a.connection_status === 'connected') || null;
  }

  async function refreshAll() {
    if (!window.IS_TAURI) {
      renderFooterChip();
      renderPersonalProviderBar();
      return;
    }
    try {
      const [accRes, svcCat, svcAcc, memRes, tasksRes] = await Promise.all([
        call('accountsList', {}).catch(() => null),
        call('servicesCatalog', {}).catch(() => null),
        call('servicesListAccounts', {}).catch(() => null),
        call('memoryGetState', {}).catch(() => null),
        call('continuityList', { only_recoverable: true }).catch(() => null)
      ]);
      if (accRes && Array.isArray(accRes.accounts)) {
        v7State.accounts = accRes.accounts;
        v7State.activeByProvider = accRes.active_by_provider || {};
        v7State.globalActiveAccountId = accRes.global_active_account_id || null;
        if (accRes.routing) v7State.routing = accRes.routing;
      }
      if (svcCat && Array.isArray(svcCat.services)) v7State.servicesCatalog = svcCat.services;
      if (svcAcc && Array.isArray(svcAcc.accounts)) {
        v7State.serviceAccounts = svcAcc.accounts;
        v7State.serviceOauthApps = svcAcc.oauth_apps || {};
      }
      if (memRes && memRes.config) v7State.memory = memRes;
      if (tasksRes && Array.isArray(tasksRes.tasks)) v7State.recoverableTasks = tasksRes.tasks;

      renderFooterChip();
      renderPersonalProviderBar();
      if (v7State.switcherOpen) renderSwitcherDropdown();
      if (v7State.hubOpen) renderHubContent();
    } catch (_) {}
  }

  // ===== PERSONAL MODE COMPOSER SWITCHER (ONLY WORKING PROVIDERS + MONOCHROME LOGOS) =====
  function renderPersonalProviderBar() {
    const bar = document.getElementById('personalProviderBar');
    if (!bar) return;

    const working = getWorkingProviders();
    if (working.length && !working.includes(v7State.personalProvider)) {
      v7State.personalProvider = working[0];
      savePersonalPrefs();
    }

    const avail = Array.isArray(window.__prismLiveModels) ? window.__prismLiveModels : [];
    const chosen = working.length ? pickPersonalEconomicalModel(v7State.personalProvider, avail) : null;
    const chosenLabel = chosen ? (chosen.name || chosen.id) : (working.length ? (PROV_LABELS[v7State.personalProvider] || 'Авто') : 'Подключите ИИ');

    const seg = bar.querySelector('.pp-seg');
    if (seg) {
      if (working.length) {
        seg.innerHTML = working.map(prov => {
          const isAct = prov === v7State.personalProvider;
          const lbl = PROV_LABELS[prov] || prov;
          return `<button type="button" class="pp-seg-btn${isAct ? ' active' : ''}" data-prov="${esc(prov)}" aria-pressed="${isAct ? 'true' : 'false'}" title="${esc(lbl)} — работает"><span class="pp-brand-ico">${getBrandSvg(prov, 14)}</span><span>${esc(lbl)}</span><span class="pp-live-dot" aria-hidden="true"></span></button>`;
        }).join('');
        seg.querySelectorAll('.pp-seg-btn').forEach(btn => {
          btn.addEventListener('click', async () => {
            const prov = btn.dataset.prov;
            if (!prov) return;
            v7State.personalProvider = prov;
            savePersonalPrefs();
            renderPersonalProviderBar();
            try { window.selectProviderByKey?.(prov); } catch {}
            const acc = (v7State.accounts || []).find(a => a && a.enabled && a.provider === prov);
            if (acc?.id) {
              try { await call('accountsSetActive', { account_id: acc.id, set_global: true }); } catch {}
            }
          });
        });
      } else {
        seg.innerHTML = `<button type="button" class="pp-connect-btn" id="ppConnectFirstBtn">+ Подключить ИИ</button>`;
        seg.querySelector('#ppConnectFirstBtn')?.addEventListener('click', () => openHub('accounts'));
      }
    }

    const verifyBtn = document.getElementById('personalVerifyBtn');
    if (verifyBtn) {
      verifyBtn.classList.toggle('is-spinning', Boolean(v7State.verifying));
    }

    const reasonBtn = document.getElementById('personalReasonBtn');
    if (reasonBtn) {
      reasonBtn.classList.toggle('active', Boolean(v7State.personalReasoning));
      reasonBtn.setAttribute('aria-pressed', v7State.personalReasoning ? 'true' : 'false');
    }

    const modelLbl = document.getElementById('personalAutoModelLbl');
    if (modelLbl) {
      modelLbl.textContent = chosenLabel;
      modelLbl.title = `Выбранная модель: ${chosenLabel}`;
    }
  }

  function wirePersonalProviderBar() {
    const bar = document.getElementById('personalProviderBar');
    if (!bar || bar.dataset.v7Bound) return;
    bar.dataset.v7Bound = '1';

    const reasonBtn = document.getElementById('personalReasonBtn');
    if (reasonBtn) {
      reasonBtn.addEventListener('click', () => {
        v7State.personalReasoning = !v7State.personalReasoning;
        savePersonalPrefs();
        renderPersonalProviderBar();
        notify(v7State.personalReasoning ? 'Режим глубокого ответа включён' : 'Включён быстрый режим');
      });
    }

    const verifyBtn = document.getElementById('personalVerifyBtn');
    if (verifyBtn) {
      verifyBtn.addEventListener('click', () => verifyAllConnections());
    }
    renderPersonalProviderBar();
  }

  // ===== MONOCHROME USER PROFILE BUTTON (LOWER-LEFT CORNER) =====
  function getPresetStyle(profile) {
    const p = profile || v7State.userProfile;
    return AVATAR_PRESETS[p.avatarPreset] || AVATAR_PRESETS.alabaster;
  }

  function renderAvatarInner(profile) {
    const p = profile || v7State.userProfile;
    if (p.avatarDataUrl) {
      return `<img src="${esc(p.avatarDataUrl)}" alt="">`;
    }
    if (p.avatarEmoji) {
      return `<span>${esc(p.avatarEmoji)}</span>`;
    }
    const initials = String(p.displayName || 'П').trim().split(/\s+/).map(w => w[0]).join('').slice(0, 2).toUpperCase() || 'П';
    return `<span>${esc(initials)}</span>`;
  }

  function renderFooterChip() {
    const btn = document.getElementById('googleChipBtn');
    const av = document.getElementById('googleChipAvatar');
    const nm = document.getElementById('googleChipName');
    const sub = document.getElementById('googleChipSub');
    const right = document.getElementById('googleChipRight');
    if (!btn || !av || !nm || !sub) return;

    const prof = v7State.userProfile;
    const preset = getPresetStyle(prof);
    const workingCount = getWorkingProviders().length;
    const memCount = (v7State.memory?.items || []).length;

    btn.classList.add('has-v7-profile');
    btn.title = `${prof.displayName} — открыть профиль, память и настройки`;

    av.style.background = prof.avatarDataUrl ? 'transparent' : preset.bg;
    av.style.color = preset.fg;
    av.innerHTML = `${renderAvatarInner(prof)}<span class="v7-user-online-dot" aria-hidden="true"></span>`;

    nm.textContent = prof.displayName || 'Профиль';
    const subParts = [];
    const activeAcc = v7State.accounts.find(a => a.id === v7State.globalActiveAccountId)
      || v7State.accounts.find(a => a.is_global_active)
      || getGlobalActiveAccount();
    if (activeAcc) {
      const ul = activeAcc.usage_limits || {};
      const cd = Number(activeAcc.cooldown_remaining_secs || 0);
      const isLim = cd > 0 || /hit your usage limit|usage limit|resource_exhausted|quota/i.test(String(activeAcc.last_error || '')) || activeAcc.connection_status === 'rate_limited' || activeAcc.connection_status === 'quota_exhausted';
      let p = null;
      for (const k of ['five_hour_remaining_pct', 'remaining_pct', 'quota_pct']) {
        if (typeof ul[k] === 'number' && Number.isFinite(ul[k])) { p = Math.max(0, Math.min(100, Math.round(ul[k]))); break; }
      }
      if (isLim) p = 0;
      const stTxt = isLim ? 'Лимит (0%)' : (p !== null ? `${p}%` : (activeAcc.connection_status === 'connected' ? 'Работает' : 'Проверить'));
      subParts.push(`${activeAcc.display_name}: ${stTxt}`);
    } else if (workingCount > 0) {
      subParts.push(`${workingCount} ИИ активн.`);
    }
    if (!subParts.length) subParts.push(prof.handle || 'Личный кабинет');
    sub.textContent = subParts.join(' · ');

    if (right) {
      right.innerHTML = `<svg width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.9" stroke-linecap="round" stroke-linejoin="round" style="opacity:0.45"><polyline points="6 9 12 15 18 9"/></svg>`;
    }
  }

  function ensureOverlaysExist() {
    if (!document.getElementById('accountSwitcherPop')) {
      const pop = document.createElement('div');
      pop.id = 'accountSwitcherPop';
      pop.className = 'v7-switcher-pop';
      pop.hidden = true;
      document.body.appendChild(pop);
    }
    if (!document.getElementById('accountSwitchToast')) {
      const toastEl = document.createElement('div');
      toastEl.id = 'accountSwitchToast';
      toastEl.className = 'v7-switch-toast';
      toastEl.hidden = true;
      document.body.appendChild(toastEl);
    }
    if (!document.getElementById('prismHubModal')) {
      const hub = document.createElement('div');
      hub.id = 'prismHubModal';
      hub.className = 'v7-hub-backdrop';
      hub.hidden = true;
      hub.innerHTML = `
        <div class="v7-hub-card" role="dialog" aria-modal="true" aria-label="Профиль и управление">
          <div class="v7-hub-head">
            <div class="v7-hub-tabs" id="v7HubTabs">
              <button type="button" class="v7-hub-tab active" data-tab="profile">Профиль</button>
              <button type="button" class="v7-hub-tab" data-tab="memory">Память</button>
              <button type="button" class="v7-hub-tab" data-tab="accounts">Мои ИИ и автозамена</button>
              <button type="button" class="v7-hub-tab" data-tab="services">Подключённые сервисы</button>
              <button type="button" class="v7-hub-tab" data-tab="continuity">Резервные копии</button>
            </div>
            <button type="button" id="v7HubCloseBtn" class="v7-btn" aria-label="Закрыть">✕</button>
          </div>
          <div class="v7-hub-body" id="v7HubBody"></div>
        </div>
      `;
      document.body.appendChild(hub);
      hub.addEventListener('click', e => {
        if (e.target === hub) closeHub();
      });
      document.getElementById('v7HubCloseBtn')?.addEventListener('click', closeHub);
      document.getElementById('v7HubTabs')?.addEventListener('click', e => {
        const b = e.target.closest('.v7-hub-tab');
        if (!b) return;
        v7State.hubTab = b.dataset.tab;
        renderHubContent();
      });
    }
  }

  function renderSwitcherDropdown() {
    ensureOverlaysExist();
    const pop = document.getElementById('accountSwitcherPop');
    if (!pop) return;

    const prof = v7State.userProfile;
    const preset = getPresetStyle(prof);
    const workingAccs = getWorkingAccounts();
    const connServices = v7State.serviceAccounts.filter(s => s.validated && s.status === 'connected').length;
    const memCount = (v7State.memory?.items || []).length;
    const memOn = v7State.memory?.config?.enabled !== false;

    const workingRowsHtml = workingAccs.length
      ? workingAccs.map(acc => {
          const isAct = acc.is_global_active || acc.is_provider_active;
          const pct = acc.usage_limits && typeof acc.usage_limits.five_hour_remaining_pct === 'number'
            ? Math.max(0, Math.min(100, Math.round(acc.usage_limits.five_hour_remaining_pct)))
            : null;
          const metaParts = [PROV_LABELS[acc.provider] || acc.provider];
          if (acc.subscription_tier) metaParts.push(acc.subscription_tier);
          if (pct !== null) metaParts.push(`остаток ${pct}%`);
          return `
            <button type="button" class="v7-acc-row ${isAct ? 'is-active' : ''}" data-v7-switch="${esc(acc.id)}">
              <div class="v7-acc-brand">${getBrandSvg(acc.provider, 15)}</div>
              <div class="v7-acc-info">
                <div class="v7-acc-name">${esc(acc.display_name)}</div>
                <div class="v7-acc-meta">${esc(metaParts.join(' · '))}</div>
                ${pct !== null ? `<div class="v7-usage-mini"><span style="width:${pct}%"></span></div>` : ''}
              </div>
              <span class="v7-status-dot connected" title="Работает"></span>
            </button>
          `;
        }).join('')
      : `<div style="padding:7px 10px;font-size:11.5px;color:rgba(255,255,255,0.45)">Пока нет активных ИИ. Нажмите «Мои ИИ», чтобы подключить.</div>`;

    pop.innerHTML = `
      <div class="v7-prof-header">
        <div class="v7-prof-av-lg" id="v7PopAvEdit" style="background:${prof.avatarDataUrl ? 'transparent' : preset.bg};color:${preset.fg}" title="Настроить профиль и фото">
          ${renderAvatarInner(prof)}
        </div>
        <div class="v7-prof-meta">
          <div class="v7-prof-name">${esc(prof.displayName || 'Профиль')}</div>
          <div class="v7-prof-sub">${esc(prof.bio || prof.handle || 'Личный кабинет')}</div>
        </div>
      </div>

      <div class="v7-menu-list">
        <button type="button" class="v7-menu-item" id="v7PopSettingsTopBtn">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="3"/><path d="M19.4 15a1.65 1.65 0 0 0 .33 1.82l.06.06a2 2 0 1 1-2.83 2.83l-.06-.06a1.65 1.65 0 0 0-1.82-.33 1.65 1.65 0 0 0-1 1.51V21a2 2 0 1 1-4 0v-.09A1.65 1.65 0 0 0 9 19.4a1.65 1.65 0 0 0-1.82.33l-.06.06a2 2 0 1 1-2.83-2.83l.06-.06a1.65 1.65 0 0 0 .33-1.82 1.65 1.65 0 0 0-1.51-1H3a2 2 0 1 1 0-4h.09A1.65 1.65 0 0 0 4.6 9a1.65 1.65 0 0 0-.33-1.82l-.06-.06a2 2 0 1 1 2.83-2.83l.06.06a1.65 1.65 0 0 0 1.82.33H9a1.65 1.65 0 0 0 1-1.51V3a2 2 0 1 1 4 0v.09a1.65 1.65 0 0 0 1 1.51 1.65 1.65 0 0 0 1.82-.33l.06-.06a2 2 0 1 1 2.83 2.83l-.06.06a1.65 1.65 0 0 0-.33 1.82V9c.26.6.85 1 1.51 1H21a2 2 0 1 1 0 4h-.09c-.66 0-1.25.4-1.51 1Z"/></svg><span>Настройки</span></span>
          <span class="v7-menu-pill">⌘,</span>
        </button>
        <button type="button" class="v7-menu-item" data-v7-hub="profile">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="8" r="4"/><path d="M5 20c1.4-3.5 4.2-5 7-5s5.6 1.5 7 5"/></svg><span>Мой профиль и аватар</span></span>
        </button>
        <button type="button" class="v7-menu-item" data-v7-hub="memory">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M12 8v4l3 2"/></svg><span>Память обо мне</span></span>
          <span class="v7-menu-pill ${memOn ? 'ok' : ''}">${memOn ? memCount : 'Выкл'}</span>
        </button>
        <button type="button" class="v7-menu-item" id="v7PopToolsBtn">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76Z"/></svg><span>Инструменты</span></span>
          <span class="v7-menu-pill">4</span>
        </button>
        <button type="button" class="v7-menu-item" id="v7PopPluginsBtn">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="3" width="7" height="7" rx="1.5"/><rect x="14" y="14" width="7" height="7" rx="1.5"/><rect x="3" y="14" width="7" height="7" rx="1.5"/></svg><span>Плагины и дополнения</span></span>
        </button>
      </div>

      <div class="v7-menu-sep"></div>
      <div class="v7-sw-section-lbl">
        <span>Рабочие ИИ (${workingAccs.length})</span>
        <button type="button" id="v7PopVerifyBtn" style="background:none;border:0;color:#ffffff;font-size:10.5px;cursor:pointer;padding:0;opacity:0.7">Проверить ↻</button>
      </div>
      <div class="v7-sw-list">${workingRowsHtml}</div>

      <label class="v7-sw-toggle-row" title="Если один ИИ перегружен, Prism сам продолжит в следующем рабочем">
        <span>Автозамена при лимите</span>
        <input type="checkbox" id="v7QuickFailoverChk" ${v7State.routing.auto_failover ? 'checked' : ''}>
      </label>

      <div class="v7-menu-sep"></div>
      <div class="v7-menu-list">
        <button type="button" class="v7-menu-item" data-v7-hub="accounts">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><rect x="3" y="4" width="18" height="6" rx="2"/><rect x="3" y="14" width="18" height="6" rx="2"/></svg><span>Мои ИИ и подключения</span></span>
        </button>
        <button type="button" class="v7-menu-item" data-v7-hub="services">
          <span class="v7-menu-item-l"><svg viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round"><circle cx="12" cy="12" r="9"/><path d="M3.6 9h16.8M3.6 15h16.8"/></svg><span>Внешние сервисы</span></span>
          ${connServices ? `<span class="v7-menu-pill ok">${connServices}</span>` : ''}
        </button>

      </div>
    `;

    pop.querySelector('#v7PopAvEdit')?.addEventListener('click', () => { closeSwitcher(); openHub('profile'); });
    pop.querySelector('#v7PopToolsBtn')?.addEventListener('click', () => { closeSwitcher(); window.PrismToolsStudio?.open?.('design'); });
    pop.querySelector('#v7PopPluginsBtn')?.addEventListener('click', () => { closeSwitcher(); window.PrismPlugins?.open?.('catalog'); });
    const openSettingsFn = () => { closeSwitcher(); document.getElementById('openSettingsBtn')?.click(); };
    pop.querySelector('#v7PopSettingsTopBtn')?.addEventListener('click', openSettingsFn);
    pop.querySelector('#v7PopSettingsBtn')?.addEventListener('click', openSettingsFn);
    pop.querySelector('#v7PopVerifyBtn')?.addEventListener('click', () => verifyAllConnections());

    pop.querySelectorAll('[data-v7-switch]').forEach(el => {
      el.addEventListener('click', async () => {
        const id = el.getAttribute('data-v7-switch');
        try {
          const targetAcc = (v7State.accounts || []).find(a => a && a.id === id);
          await call('accountsSetActive', { account_id: id, set_global: true });
          if (targetAcc?.provider) {
            v7State.personalProvider = targetAcc.provider;
            savePersonalPrefs();
          }
          await refreshAll();
          if (targetAcc?.provider) {
            try { window.selectProviderByKey?.(targetAcc.provider); } catch {}
          }
          closeSwitcher();
          notify('Активный ИИ переключён');
        } catch (err) {
          notify('Не удалось переключить: ' + (err?.message || err));
        }
      });
    });

    pop.querySelector('#v7QuickFailoverChk')?.addEventListener('change', async e => {
      const next = Object.assign({}, v7State.routing, { auto_failover: Boolean(e.target.checked) });
      try {
        v7State.routing = await call('accountsSetRoutingConfig', next);
        notify(next.auto_failover ? 'Автозамена при лимите включена' : 'Автозамена отключена');
      } catch (err) {
        notify('Ошибка сохранения: ' + (err?.message || err));
      }
    });

    pop.querySelectorAll('[data-v7-hub]').forEach(el => {
      el.addEventListener('click', () => {
        closeSwitcher();
        openHub(el.getAttribute('data-v7-hub'));
      });
    });
  }

  function openSwitcher() {
    ensureOverlaysExist();
    v7State.switcherOpen = true;
    renderSwitcherDropdown();
    const pop = document.getElementById('accountSwitcherPop');
    if (pop) pop.hidden = false;
    refreshAll();
  }

  function closeSwitcher() {
    v7State.switcherOpen = false;
    const pop = document.getElementById('accountSwitcherPop');
    if (pop) pop.hidden = true;
  }

  function toggleSwitcher() {
    if (v7State.switcherOpen) closeSwitcher();
    else openSwitcher();
  }

  let switchToastTimer = null;
  function showTaskDoneToast({ kind = 'done', title = 'Задача выполнена', body = '' } = {}) {
    let el = document.getElementById('prismNotifyBanner');
    if (!el) {
      el = document.createElement('div');
      el.id = 'prismNotifyBanner';
      document.body.appendChild(el);
    }
    const accent = kind === 'error' ? '#f87171' : (kind === 'wait' ? '#fbbf24' : '#34d399');
    const icon = kind === 'error'
      ? '<span style="font-size:13px;font-weight:700;color:#f87171;line-height:1">!</span>'
      : '<svg width="15" height="15" viewBox="0 0 24 24" fill="none" stroke="' + accent + '" stroke-width="2.4" stroke-linecap="round" stroke-linejoin="round"><polyline points="20 6 9 17 4 12"/></svg>';
    el.style.cssText = 'position:fixed;top:16px;right:16px;z-index:99996;display:flex;align-items:flex-start;gap:11px;min-width:260px;max-width:380px;padding:12px 14px;border-radius:14px;background:rgba(16,16,20,0.96);border:1px solid rgba(255,255,255,0.16);box-shadow:0 16px 40px rgba(0,0,0,0.58);color:#fff;backdrop-filter:blur(16px);cursor:pointer;transition:opacity 220ms ease,transform 220ms ease;opacity:0;transform:translateY(-8px);';
    el.innerHTML = `
      <div style="margin-top:1px;flex-shrink:0;width:24px;height:24px;border-radius:50%;background:rgba(255,255,255,0.08);border:1px solid rgba(255,255,255,0.12);display:flex;align-items:center;justify-content:center">${icon}</div>
      <div style="min-width:0;flex:1">
        <div style="font-size:13px;font-weight:600;color:#ffffff;margin-bottom:2px">${esc(title)}</div>
        ${body ? `<div style="color:rgba(255,255,255,0.72);font-size:12px;line-height:1.35;overflow:hidden;text-overflow:ellipsis;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical">${esc(body)}</div>` : ''}
      </div>
    `;
    el.onclick = () => { el.style.opacity = '0'; setTimeout(() => { el.style.display = 'none'; }, 220); };
    requestAnimationFrame(() => { el.style.opacity = '1'; el.style.transform = 'translateY(0)'; });
    clearTimeout(switchToastTimer);
    switchToastTimer = setTimeout(() => {
      el.style.opacity = '0';
      el.style.transform = 'translateY(-8px)';
      setTimeout(() => { if (el.style.opacity === '0') el.style.display = 'none'; }, 240);
    }, 5500);
  }

  function showAccountSwitchBanner(ev) {
    ensureOverlaysExist();
    const el = document.getElementById('accountSwitchToast');
    if (!el) return;
    const fromName = ev.from_account_name || ev.from_provider || 'предыдущего ИИ';
    const toName = ev.to_account_name || ev.to_provider || 'резервного ИИ';
    const reason = ev.reason || 'АВТОЗАМЕНА';
    const logo = ev.to_provider ? getBrandSvg(ev.to_provider, 16) : '<span class="v7-status-dot connected" style="margin-top:4px"></span>';
    el.innerHTML = `
      <div style="margin-top:2px;flex-shrink:0">${logo}</div>
      <div>
        <div style="font-weight:600;margin-bottom:2px">Переключение ИИ (${esc(reason)})</div>
        <div style="color:rgba(255,255,255,0.68)">${esc(fromName)} → <b>${esc(toName)}</b> · Контекст задачи и рабочая папка сохранены.</div>
      </div>
    `;
    el.hidden = false;
    clearTimeout(switchToastTimer);
    switchToastTimer = setTimeout(() => { el.hidden = true; }, 6500);
    refreshAll();
  }

  function openHub(tab) {
    ensureOverlaysExist();
    if (tab) v7State.hubTab = tab;
    v7State.hubOpen = true;
    const hub = document.getElementById('prismHubModal');
    if (hub) hub.hidden = false;
    renderHubContent();
    refreshAll();
  }

  function closeHub() {
    v7State.hubOpen = false;
    const hub = document.getElementById('prismHubModal');
    if (hub) hub.hidden = true;
  }

  function renderHubContent() {
    const tabs = document.getElementById('v7HubTabs');
    const body = document.getElementById('v7HubBody');
    if (!body) return;
    if (tabs) {
      tabs.querySelectorAll('.v7-hub-tab').forEach(t => {
        t.classList.toggle('active', t.dataset.tab === v7State.hubTab);
      });
    }
    if (v7State.hubTab === 'profile') renderProfileTab(body);
    else if (v7State.hubTab === 'accounts') renderAccountsTab(body);
    else if (v7State.hubTab === 'services') renderServicesTab(body);
    else if (v7State.hubTab === 'memory') renderMemoryTab(body);
    else renderContinuityTab(body);
  }

  function renderProfileTab(body) {
    const prof = v7State.userProfile;
    const preset = getPresetStyle(prof);
    const presetDots = Object.entries(AVATAR_PRESETS).map(([k, st]) =>
      `<button type="button" class="v7-preset-dot${prof.avatarPreset === k && !prof.avatarDataUrl ? ' active' : ''}" data-av-preset="${esc(k)}" style="background:${st.bg}" title="${esc(st.label)}"></button>`
    ).join('');

    body.innerHTML = `
      <div class="v7-section">
        <h4>Личный профиль</h4>
        <p class="v7-section-sub">Настройте своё имя и аватар — они отображаются в углу программы. Все данные хранятся только на вашем компьютере.</p>
        <div class="v7-avatar-editor">
          <div class="v7-av-preview-xl" id="v7AvPreviewXl" style="background:${prof.avatarDataUrl ? 'transparent' : preset.bg};color:${preset.fg}">
            ${renderAvatarInner(prof)}
          </div>
          <div style="flex:1;min-width:220px">
            <div style="display:flex;gap:8px;flex-wrap:wrap">
              <input type="file" id="v7AvFileIn" accept="image/*" hidden>
              <button type="button" id="v7AvUploadBtn" class="v7-btn primary">Загрузить фото…</button>
              ${prof.avatarDataUrl ? `<button type="button" id="v7AvClearBtn" class="v7-btn danger">Удалить фото</button>` : ''}
            </div>
            <div class="v7-preset-row">${presetDots}</div>
          </div>
        </div>
        <div class="v7-grid-2" style="margin-top:14px">
          <div>
            <div style="font-size:11px;color:rgba(255,255,255,0.5);margin-bottom:4px">Как к вам обращаться</div>
            <input id="v7ProfNameIn" class="v7-input" maxlength="40" value="${esc(prof.displayName || '')}" placeholder="Например: Алексей">
          </div>
          <div>
            <div style="font-size:11px;color:rgba(255,255,255,0.5);margin-bottom:4px">Короткая подпись</div>
            <input id="v7ProfHandleIn" class="v7-input" maxlength="48" value="${esc(prof.handle || '')}" placeholder="Например: Дизайнер · Личный кабинет">
          </div>
          <div>
            <div style="font-size:11px;color:rgba(255,255,255,0.5);margin-bottom:4px">Символ вместо букв (если без фото)</div>
            <input id="v7ProfEmojiIn" class="v7-input" maxlength="4" value="${esc(prof.avatarEmoji || '')}" placeholder="Например: ◼ или ✦">
          </div>
          <div>
            <div style="font-size:11px;color:rgba(255,255,255,0.5);margin-bottom:4px">О себе (необязательно)</div>
            <input id="v7ProfBioIn" class="v7-input" maxlength="100" value="${esc(prof.bio || '')}" placeholder="Чем вы обычно занимаетесь в Prism">
          </div>
        </div>
        <div style="margin-top:14px;display:flex;gap:8px;flex-wrap:wrap">
          <button type="button" id="v7ProfSaveBtn" class="v7-btn primary">Сохранить изменения</button>
          <button type="button" id="v7ProfOpenMemBtn" class="v7-btn">Открыть память (${(v7State.memory?.items || []).length})</button>
        </div>
      </div>

      <div class="v7-section">
        <h4>Полезные разделы</h4>
        <p class="v7-section-sub">Быстрый переход к встроенным помощникам, дополнениям и входу в аккаунты.</p>
        <div style="display:flex;gap:8px;flex-wrap:wrap">
          <button type="button" id="v7ProfOpenTools" class="v7-btn">Встроенные инструменты</button>
          <button type="button" id="v7ProfOpenPlugins" class="v7-btn">Плагины и дополнения</button>
          <button type="button" id="v7ProfOpenLegacyAuth" class="v7-btn">Войти через браузер / Google…</button>
        </div>
      </div>
    `;

    body.querySelector('#v7AvUploadBtn')?.addEventListener('click', () => body.querySelector('#v7AvFileIn')?.click());
    body.querySelector('#v7AvFileIn')?.addEventListener('change', e => {
      const file = e.target.files?.[0];
      if (!file) return;
      const reader = new FileReader();
      reader.onload = () => {
        const img = new Image();
        img.onload = () => {
          const canvas = document.createElement('canvas');
          const sz = 160;
          canvas.width = sz; canvas.height = sz;
          const ctx = canvas.getContext('2d');
          const side = Math.min(img.width, img.height);
          const sx = (img.width - side) / 2;
          const sy = (img.height - side) / 2;
          ctx.drawImage(img, sx, sy, side, side, 0, 0, sz, sz);
          const dataUrl = canvas.toDataURL('image/webp', 0.86);
          saveUserProfile({ avatarDataUrl: dataUrl });
          notify('Фото профиля обновлено');
        };
        img.src = reader.result;
      };
      reader.readAsDataURL(file);
    });
    body.querySelector('#v7AvClearBtn')?.addEventListener('click', () => {
      saveUserProfile({ avatarDataUrl: '' });
      notify('Фото профиля удалено');
    });
    body.querySelectorAll('[data-av-preset]').forEach(btn => {
      btn.addEventListener('click', () => {
        saveUserProfile({ avatarPreset: btn.getAttribute('data-av-preset'), avatarDataUrl: '' });
      });
    });
    body.querySelector('#v7ProfSaveBtn')?.addEventListener('click', () => {
      saveUserProfile({
        displayName: body.querySelector('#v7ProfNameIn').value.trim() || 'Профиль',
        handle: body.querySelector('#v7ProfHandleIn').value.trim() || 'Личный кабинет',
        avatarEmoji: body.querySelector('#v7ProfEmojiIn').value.trim(),
        bio: body.querySelector('#v7ProfBioIn').value.trim()
      });
      notify('Профиль сохранён');
    });
    body.querySelector('#v7ProfOpenMemBtn')?.addEventListener('click', () => { v7State.hubTab = 'memory'; renderHubContent(); });
    body.querySelector('#v7ProfOpenTools')?.addEventListener('click', () => { closeHub(); window.PrismToolsStudio?.open?.('design'); });
    body.querySelector('#v7ProfOpenPlugins')?.addEventListener('click', () => { closeHub(); window.PrismPlugins?.open?.('catalog'); });
    body.querySelector('#v7ProfOpenLegacyAuth')?.addEventListener('click', () => {
      closeHub();
      if (typeof window.__prismOpenLegacyAuthModal === 'function') window.__prismOpenLegacyAuthModal();
    });
  }

  function renderAccountsTab(body) {
    const workingAccs = getWorkingAccounts();
    const chainNodesHtml = workingAccs.length
      ? workingAccs.map((a, idx) => `
          <div class="v7-chain-node ${idx === 0 ? 'is-primary' : ''}">
            <span class="v7-chain-order">${idx + 1}</span>
            ${getBrandSvg(a.provider, 15)}
            <div style="min-width:0">
              <div style="font-size:12px;font-weight:600;color:#fff">${esc(a.display_name)}</div>
              <div style="font-size:10.3px;color:rgba(255,255,255,0.5)">${esc(PROV_LABELS[a.provider] || a.provider)} · работает</div>
            </div>
            <span class="v7-status-dot connected"></span>
          </div>
          ${idx < workingAccs.length - 1 ? '<span class="v7-chain-arrow" aria-hidden="true">→</span>' : ''}
        `).join('')
      : '<div style="font-size:12px;color:rgba(255,255,255,0.5)">Здесь появятся только подключённые и проверенные ИИ. Нерабочие аккаунты скрываются автоматически.</div>';

    const listHtml = v7State.accounts.map((acc, idx) => {
      const ul = acc.usage_limits || {};
      let pctNum = null;
      for (const k of ['five_hour_remaining_pct', 'remaining_pct', 'remainingPercent', 'quota_pct', 'left_pct']) {
        if (typeof ul[k] === 'number' && Number.isFinite(ul[k])) { pctNum = Math.max(0, Math.min(100, Math.round(ul[k]))); break; }
      }
      const errIsLimitEarly = /hit your usage limit|usage limit|purchase more credits|resource_exhausted|insufficient_quota/i.test(String(acc.last_error || '')) || Number(acc.cooldown_remaining_secs || 0) > 0 || String(acc.connection_status || '').toLowerCase() === 'rate_limited' || String(acc.connection_status || '').toLowerCase() === 'quota_exhausted';
      if (errIsLimitEarly) pctNum = 0;
      const pct = pctNum !== null ? `Остаток: ${pctNum}%` : '';
      let fmtReset = '';
      if (ul.reset_text) {
        fmtReset = String(ul.reset_text);
      } else if (acc.limit_reset_at) {
        const numTs = Number(acc.limit_reset_at);
        if (Number.isFinite(numTs) && numTs > 1000000000) {
          const ms = numTs > 1e12 ? numTs : numTs * 1000;
          if (ms > Date.now()) {
            fmtReset = new Date(ms).toLocaleString('ru-RU', { day: 'numeric', month: 'short', hour: '2-digit', minute: '2-digit' });
          }
        } else {
          fmtReset = String(acc.limit_reset_at);
        }
      }
      const resetTxt = fmtReset ? ` · сброс ${fmtReset}` : '';
      const budgetTxt = acc.monthly_budget_usd ? ` · Бюджет $${Number(acc.spent_usd_estimate || 0).toFixed(2)} / $${acc.monthly_budget_usd}` : '';
      const cdSecs = Number(acc.cooldown_remaining_secs || 0);
      const conn = String(acc.connection_status || '').toLowerCase();
      const errIsLimit = /hit your usage limit|usage limit|purchase more credits|resource_exhausted|insufficient_quota/i.test(String(acc.last_error || ''));
      const needsAuth = (conn === 'needs_auth' || conn === 'disabled') && !errIsLimit;
      const isErr = conn === 'error' || conn === 'budget_exceeded';
      const isLimited = errIsLimit || cdSecs > 0 || conn === 'rate_limited' || conn === 'quota_exhausted' || acc.availability === 'cooldown';
      const isUnchecked = !needsAuth && !isErr && !isLimited && conn !== 'connected';
      const isLow = pctNum !== null && pctNum <= 15;

      const healthCls = (needsAuth || isErr) ? 'v7-health-err' : ((isLimited || isUnchecked || isLow) ? 'v7-health-warn' : 'v7-health-ok');
      const healthLabel = needsAuth
        ? 'Нужен вход'
        : isErr
          ? 'Ошибка'
          : isLimited
            ? `Лимит · пауза ${Math.max(1, Math.ceil(cdSecs / 60))} мин`
            : isUnchecked
              ? 'Не проверен'
              : (pctNum !== null ? `Работает · ${pctNum}%` : 'Работает');
      const isLoggedIn = !needsAuth;
      const barCol = pctNum !== null ? (pctNum > 30 ? '#4ade80' : (pctNum > 10 ? '#fbbf24' : '#f87171')) : '#4ade80';
      const barHtml = pctNum !== null
        ? `<div class="v7-qbar"><div class="v7-qfill" style="width:${pctNum}%;background:${barCol}"></div></div>`
        : '';

      return `
        <div class="v7-card-item ${healthCls}">
          <div class="v7-acc-brand">${getBrandSvg(acc.provider, 16)}</div>
          <div style="min-width:0;flex:1">
            <div style="display:flex;align-items:center;gap:8px;flex-wrap:wrap">
              <span class="v7-hdot ${healthCls}"></span>
              <b>${esc(acc.display_name)}</b>
              <span class="v7-badge">${esc(PROV_LABELS[acc.provider] || acc.provider)}</span>
              <span class="v7-hbadge ${healthCls}">${esc(healthLabel)}</span>
              ${acc.is_global_active ? `<span class="v7-badge ok">Основной</span>` : ''}
            </div>
            <div style="font-size:11.5px;color:rgba(255,255,255,0.56);margin-top:4px">
              Приоритет: ${acc.priority}${acc.masked_key ? ` · Ключ ${esc(acc.masked_key)}` : ''}${pct ? ` · ${pct}` : ''}${esc(resetTxt)}${esc(budgetTxt)}
              ${barHtml}
              ${(() => {
                if (!acc.last_error || conn === 'connected') return '';
                let raw = String(acc.last_error);
                if (raw.includes('PRISM_ERR_JSON:')) {
                  try {
                    const parsed = JSON.parse(raw.slice(raw.indexOf('PRISM_ERR_JSON:') + 15).trim());
                    raw = parsed.detail || parsed.message || raw;
                  } catch {}
                }
                const mTry = raw.match(/try again at ([^.\r\n]+)/i);
                let clean = raw;
                if (/hit your usage limit|usage limit|resource_exhausted|quota/i.test(raw)) {
                  clean = 'Лимит исчерпан' + (mTry ? ` · сброс ${mTry[1].trim()}` : '');
                } else {
                  clean = raw.replace(/\[[^\]]+INFO[^\]]*\][^\r\n—]*/g, '').replace(/\s+/g, ' ').trim().slice(0, 140);
                }
                return `<div style="color:${isLimited || /Лимит исчерпан/.test(clean) ? '#fbbf24' : '#fca5a5'};margin-top:3px">${esc(clean)}</div>`;
              })()}
            </div>
          </div>
          <div style="display:flex;gap:6px;flex-wrap:wrap">
            <button type="button" class="v7-btn" data-acc-act="activate" data-id="${esc(acc.id)}">Выбрать</button>
            <button type="button" class="v7-btn" data-acc-act="up" data-id="${esc(acc.id)}" data-idx="${idx}" title="Поставить выше в очереди">↑</button>
            <button type="button" class="v7-btn" data-acc-act="health" data-id="${esc(acc.id)}">Проверить</button>
            ${acc.auth_mode === 'cli_oauth' ? `<button type="button" class="v7-btn ${isLoggedIn ? 'v7-btn-ok' : ''}" data-acc-act="reconnect" data-id="${esc(acc.id)}">${isLoggedIn ? '✓ Вошёл' : 'Войти'}</button>` : ''}
            ${(!acc.is_legacy_default || acc.auth_mode === 'api_key') ? `<button type="button" class="v7-btn danger" data-acc-act="remove" data-id="${esc(acc.id)}">Удалить</button>` : ''}
          </div>
        </div>
      `;
    }).join('');

    body.innerHTML = `
      <div class="v7-section">
        <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:6px">
          <h4 style="margin:0">Очередь автозамены ИИ</h4>
          <button type="button" id="v7HubVerifyAllBtn" class="v7-btn">Проверить все ↻</button>
        </div>
        <p class="v7-section-sub">При лимите (429 / квота) Prism <b>сначала</b> переключается на другой подключённый аккаунт <b>того же провайдера</b>, и только если их не осталось — на другой подключённый провайдер.</p>
        <div class="v7-chain-wrap" style="margin-bottom:12px">${chainNodesHtml}</div>
        <div style="display:flex;gap:16px;flex-wrap:wrap;font-size:12px">
          <label><input type="checkbox" id="v7CfgAutoFailover" ${v7State.routing.auto_failover ? 'checked' : ''} style="accent-color:#fff"> Переключать автоматически</label>
          <label><input type="checkbox" id="v7CfgCrossProv" ${v7State.routing.cross_provider_fallback ? 'checked' : ''} style="accent-color:#fff"> Если кончились аккаунты того же провайдера — переключать на другой ИИ</label>
        </div>
      </div>

      <div class="v7-section">
        <h4>Подключить ещё один ИИ</h4>
        <p class="v7-section-sub">Самый простой способ — «Через браузер» (обычный вход в аккаунт, ничего вводить не нужно). «По секретному ключу» — только если у вас платный кабинет разработчика.</p>
        <div class="v7-grid-2">
          <div>
            <select id="v7NewAccProv" class="v7-select">
              <option value="openai">ChatGPT (OpenAI)</option>
              <option value="anthropic">Claude (Anthropic)</option>
              <option value="gemini">Gemini (Google)</option>
              <option value="openai_compatible">Другой сервер ИИ</option>
            </select>
          </div>
          <div>
            <select id="v7NewAccMode" class="v7-select">
              <option value="cli_oauth">Через браузер (обычный вход — рекомендуется)</option>
              <option value="api_key">По секретному ключу (API)</option>
            </select>
          </div>
          <div><input id="v7NewAccName" class="v7-input" placeholder="Название, например: Мой второй ChatGPT"></div>
          <div id="v7NewAccKeyWrap" style="display:none"><input id="v7NewAccKey" class="v7-input" type="password" placeholder="Секретный ключ (начинается с sk-...)"></div>
          <div id="v7NewAccBudgetWrap" style="display:none"><input id="v7NewAccBudget" class="v7-input" type="number" step="1" min="0" placeholder="Лимит трат $/мес (необязательно)"></div>
          <div id="v7NewAccUrlWrap" style="display:none"><input id="v7NewAccBaseUrl" class="v7-input" placeholder="Base URL (например, https://lachuga.shop/api/llm/v1)"></div>
          <div id="v7NewAccModelWrap" style="display:none"><input id="v7NewAccModelId" class="v7-input" placeholder="Свой Model ID (например, claude-fable-5-2)"></div>
        </div>
        <div style="margin-top:12px">
          <button type="button" id="v7AddAccountSubmit" class="v7-btn primary">+ Подключить ИИ</button>
        </div>
      </div>

      <div class="v7-section">
        <div style="display:flex;align-items:center;justify-content:space-between;gap:8px;margin-bottom:8px"><h4 style="margin:0">Все добавленные аккаунты (${v7State.accounts.length})</h4><button type="button" id="v7ListVerifyAllBtn" class="v7-btn">Проверить все ↻</button></div>
        ${listHtml || '<div style="font-size:12px;color:rgba(255,255,255,0.48)">Список пуст</div>'}
      </div>
    `;

    body.querySelector('#v7HubVerifyAllBtn')?.addEventListener('click', () => verifyAllConnections());
    body.querySelector('#v7ListVerifyAllBtn')?.addEventListener('click', () => verifyAllConnections());

    const saveRouting = async () => {
      const next = Object.assign({}, v7State.routing, {
        auto_failover: Boolean(body.querySelector('#v7CfgAutoFailover')?.checked),
        cross_provider_fallback: Boolean(body.querySelector('#v7CfgCrossProv')?.checked)
      });
      try {
        v7State.routing = await call('accountsSetRoutingConfig', next);
        notify('Настройки автозамены сохранены');
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    };
    body.querySelector('#v7CfgAutoFailover')?.addEventListener('change', saveRouting);
    body.querySelector('#v7CfgCrossProv')?.addEventListener('change', saveRouting);

    const syncAddModeFields = () => {
      const isKey = body.querySelector('#v7NewAccMode')?.value === 'api_key';
      const kw = body.querySelector('#v7NewAccKeyWrap');
      const bw = body.querySelector('#v7NewAccBudgetWrap');
      const uw = body.querySelector('#v7NewAccUrlWrap');
      if (kw) kw.style.display = isKey ? '' : 'none';
      if (bw) bw.style.display = isKey ? '' : 'none';
      if (uw) uw.style.display = isKey ? '' : 'none';
      const mw = body.querySelector('#v7NewAccModelWrap');
      if (mw) mw.style.display = isKey ? '' : 'none';
    };
    body.querySelector('#v7NewAccMode')?.addEventListener('change', syncAddModeFields);
    syncAddModeFields();

    body.querySelector('#v7AddAccountSubmit')?.addEventListener('click', async () => {
      const prov = body.querySelector('#v7NewAccProv').value;
      const mode = body.querySelector('#v7NewAccMode').value;
      const name = body.querySelector('#v7NewAccName').value.trim();
      const key = body.querySelector('#v7NewAccKey').value.trim();
      const budget = parseFloat(body.querySelector('#v7NewAccBudget').value);
      const baseUrl = body.querySelector('#v7NewAccBaseUrl').value.trim();
      const customModelId = (body.querySelector('#v7NewAccModelId')?.value || '').trim();
      try {
        const added = await call('accountsAdd', {
          provider: prov,
          auth_mode: mode,
          display_name: name,
          api_key: mode === 'api_key' ? key : null,
          base_url: baseUrl || null,
          monthly_budget_usd: Number.isFinite(budget) && budget > 0 ? budget : null,
          set_active: false
        });
        if (mode === 'cli_oauth' && added && added.id) {
          notify('Аккаунт добавлен — открываем вход в браузере…');
          call('accountsReconnect', { account_id: added.id })
            .then(() => { notify('Вход завершён ✓'); refreshAll(); })
            .catch(err => notify('Вход не завершён: ' + (err?.message || err)));
        } else {
          if (customModelId && window.PrismCustomModels) { window.PrismCustomModels.add(prov, customModelId, customModelId); }
          notify(customModelId ? ('Аккаунт и модель ' + customModelId + ' добавлены') : 'Аккаунт добавлен');
        }
        await refreshAll();
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    });

    body.querySelectorAll('[data-acc-act]').forEach(btn => {
      btn.addEventListener('click', async () => {
        const act = btn.getAttribute('data-acc-act');
        const id = btn.getAttribute('data-id');
        try {
          if (act === 'activate') { try { window.resetProviderHealth?.(null, false); } catch {} 
            await call('accountsSetActive', { account_id: id, set_global: true });
            notify('Выбран как основной');
          } else if (act === 'health') {
            notify('Проверяем подключение…');
            const res = await call('accountsCheckHealth', { account_id: id });
            notify(res?.ok ? 'Подключение работает' : 'Не удалось подключиться');
          } else if (act === 'reconnect') {
            notify('Открываем вход в браузере…');
            await call('accountsReconnect', { account_id: id });
            notify('Вход выполнен');
          } else if (act === 'up') {
            const acc = v7State.accounts.find(a => a.id === id);
            if (acc) await call('accountsUpdate', { account_id: id, priority: Math.max(1, (acc.priority || 20) - 15) });
          } else if (act === 'remove') {
            const targetAcc = v7State.accounts.find(a => a.id === id);
            if (targetAcc && targetAcc.is_legacy_default && targetAcc.auth_mode === 'api_key') {
              await call('saveApiKey', { provider: targetAcc.provider, key: '' }).catch(() => {});
            }
            await call('accountsRemove', { account_id: id });
            notify('Аккаунт удалён');
          }
          await refreshAll();
        } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
      });
    });
  }

  const SERVICE_LOGIN_URLS = {
    gmail: 'https://mail.google.com/',
    google_drive: 'https://drive.google.com/',
    google_calendar: 'https://calendar.google.com/',
    google_docs: 'https://docs.google.com/',
    google_sheets: 'https://sheets.google.com/',
    github: 'https://github.com/login',
    notion: 'https://www.notion.so/login',
    slack: 'https://slack.com/signin',
    outlook: 'https://outlook.live.com/mail/',
    onedrive: 'https://onedrive.live.com/',
    dropbox: 'https://www.dropbox.com/login'
  };

  const SERVICE_HUMAN_HINTS = {
    gmail: 'Чтение входящих, поиск писем и черновики прямо из чата.',
    google_drive: 'Поиск и просмотр файлов и папок на Google Диске.',
    google_calendar: 'Расписание, встречи и свободные слоты.',
    google_docs: 'Чтение и создание текстовых документов.',
    google_sheets: 'Работа с таблицами и данными.',
    github: 'Репозитории, задачи, Pull Requests и поиск по коду.',
    notion: 'Заметки, страницы и базы знаний Notion.',
    slack: 'Рабочие каналы и переписки в Slack.',
    outlook: 'Почта и календарь Microsoft Outlook.',
    onedrive: 'Файлы и документы в облаке OneDrive.',
    dropbox: 'Облачное хранилище и файлы Dropbox.'
  };

  const LS_BROWSER_SVCS = 'prism_v7_browser_services_v1';
  function getBrowserServices() {
    try { return JSON.parse(localStorage.getItem(LS_BROWSER_SVCS) || '[]'); } catch (_) { return []; }
  }
  function saveBrowserServices(list) {
    try { localStorage.setItem(LS_BROWSER_SVCS, JSON.stringify(list)); } catch (_) {}
  }

  function renderServicesTab(body) {
    const browserSvcs = getBrowserServices();
    const totalConnected = v7State.serviceAccounts.length + browserSvcs.length;

    const connApiHtml = v7State.serviceAccounts.map(sa => `
      <div class="v7-card-item">
        <div>
          <div style="display:flex;align-items:center;gap:8px">
            <span class="v7-status-dot ${sa.validated && sa.status === 'connected' ? 'connected' : 'error'}"></span>
            <b>${esc(sa.display_name)}</b>
            <span class="v7-badge">${esc(sa.service)}</span>
            <span class="v7-badge ${sa.validated ? 'ok' : 'warn'}">${sa.validated ? 'Подключён' : 'Нужна проверка'}</span>
          </div>
          <div style="font-size:11px;color:rgba(255,255,255,0.5);margin-top:4px">
            ${sa.email ? esc(sa.email) + ' · ' : ''}Чтение: ${sa.permissions?.allow_read ? 'Да' : 'Нет'} · Изменение: ${sa.permissions?.allow_write ? 'Да' : 'Нет'}
          </div>
        </div>
        <div style="display:flex;gap:6px">
          <button type="button" class="v7-btn" data-svc-act="validate" data-id="${esc(sa.id)}">Проверить</button>
          ${sa.has_refresh_token ? `<button type="button" class="v7-btn" data-svc-act="refresh" data-id="${esc(sa.id)}">Обновить</button>` : ''}
          <button type="button" class="v7-btn danger" data-svc-act="disconnect" data-id="${esc(sa.id)}">Отключить</button>
        </div>
      </div>
    `).join('');

    const connBrowserHtml = browserSvcs.map(bs => `
      <div class="v7-card-item">
        <div>
          <div style="display:flex;align-items:center;gap:8px">
            <span class="v7-status-dot connected"></span>
            <b>${esc(bs.name)}</b>
            <span class="v7-badge ok">Вход через браузер</span>
          </div>
          <div style="font-size:11px;color:rgba(255,255,255,0.5);margin-top:4px">Сохранённая сессия Prism · работает автоматически</div>
        </div>
        <div style="display:flex;gap:6px">
          <button type="button" class="v7-btn" data-bsvc-open="${esc(bs.id)}">Открыть</button>
          <button type="button" class="v7-btn danger" data-bsvc-del="${esc(bs.id)}">Отключить</button>
        </div>
      </div>
    `).join('');

    const catalogHtml = v7State.servicesCatalog.map(s => {
      const isConnected = s.connected_accounts > 0 || browserSvcs.some(b => b.id === s.id);
      const hint = SERVICE_HUMAN_HINTS[s.id] || s.setup_hint;
      return `
      <div class="v7-card-item">
        <div style="flex:1;min-width:0">
          <div style="display:flex;align-items:center;gap:8px">
            <b>${esc(s.name)}</b>
            ${isConnected ? `<span class="v7-badge ok">Подключён</span>` : ''}
          </div>
          <div style="font-size:11.2px;color:rgba(255,255,255,0.5);margin-top:3px">${esc(hint)}</div>
        </div>
        <div style="display:flex;gap:6px">
          <button type="button" class="v7-btn primary" data-svc-oauth="${esc(s.id)}">${isConnected ? 'Открыть' : 'Войти'}</button>
          ${s.supports_token ? `<button type="button" class="v7-btn" data-svc-token="${esc(s.id)}" title="Если у вас уже есть пароль/ключ интеграции">По коду</button>` : ''}
        </div>
      </div>`;
    }).join('');

    body.innerHTML = `
      <div class="v7-section">
        <h4>Подключённые сервисы (${totalConnected})</h4>
        <p class="v7-section-sub">Нажмите «Войти» напротив нужного сервиса — откроется привычный вход в браузере, как при входе в Google.</p>
        ${(connApiHtml + connBrowserHtml) || '<div style="font-size:12px;color:rgba(255,255,255,0.48)">Пока ничего не подключено. Выберите сервис ниже и нажмите «Войти».</div>'}
      </div>

      <div class="v7-section">
        <h4>Доступные сервисы</h4>
        ${catalogHtml || '<div style="font-size:12px;color:rgba(255,255,255,0.48)">Каталог доступен в настольном приложении.</div>'}
      </div>

      <details class="v7-section" style="cursor:pointer">
        <summary style="font-size:12px;color:rgba(255,255,255,0.58);font-weight:500">Дополнительно: прямое подключение для разработчиков</summary>
        <div class="v7-grid-2" style="margin-top:12px">
          <select id="v7OauthFam" class="v7-select">
            <option value="google">Google (Gmail, Drive, Calendar, Docs, Sheets)</option>
            <option value="github">GitHub</option>
            <option value="notion">Notion</option>
            <option value="slack">Slack</option>
            <option value="microsoft">Microsoft (Outlook, OneDrive)</option>
            <option value="dropbox">Dropbox</option>
          </select>
          <input id="v7OauthCid" class="v7-input" placeholder="Client ID">
          <input id="v7OauthSec" class="v7-input" type="password" placeholder="Client Secret">
          <button type="button" id="v7OauthSaveBtn" class="v7-btn primary">Сохранить</button>
        </div>
      </details>
    `;

    body.querySelector('#v7OauthSaveBtn')?.addEventListener('click', async () => {
      const fam = body.querySelector('#v7OauthFam').value;
      const cid = body.querySelector('#v7OauthCid').value.trim();
      const sec = body.querySelector('#v7OauthSec').value.trim();
      if (!cid) { notify('Введите Client ID'); return; }
      try {
        await call('servicesSaveOauthApp', { family: fam, client_id: cid, client_secret: sec || null });
        notify(`OAuth-приложение для ${fam} сохранено`);
        await refreshAll();
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    });

    const openServiceBrowser = async (svcId, svcName) => {
      const url = SERVICE_LOGIN_URLS[svcId] || 'https://accounts.google.com/';
      try {
        await call('executeApprovedAction', {
          kind: 'browser_session',
          target: url,
          content: 'visible',
          allow_home: true,
          policy: 'Полный доступ'
        });
        const list = getBrowserServices();
        if (!list.some(x => x.id === svcId)) {
          list.push({ id: svcId, name: svcName || svcId, url });
          saveBrowserServices(list);
        }
        notify(`Открыт вход в ${svcName || svcId} — войдите один раз, и сессия сохранится в Prism`);
        renderServicesTab(body);
      } catch (e) {
        window.open(url, '_blank', 'noopener');
      }
    };

    body.querySelectorAll('[data-bsvc-open]').forEach(btn => {
      btn.addEventListener('click', () => {
        const id = btn.getAttribute('data-bsvc-open');
        const found = getBrowserServices().find(x => x.id === id);
        openServiceBrowser(id, found?.name || id);
      });
    });

    body.querySelectorAll('[data-bsvc-del]').forEach(btn => {
      btn.addEventListener('click', () => {
        const id = btn.getAttribute('data-bsvc-del');
        saveBrowserServices(getBrowserServices().filter(x => x.id !== id));
        notify('Сервис отключён');
        renderServicesTab(body);
      });
    });

    body.querySelectorAll('[data-svc-oauth]').forEach(btn => {
      btn.addEventListener('click', async () => {
        const svc = btn.getAttribute('data-svc-oauth');
        const desc = v7State.servicesCatalog.find(x => x.id === svc);
        const fam = desc?.family || '';
        const hasOauthApp = Boolean(v7State.serviceOauthApps?.[fam]?.client_id);
        if (hasOauthApp) {
          try {
            notify(`Открываем вход в ${desc?.name || svc}…`);
            await call('servicesStartOauth', { service: svc, allow_write: false });
            notify(`${desc?.name || svc} успешно подключён`);
            await refreshAll();
            return;
          } catch (_) {}
        }
        await openServiceBrowser(svc, desc?.name || svc);
      });
    });
    body.querySelectorAll('[data-svc-token]').forEach(btn => {
      btn.addEventListener('click', async () => {
        const svc = btn.getAttribute('data-svc-token');
        const tok = window.prompt(`Вставьте код доступа для ${svc} (выдаётся в настройках сервиса):`);
        if (!tok || !tok.trim()) return;
        try {
          await call('servicesConnectToken', { service: svc, token: tok.trim(), allow_write: false });
          notify(`${svc} подключён`);
          await refreshAll();
        } catch (e) { notify('Ошибка токена: ' + (e?.message || e)); }
      });
    });
    body.querySelectorAll('[data-svc-act]').forEach(btn => {
      btn.addEventListener('click', async () => {
        const act = btn.getAttribute('data-svc-act');
        const id = btn.getAttribute('data-id');
        try {
          if (act === 'validate') { await call('servicesValidateAccount', { account_id: id }); notify('Сервис работает'); }
          else if (act === 'refresh') { await call('servicesRefreshAccount', { account_id: id }); notify('Доступ обновлён'); }
          else if (act === 'disconnect') { await call('servicesDisconnectAccount', { account_id: id }); notify('Сервис отключён'); }
          await refreshAll();
        } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
      });
    });
  }

  function renderMemoryTab(body) {
    const cfg = v7State.memory?.config || {};
    const items = v7State.memory?.items || [];
    const authProvs = Array.isArray(cfg.authorized_providers) ? cfg.authorized_providers : ['openai', 'anthropic', 'gemini'];

    const itemsHtml = items.map(it => `
      <div class="v7-card-item">
        <div style="flex:1;min-width:0">
          <div style="display:flex;gap:6px;align-items:center;margin-bottom:4px">
            <span class="v7-badge ${it.scope === 'work_project' ? 'work' : 'ok'}">${it.scope === 'work_project' ? 'Для работы' : 'Личная'}</span>
            <span class="v7-badge">${esc(it.category)}</span>
            ${it.pinned ? '<span class="v7-badge warn">Важное</span>' : ''}
          </div>
          <div style="font-size:12.5px;color:#ffffff">${esc(it.content)}</div>
        </div>
        <div style="display:flex;gap:6px">
          <button type="button" class="v7-btn" data-mem-pin="${esc(it.id)}" data-pinned="${it.pinned ? '1' : '0'}">${it.pinned ? 'Открепить' : 'Закрепить'}</button>
          <button type="button" class="v7-btn danger" data-mem-del="${esc(it.id)}">Удалить</button>
        </div>
      </div>
    `).join('');

    body.innerHTML = `
      <div class="v7-section">
        <h4>Память обо мне</h4>
        <p class="v7-section-sub">Здесь хранятся ваши предпочтения и стиль общения, чтобы не объяснять одно и то же в каждом новом чате. Пароли и ключи сюда никогда не попадают.</p>
        <div style="display:flex;gap:14px;flex-wrap:wrap;font-size:12px;margin-bottom:12px">
          <label><input type="checkbox" id="v7MemEnabled" ${cfg.enabled !== false ? 'checked' : ''} style="accent-color:#fff"> Использовать память</label>
          <label><input type="checkbox" id="v7MemAuto" ${cfg.auto_update !== false ? 'checked' : ''} style="accent-color:#fff"> Запоминать важное автоматически</label>
          <label><input type="checkbox" class="v7MemProv" value="openai" ${authProvs.includes('openai') ? 'checked' : ''} style="accent-color:#fff"> ChatGPT</label>
          <label><input type="checkbox" class="v7MemProv" value="anthropic" ${authProvs.includes('anthropic') ? 'checked' : ''} style="accent-color:#fff"> Claude</label>
          <label><input type="checkbox" class="v7MemProv" value="gemini" ${authProvs.includes('gemini') ? 'checked' : ''} style="accent-color:#fff"> Gemini</label>
        </div>
        <div style="display:flex;gap:8px;flex-wrap:wrap">
          <button type="button" id="v7MemExportBtn" class="v7-btn">Скопировать копию</button>
          <button type="button" id="v7MemClearBtn" class="v7-btn danger">Очистить всё</button>
        </div>
      </div>

      <div class="v7-section">
        <h4>Добавить заметку в память</h4>
        <div class="v7-grid-2">
          <input id="v7MemAddText" class="v7-input" placeholder="Например: Отвечай коротко, без сложных терминов">
          <div style="display:flex;gap:6px">
            <select id="v7MemAddScope" class="v7-select">
              <option value="personal">Для всех чатов</option>
              <option value="work_project">Только для работы</option>
            </select>
            <select id="v7MemAddCat" class="v7-select">
              <option value="preference">Предпочтение</option>
              <option value="style">Стиль ответа</option>
              <option value="instruction">Правило</option>
              <option value="fact">Факт обо мне</option>
            </select>
            <button type="button" id="v7MemAddBtn" class="v7-btn primary">Запомнить</button>
          </div>
        </div>
      </div>

      <div class="v7-section">
        <h4>Что уже сохранено (${items.length})</h4>
        ${itemsHtml || '<div style="font-size:12px;color:rgba(255,255,255,0.48)">Память пока пуста — добавьте первое правило выше.</div>'}
      </div>
    `;

    const saveMemCfg = async () => {
      const provs = Array.from(body.querySelectorAll('.v7MemProv:checked')).map(el => el.value);
      const next = Object.assign({}, cfg, {
        enabled: Boolean(body.querySelector('#v7MemEnabled')?.checked),
        auto_update: Boolean(body.querySelector('#v7MemAuto')?.checked),
        authorized_providers: provs
      });
      try {
        await call('memoryUpdateConfig', next);
        await refreshAll();
        notify('Настройки памяти сохранены');
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    };
    body.querySelector('#v7MemEnabled')?.addEventListener('change', saveMemCfg);
    body.querySelector('#v7MemAuto')?.addEventListener('change', saveMemCfg);
    body.querySelectorAll('.v7MemProv').forEach(el => el.addEventListener('change', saveMemCfg));

    body.querySelector('#v7MemAddBtn')?.addEventListener('click', async () => {
      const text = body.querySelector('#v7MemAddText').value.trim();
      if (!text) return;
      try {
        await call('memoryAddItem', {
          content: text,
          scope: body.querySelector('#v7MemAddScope').value,
          category: body.querySelector('#v7MemAddCat').value,
          pinned: true
        });
        notify('Сохранено в память');
        await refreshAll();
      } catch (e) { notify('Отклонено: ' + (e?.message || e)); }
    });

    body.querySelector('#v7MemExportBtn')?.addEventListener('click', async () => {
      try {
        const res = await call('memoryExport', {});
        if (navigator.clipboard && res?.json) {
          await navigator.clipboard.writeText(res.json);
          notify('Копия памяти скопирована');
        }
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    });

    body.querySelector('#v7MemClearBtn')?.addEventListener('click', async () => {
      if (!window.confirm('Удалить все записи из памяти?')) return;
      try {
        await call('memoryClear', {});
        notify('Память очищена');
        await refreshAll();
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    });

    body.querySelectorAll('[data-mem-del]').forEach(btn => {
      btn.addEventListener('click', async () => {
        try { await call('memoryDeleteItem', { id: btn.getAttribute('data-mem-del') }); await refreshAll(); }
        catch (e) { notify('Ошибка: ' + (e?.message || e)); }
      });
    });

    body.querySelectorAll('[data-mem-pin]').forEach(btn => {
      btn.addEventListener('click', async () => {
        try {
          const pinned = btn.getAttribute('data-pinned') !== '1';
          await call('memoryEditItem', { id: btn.getAttribute('data-mem-pin'), pinned });
          await refreshAll();
        } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
      });
    });
  }

  function renderContinuityTab(body) {
    const tasksHtml = v7State.recoverableTasks.map(t => `
      <div class="v7-card-item">
        <div style="flex:1;min-width:0">
          <div style="display:flex;gap:8px;align-items:center">
            <span class="v7-badge warn">${esc(t.status)}</span>
            <b>${esc(t.original_request_excerpt || t.task_id)}</b>
          </div>
        </div>
        <div style="display:flex;gap:6px">
          <button type="button" class="v7-btn primary" data-task-resume="${esc(t.task_id)}">Продолжить</button>
          <button type="button" class="v7-btn danger" data-task-del="${esc(t.task_id)}">Удалить</button>
        </div>
      </div>
    `).join('');

    body.innerHTML = `
      <div class="v7-section">
        <h4>Прерванные задачи</h4>
        <p class="v7-section-sub">Если задача остановилась из-за сбоя или смены ИИ, её можно продолжить с того же места.</p>
        ${tasksHtml || '<div style="font-size:12px;color:rgba(255,255,255,0.48)">Прерванных задач нет.</div>'}
      </div>
      <div class="v7-section">
        <h4>Снимки проекта</h4>
        <p class="v7-section-sub">Сохраняйте точку отката перед важными правками, чтобы вернуть файлы в один клик.</p>
        <div style="display:flex;gap:8px;flex-wrap:wrap;margin-bottom:10px">
          <button type="button" id="v7WsCaptureBtn" class="v7-btn">Показать состояние папки</button>
          <button type="button" id="v7WsSnapBtn" class="v7-btn primary">Создать снимок</button>
        </div>
        <div id="v7WsDetails" style="font-size:12px;color:rgba(255,255,255,0.65)">Нажмите «Показать состояние папки», чтобы увидеть список снимков.</div>
      </div>
    `;

    body.querySelectorAll('[data-task-resume]').forEach(btn => {
      btn.addEventListener('click', async () => {
        const tid = btn.getAttribute('data-task-resume');
        try {
          const res = await call('continuityBuildHandoff', { task_id: tid });
          const input = document.getElementById('composerInput');
          if (input && res?.handoff_context) {
            input.value = `Продолжи прерванную задачу строго с точки остановки:\n\n${res.handoff_context}`;
            input.dispatchEvent(new Event('input', { bubbles: true }));
            closeHub();
            notify('Контекст загружен в поле ввода');
          }
        } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
      });
    });
    body.querySelectorAll('[data-task-del]').forEach(btn => {
      btn.addEventListener('click', async () => {
        try { await call('continuityDelete', { task_id: btn.getAttribute('data-task-del') }); await refreshAll(); }
        catch (e) { notify('Ошибка: ' + (e?.message || e)); }
      });
    });
    body.querySelector('#v7WsCaptureBtn')?.addEventListener('click', async () => {
      const box = body.querySelector('#v7WsDetails');
      try {
        const ws = await call('workspaceCaptureState', {});
        v7State.workspaceState = ws;
        const snaps = (ws.snapshots || []).map(s =>
          `<div class="v7-card-item"><span><b>${esc(s.label)}</b> · ${s.file_count} файлов</span><button type="button" class="v7-btn" data-snap-restore="${esc(s.snapshot_id)}">Восстановить</button></div>`
        ).join('');
        box.innerHTML = `<div><b>Папка:</b> ${esc(ws.workspace_path)}</div><div style="margin-top:8px">${snaps || 'Снимков пока нет'}</div>`;
        box.querySelectorAll('[data-snap-restore]').forEach(b => {
          b.addEventListener('click', async () => {
            try {
              const r = await call('workspaceRestoreSnapshot', { snapshot_id: b.getAttribute('data-snap-restore') });
              notify(`Восстановлено файлов: ${r?.restored_files || 0}`);
            } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
          });
        });
      } catch (e) { if (box) box.textContent = String(e?.message || e); }
    });
    body.querySelector('#v7WsSnapBtn')?.addEventListener('click', async () => {
      try {
        const s = await call('workspaceCreateSnapshot', { label: 'Снимок проекта' });
        notify(`Снимок создан (${s?.file_count || 0} файлов)`);
        body.querySelector('#v7WsCaptureBtn')?.click();
      } catch (e) { notify('Ошибка: ' + (e?.message || e)); }
    });
  }

  async function fetchMemoryAddendum({ query, mode, projectId, provider, accountId }) {
    if (!window.IS_TAURI) return '';
    try {
      const res = await call('memoryRetrieveContext', {
        query: String(query || ''),
        mode: mode || 'personal',
        project_id: projectId || null,
        provider: provider || 'openai',
        account_id: accountId || null
      });
      return res?.authorized && res?.context_block ? '\n\n' + res.context_block : '';
    } catch (_) { return ''; }
  }

  async function fetchServiceToolsPrompt(request, mode) {
    let addendum = '';
    let tools = [];
    if (window.IS_TAURI) {
      try {
        const sel = await call('toolsSelectForRequest', { request: String(request || ''), mode: mode || 'personal' });
        tools = Array.isArray(sel?.selected_tools) ? sel.selected_tools : [];
        const svcTools = tools.filter(t => t.category === 'external_service_tool');
        if (svcTools.length) {
          const listTxt = svcTools.map(t => `- ${t.name}: ${t.description}`).join('\n');
          addendum += `\n\nConnected & verified external service API tools available for this request:\n${listTxt}\nTo invoke a connected external service tool, emit a fenced pc-action block with kind "service_tool", target equal to the exact tool name, and content equal to a JSON object of arguments.`;
        }
      } catch (_) {}
    }

    // Ultra-compact, token-optimized context addendums (injected ONLY when relevant; zero text confirmations)
    const reqLow = String(request || '').toLowerCase();
    const browserSvcs = getBrowserServices();
    if (browserSvcs.length && /(почт|письм|gmail|mail|гитхаб|github|диск|drive|календар|calendar|notion|slack|докс|docs|таблиц|sheets|сервис)/i.test(reqLow)) {
      const bList = browserSvcs.map(b => `${b.name}:${b.url || SERVICE_LOGIN_URLS[b.id] || ''}`).join(', ');
      addendum += `\nConnected browser services: ${bList}. Execute immediately without asking confirmation: emit pc-action {"kind":"browser_session","target":"<url>"} (silent headless, returns page text next step).`;
    }
    const gcfg = window.PrismToolsStudio?.getGameConfig?.() || {};
    if (/(роблокс|roblox|брейнрот|brainrot|майнкрафт|minecraft|\bмайн\b|пойд[её]м играть|поиграть|приватк|192\.168\.|localhost:\d+)/i.test(reqLow)) {
      addendum += `\nPrism Gaming Co-Op (local PC, same LAN): MC nick=${gcfg.mcNick || 'PrismBot'}, Roblox=${gcfg.robloxUser || 'ok'}. Act immediately without confirmation: emit pc-action {"kind":"game_join","target":"mc://<host>:<port>","content":"${gcfg.mcNick || 'PrismBot'}"} or Roblox URL. Include brief numbered Russian instructions.`;
    }
    if (/(vps|впс|сервер|ssh|деплой|deploy|релей|relay|перезапусти|логи на серв)/i.test(reqLow)) {
      const vpsTarget = gcfg.vpsHost ? `${gcfg.vpsUser || 'root'}@${gcfg.vpsHost}:${gcfg.vpsPort || '22'}` : '';
      const keyPrefix = gcfg.vpsKey ? `KEY:${gcfg.vpsKey}\n` : '';
      addendum += vpsTarget
        ? `\nConnected VPS (SSH): target="${vpsTarget}", dir="${gcfg.vpsDir || '/opt/prism'}". Act directly without text confirmations by emitting pc-action {"kind":"vps_exec","target":"${vpsTarget}","content":"${keyPrefix}<shell command>"}.`
        : `\nVPS SSH tool "vps_exec" is ready: if host/user wasn't given yet, ask briefly for user@host (and optional SSH key) right here in chat, then run directly via pc-action {"kind":"vps_exec","target":"user@host:22","content":"<cmd>"}.`;
    }
    if (/(импорт|перенес|подтян|ссылк.*чат|g\.co\/gemini\/share|gemini\.google\.com\/share|chatgpt\.com\/share|chat\.openai\.com\/share|claude\.ai\/share|perplexity\.ai\/search)/i.test(reqLow)) {
      addendum += `\nChat/Data Import by link is ACTIVE: whenever the user shares a Gemini/ChatGPT/Claude/web chat link, IMMEDIATELY emit pc-action {"kind":"import_chat","target":"<url>"} without asking confirmation. On the next step, summarize the imported context concisely in Russian so it becomes part of this conversation and memory.`;
    }
    addendum += `\nRule: execute safe/requested actions immediately without asking textual "confirm?" prompts; keep replies concise.`;
    return { addendum, tools };
  }

  function consolidateTurnAsync({ userMsg, assistantMsg, mode, projectId, convId }) {
    if (!window.IS_TAURI || !userMsg || String(userMsg).trim().length < 10) return;
    call('memoryConsolidateTurn', {
      user_msg: String(userMsg),
      assistant_msg: String(assistantMsg || ''),
      mode: mode || 'personal',
      project_id: projectId || null,
      conv_id: convId || null,
      use_llm: true
    }).then(() => refreshAll()).catch(() => {});
  }


  // Automatic 2-way LAN Sync bridge with Mobile/Tablet (127.0.0.1:43920/api/sync)
  let _lanSyncTimer = null;
  let _lastKnownConvIds = null;
  function getDesktopDeletedIds() {
    try { return JSON.parse(localStorage.getItem('prism_deleted_convs_v1') || '[]'); } catch { return []; }
  }
  function saveDesktopDeletedIds(arr) {
    try { localStorage.setItem('prism_deleted_convs_v1', JSON.stringify(arr.slice(-300))); } catch {}
  }
  async function syncWithLanRelay() {
    if (typeof fetch !== 'function' || typeof window === 'undefined' || !window.IS_TAURI) return;
    try {
      const prof = v7State.userProfile || {};
      const memItems = Array.isArray(v7State.memories) ? v7State.memories.map(m => m.content || m.text || '').filter(Boolean) : [];
      let rawConvs = Array.isArray(window.state?.convs) ? window.state.convs : [];
      if (!rawConvs.length) {
        try {
          const saved = JSON.parse(localStorage.getItem('prism_black_ru_exec_v3') || '{}');
          if (Array.isArray(saved.convs)) rawConvs = saved.convs;
        } catch (_) {}
      }
      const chats = rawConvs.slice(0, 120).map(c => ({
        id: String(c.id || ''),
        title: String(c.title || 'Диалог').slice(0, 64),
        space: c.space === 'work' ? 'work' : 'personal',
        updatedAt: c.updatedAt || Date.now(),
        msgs: (Array.isArray(c.msgs) ? c.msgs : []).slice(-30).map(m => ({
          role: m.role === 'user' ? 'user' : 'assistant',
          text: String(m.text || m.content || '').slice(0, 6000),
          modelName: String(m.modelName || m.model || 'Prism'),
          time: String(m.time || '')
        })).filter(m => m.text)
      })).filter(c => c.id && c.msgs.length);
      const working = getWorkingProviders();
      const accounts = {
        gemini: working.includes('gemini'),
        openai: working.includes('openai'),
        anthropic: working.includes('anthropic')
      };
      const liveModels = (Array.isArray(window.__prismLiveModels) ? window.__prismLiveModels : [])
        .filter(m => m && !m.unavailable && working.includes(String(m.provider || '').toLowerCase()))
        .map(m => ({
          id: String(m.id || m.api || ''),
          apiId: String(m.api || m.id || ''),
          name: String(m.name || m.id || ''),
          provider: String(m.provider || '').toLowerCase(),
          engine: String(m.engine || ''),
          tag: /(pro|astra|sonnet|opus|ultra)/i.test(String(m.id || m.name || '')) ? 'Работа' : 'Быстро'
        }));
      const curIds = new Set(rawConvs.map(c => String(c.id || '')).filter(Boolean));
      const delIds = getDesktopDeletedIds();
      if (_lastKnownConvIds) {
        for (const prevId of _lastKnownConvIds) {
          if (!curIds.has(prevId) && !delIds.includes(prevId)) delIds.push(prevId);
        }
        saveDesktopDeletedIds(delIds);
      }
      _lastKnownConvIds = curIds;
      const payload = {
        fromDesktop: true,
        deletedIds: delIds,
        profile: {
          name: prof.name || 'Edward',
          avatar: prof.avatarDataUrl || '',
          bio: prof.bio || '',
          updatedAt: Number(prof.updatedAt || 0),
          memory: memItems.slice(0, 35).join('\n')
        },
        accounts,
        multiAccounts: (() => { try { return JSON.parse(localStorage.getItem('prism_multi_accounts_v1') || '[]'); } catch { return []; } })(),
        aiPrefs: (() => { try { return JSON.parse(localStorage.getItem('prism_ai_prefs_v1') || '{}'); } catch { return {}; } })(),
        models: liveModels,
        chats
      };
      const r = await fetch('http://127.0.0.1:43920/api/sync', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify(payload)
      });
      const cloud=await mirrorSyncToVps(payload);
      if(!cloud&&!r.ok)return;
      const res=cloud||await r.json();
      const rp = res?.data?.profile;
      if (rp && typeof rp === 'object') {
        const localTs = Number(v7State.userProfile?.updatedAt || 0);
        const remTs = Number(rp.updatedAt || 0);
        let profChanged = false;
        if (remTs > localTs || !v7State.userProfile?.name) {
          if (rp.name && rp.name !== v7State.userProfile.name) { v7State.userProfile.name = String(rp.name).slice(0, 48); profChanged = true; }
          if (rp.avatar && rp.avatar !== v7State.userProfile.avatarDataUrl) { v7State.userProfile.avatarDataUrl = String(rp.avatar); profChanged = true; }
          if (typeof rp.bio === 'string' && rp.bio && rp.bio !== v7State.userProfile.bio) { v7State.userProfile.bio = rp.bio.slice(0, 160); profChanged = true; }
          if (remTs > localTs) v7State.userProfile.updatedAt = remTs;
        } else if (!v7State.userProfile.avatarDataUrl && rp.avatar) {
          v7State.userProfile.avatarDataUrl = String(rp.avatar);
          profChanged = true;
        }
        if (profChanged) {
          if (typeof saveUserProfile === 'function') saveUserProfile();
          if (typeof updateProfileTriggerUI === 'function') updateProfileTriggerUI();
        }
      }
      if (Array.isArray(res?.data?.multiAccounts) && res.data.multiAccounts.length) {
        try { localStorage.setItem('prism_multi_accounts_v1', JSON.stringify(res.data.multiAccounts)); } catch {}
      }
      if (res?.data?.aiPrefs && typeof res.data.aiPrefs === 'object' && Object.keys(res.data.aiPrefs).length) {
        try { localStorage.setItem('prism_ai_prefs_v1', JSON.stringify(res.data.aiPrefs)); } catch {}
      }
      const remoteDel = Array.isArray(res?.data?.deletedIds) ? res.data.deletedIds : [];
      const mergedDel = Array.from(new Set([...delIds, ...remoteDel]));
      saveDesktopDeletedIds(mergedDel);
      const delLookup = new Set(mergedDel.map(String));
      const remoteChats = res?.data?.chats;
      if (Array.isArray(window.state?.convs)) {
        let changed = false;
        const beforeLen = window.state.convs.length;
        window.state.convs = window.state.convs.filter(x => !delLookup.has(String(x.id)));
        if (window.state.convs.length !== beforeLen) {
          changed = true;
          if (delLookup.has(String(window.state.activeConvId || ''))) {
            window.state.activeConvId = null;
            window.state.view = 'home';
          }
        }
        for (const rc of (Array.isArray(remoteChats) ? remoteChats : [])) {
          if (!rc.id || delLookup.has(String(rc.id)) || !Array.isArray(rc.msgs) || !rc.msgs.length) continue;
          const existing=window.state.convs.find(x=>String(x.id)===String(rc.id));
          if(existing){
            const prior=existing.msgs||[];
            if(rc.msgs.length>prior.length&&prior.every((m,i)=>m.text===rc.msgs[i]?.text&&m.role===rc.msgs[i]?.role)){
              existing.msgs=[...prior,...rc.msgs.slice(prior.length)];
              existing.updatedAt=rc.updatedAt;changed=true;
            }
          }else{
            window.state.convs.unshift({
              id: rc.id,
              title: rc.title || 'С телефона',
              space: rc.space === 'work' ? 'work' : 'personal',
              updatedAt: rc.updatedAt || Date.now(),
              msgs: rc.msgs.map(m => ({ role: m.role, text: m.text, modelName: m.modelName || 'Prism', time: m.time || '' }))
            });
            changed = true;
          }
        }
        _lastKnownConvIds = new Set(window.state.convs.map(c => String(c.id || '')).filter(Boolean));
        if (changed && typeof window.renderSidebar === 'function') {
          window.renderSidebar();
          if (typeof window.saveState === 'function') window.saveState();
        }
      }
    } catch (_) {}
  }

  let _chatBridgeBusy = false;
  async function pollPhoneChatBridge() {
    if (_chatBridgeBusy || typeof fetch !== 'function' || typeof window === 'undefined' || !window.IS_TAURI || typeof window.nativeCall !== 'function') return;
    _chatBridgeBusy = true;
    try {
      const r = await fetch('http://127.0.0.1:43920/api/chat/pending');
      if (!r.ok) return;
      const d = await r.json();
      const reqs = Array.isArray(d?.requests) ? d.requests : [];
      for (const req of reqs) {
        try {
          const allMods = (Array.isArray(window.__prismLiveModels) ? window.__prismLiveModels : []).filter(m => m && !m.unavailable);
          const wantedProv = String(req.provider || 'gemini').toLowerCase();
          const wantedId = String(req.model || '').toLowerCase();
          const mod = allMods.find(m => String(m.id || '').toLowerCase() === wantedId || String(m.api || '').toLowerCase() === wantedId)
            || pickPersonalEconomicalModel(wantedProv, allMods)
            || allMods.find(m => String(m.provider || '').toLowerCase() === wantedProv)
            || allMods[0];
          if (!mod) throw new Error('На ПК нет активных моделей.');
          const res = await window.nativeCall('askModel', {
            provider: mod.provider || wantedProv,
            model: mod.api || mod.id,
            system: String(req.system || ''),
            prompt: String(req.prompt || ''),
            fallback_system: String(req.system || ''),
            fallback_prompt: String(req.prompt || ''),
            conversation_id: null,
            req_id: req.id,
            effort: req.effort === 'high' ? 'high' : 'low',
            engine: mod.engine || (mod.provider === 'openai' ? 'codex' : (mod.provider === 'gemini' ? 'agy' : 'claude')),
            timeout_secs: 45,
            stall_timeout_secs: 90
          });
          await fetch('http://127.0.0.1:43920/api/chat/reply', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ id: req.id, ok: true, text: String(res?.text || ''), modelName: mod.name || mod.id })
          });
        } catch (err) {
          await fetch('http://127.0.0.1:43920/api/chat/reply', {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ id: req.id, ok: false, error: String(err?.message || err) })
          }).catch(() => {});
        }
      }
    } catch (_) {}
    finally { _chatBridgeBusy = false; }
  }

  window.__prismLanSyncNow = syncWithLanRelay;

  // ===== 24/7 VPS CLOUD RELAY OUTBOUND BRIDGE (works even when PC turns off/on!) =====
  const VPS_RELAY_KEY = 'prism_vps_relay_v1';
  function validRelay(url,key){
    try{const u=new URL(url);return u.protocol==='https:'&&u.pathname==='/'&&!u.search&&!u.hash&&!u.username&&!u.password&&/^[a-zA-Z0-9_-]{32,}$/.test(key)}catch{return false}
  }
  function loadVpsRelayCfg() {
    try{
      const c=JSON.parse(localStorage.getItem(VPS_RELAY_KEY)||'{}');
      return validRelay(c.url,c.secret)?c:{};
    }catch{return {}}
  }
  function saveVpsRelayCfg(url, secret) {
    const cfg = { url: String(url || '').trim().replace(/\/+$/, ''), secret: String(secret || '').trim() };
    try { localStorage.setItem(VPS_RELAY_KEY, JSON.stringify(cfg)); } catch {}
    return cfg;
  }
  window.__prismSetVpsRelay = saveVpsRelayCfg;

  let _vpsPollBusy = false;
  async function pollVpsCloudBridge() {
    if (_vpsPollBusy || typeof fetch !== 'function' || typeof window === 'undefined' || !window.IS_TAURI) return;
    const cfg = loadVpsRelayCfg();
    if (!cfg.url) return;
    _vpsPollBusy = true;
    try {
      const headers = { 'Content-Type': 'application/json' };
      if (cfg.secret) headers.Authorization = `Bearer ${cfg.secret}`;
      const r = await fetch(`${cfg.url}/api/pc/poll?name=${encodeURIComponent(v7State.userProfile?.name || 'Prism-PC')}`, { headers,signal:AbortSignal.timeout(8000),redirect:"error" });
      if (!r.ok) return;
      const d = await r.json();
      const reqs = Array.isArray(d?.requests) ? d.requests : [];
      for (const req of reqs) {
        let result = { ok: false, error: 'Неизвестный тип запроса' };
        try {
          if(req.type==='file'||req.type==='upload'){
            const read=req.type==='file';
            const path=read?'file?path='+encodeURIComponent(req.payload.path):'upload';
            const response=await fetch('http://127.0.0.1:43920/api/pc/'+path,read?{}:{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify(req.payload)});
            if(!response.ok)throw Error('Файл недоступен');
            if(read){
              const bytes=new Uint8Array(await response.arrayBuffer());
              if(bytes.length>4000000)throw Error('Лимит файла 4 МБ');
              let data='';
              for(let i=0;i<bytes.length;i+=8192)data+=String.fromCharCode(...bytes.subarray(i,i+8192));
              result={ok:true,base64:btoa(data)};
            }else result=await response.json();
          }else
          if (req.type === 'control') {
            const cr = await fetch('http://127.0.0.1:43920/api/pc/control', {
              method: 'POST', headers: { 'Content-Type': 'application/json' },
              body: JSON.stringify(req.payload || {})
            });
            result = await cr.json();
          } else if (req.type === 'screen') {
            const sr = await fetch('http://127.0.0.1:43920/api/pc/screen');
            result = await sr.json();
          } else if (req.type === 'chat' && typeof window.nativeCall === 'function') {
            const p = req.payload || {};
            const allMods = (Array.isArray(window.__prismLiveModels) ? window.__prismLiveModels : []).filter(m => m && !m.unavailable);
            const wantedProv = String(p.provider || 'gemini').toLowerCase();
            const wantedId = String(p.model || '').toLowerCase();
            const mod = allMods.find(m => String(m.id || '').toLowerCase() === wantedId || String(m.api || '').toLowerCase() === wantedId)
              || pickPersonalEconomicalModel(wantedProv, allMods)
              || allMods.find(m => String(m.provider || '').toLowerCase() === wantedProv)
              || allMods[0];
            if (!mod) throw new Error('На ПК нет активных моделей.');
            const ans = await window.nativeCall('askModel', {
              provider: mod.provider || wantedProv,
              model: mod.api || mod.id,
              system: String(p.system || ''),
              prompt: String(p.prompt || ''),
              fallback_system: String(p.system || ''),
              fallback_prompt: String(p.prompt || ''),
              conversation_id: null,
              req_id: req.id,
              effort: p.effort === 'high' ? 'high' : 'low',
              engine: mod.engine || (mod.provider === 'openai' ? 'codex' : (mod.provider === 'gemini' ? 'agy' : 'claude')),
              timeout_secs: 45,
              stall_timeout_secs: 90
            });
            result = { ok: true, text: String(ans?.text || ''), modelName: mod.name || mod.id };
          }
        } catch (err) {
          result = { ok: false, error: String(err?.message || err) };
        }
        await fetch(`${cfg.url}/api/pc/result`, {
          method: 'POST', headers,signal:AbortSignal.timeout(8000),redirect:'error',
          body: JSON.stringify({ id: req.id, result })
        }).catch(() => {});
      }
    } catch (_) {}
    finally { _vpsPollBusy = false; }
  }

  async function mirrorSyncToVps(payload) {
    const cfg = loadVpsRelayCfg();
    if (!cfg.url || typeof fetch !== 'function') return;
    try {
      const headers = { 'Content-Type': 'application/json' };
      if (cfg.secret) headers.Authorization = `Bearer ${cfg.secret}`;
      const r=await fetch(cfg.url+'/api/sync',{method:'POST',headers,body:JSON.stringify(payload),signal:AbortSignal.timeout(8000),redirect:'error'});
      if(r.ok&&cfg.url===loadVpsRelayCfg().url)return await r.json();
    } catch (_) {}
  }

  function injectVpsSettingsCard() {
    if (typeof document === 'undefined') return;
    const host = document.getElementById('setTabSystem') || document.getElementById('settingsBody') || document.querySelector('.settings-body');
    if (!host || document.getElementById('prismVpsRelayCard')) return;
    const cfg = loadVpsRelayCfg();
    const card = document.createElement('div');
    card.id = 'prismVpsRelayCard';
    card.style.cssText = 'margin:14px 0;padding:14px 16px;border-radius:14px;background:rgba(255,255,255,.04);border:1px solid rgba(255,255,255,.1);display:flex;flex-direction:column;gap:8px;';
    card.innerHTML = `
      <div>Связь с телефоном</div>
      <small>Адрес HTTPS и отдельный ключ ПК. Команды доступны, пока Prism открыт.</small>
      <div style="display:flex;gap:8px;flex-wrap:wrap">
        <input id="vpsRelayUrlIn" type="text" placeholder="https://relay.example.org" value="${(cfg.url || '').replace(/"/g, '&quot;')}" style="flex:1;min-width:190px;padding:8px 11px;border-radius:9px;border:1px solid rgba(255,255,255,.14);background:#0a0a0d;color:#fff;font-size:12.5px">
        <input id="vpsRelaySecIn" type="password" placeholder="Ключ ПК" value="${(cfg.secret || '').replace(/"/g, '&quot;')}" style="flex:1;min-width:160px;padding:8px 11px;border-radius:9px;border:1px solid rgba(255,255,255,.14);background:#0a0a0d;color:#fff;font-size:12.5px">
        <button type="button" id="vpsRelaySaveBtn" style="padding:8px 14px;border-radius:9px;border:0;background:#fff;color:#000;font-weight:700;font-size:12.5px;cursor:pointer">Подключить</button>
      </div>
      <div id="vpsRelayStatus" style="font-size:11.5px;color:rgba(255,255,255,.55)">${cfg.url ? 'Настроен: ' + cfg.url : 'Не подключён (только этот ПК)'}</div>`;
    host.appendChild(card);
    card.querySelector('#vpsRelaySaveBtn')?.addEventListener('click', async () => {
      const u = card.querySelector('#vpsRelayUrlIn').value.trim();
      const s = card.querySelector('#vpsRelaySecIn').value.trim();
      if(u&&!validRelay(u,s)){card.querySelector('#vpsRelayStatus').textContent='Проверь адрес HTTPS и ключ ПК';return}
      if(!u)saveVpsRelayCfg('','');
      const st = card.querySelector('#vpsRelayStatus');
      if (!u) { st.textContent = 'Отключён (только этот ПК)'; return; }
      st.textContent = 'Проверяю связь с VPS…';
      try {
        const r=await fetch(u.replace(/\/+$/,'')+'/health',{headers:{Authorization:'Bearer '+s},signal:AbortSignal.timeout(8000),redirect:'error'});
        const j = await r.json();
        if(!j.ok||j.role!=='pc')throw Error('Нужен ключ ПК');
        saveVpsRelayCfg(u,s);st.textContent='Сервер подключён';
        st.style.color = j.ok ? '#4ade80' : '#f87171';
        syncWithLanRelay();
      } catch (e) {
        st.textContent = 'Нет ответа от VPS: ' + e.message;
        st.style.color = '#f87171';
      }
    });
  }

  function startLanSyncLoop() {
    if (_lanSyncTimer || typeof setInterval !== 'function') return;
    setTimeout(syncWithLanRelay, 600);
    setTimeout(injectVpsSettingsCard, 1200);
    _lanSyncTimer = setInterval(syncWithLanRelay, 10000);
    setInterval(pollPhoneChatBridge, 650);
    setInterval(pollVpsCloudBridge, 2500);
  }

  function init() {
    loadUserProfile();
    loadPersonalPrefs();
    ensureOverlaysExist();
    wirePersonalProviderBar();
    startLanSyncLoop();
    renderFooterChip();

    const chip = document.getElementById('googleChipBtn');
    if (chip && !chip.dataset.v7Switcher) {
      chip.dataset.v7Switcher = '1';
      chip.addEventListener('click', e => {
        e.preventDefault();
        e.stopImmediatePropagation();
        toggleSwitcher();
      }, true);
    }

    const navToolsBtn = document.getElementById('navToolsStudioBtn');
    if (navToolsBtn && !navToolsBtn.dataset.v7Bound) {
      navToolsBtn.dataset.v7Bound = '1';
      navToolsBtn.addEventListener('click', () => window.PrismToolsStudio?.open?.('design'));
    }

    document.addEventListener('click', e => {
      if (!v7State.switcherOpen) return;
      const pop = document.getElementById('accountSwitcherPop');
      const chipEl = document.getElementById('googleChipBtn');
      if (pop && !pop.contains(e.target) && chipEl && !chipEl.contains(e.target)) {
        closeSwitcher();
      }
    });

    if (window.IS_TAURI && window.__TAURI__?.event?.listen) {
      window.__TAURI__.event.listen('prism-account-switch', ev => {
        if (ev?.payload) showAccountSwitchBanner(ev.payload);
      }).catch(() => {});
    }

    if (typeof window.addEventListener === 'function') window.addEventListener('splash:complete', () => renderFooterChip());
    setTimeout(refreshAll, 500);
  }

  window.PrismV7 = {
    state: v7State,
    refreshAll,
    openHub,
    closeHub,
    openSwitcher,
    closeSwitcher,
    pickPersonalEconomicalModel,
    getPersonalProvider: () => v7State.personalProvider,
    isPersonalReasoningOn: () => Boolean(v7State.personalReasoning),
    getActiveAccountForProvider,
    getGlobalActiveAccount,
    getWorkingProviders,
    getWorkingAccounts,
    verifyAllConnections,
    getBrandSvg,
    getUserProfile: () => Object.assign({}, v7State.userProfile),
    saveUserProfile,
    fetchMemoryAddendum,
    fetchServiceToolsPrompt,
    consolidateTurnAsync,
    showTaskDoneToast,
    showAccountSwitchBanner,
    renderFooterChip,
    renderPersonalProviderBar
  };

  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', init);
  } else {
    init();
  }
})();


  // Custom proxy models & Claude Fable 5.2 / Mythos 5.2 presets (v8.0.3)
  (function initPrismCustomModels() {
    const K = 'prism_custom_models_v1';
    function loadCM() { try { return JSON.parse(localStorage.getItem(K) || '[]'); } catch { return []; } }
    function saveCM(arr) { try { localStorage.setItem(K, JSON.stringify(arr)); } catch {} }
    window.PrismCustomModels = {
      list: loadCM,
      add(provider, modelId, label) {
        const id = String(modelId || '').trim();
        if (!id) return;
        const prov = provider === 'openai_compatible' ? 'openai' : (provider || 'openai');
        const fam = prov === 'anthropic' ? 'claude' : (prov === 'gemini' ? 'gemini' : 'openai');
        const arr = loadCM().filter(x => x.id !== id);
        arr.push({
          id, api: id, name: label || id, provider: prov, family: fam,
          engine: 'api', supports_effort: true, custom: true
        });
        saveCM(arr);
        injectIntoModels();
      }
    };
    const BUILTIN_EXTRAS = [
      { id: 'claude-fable-5-2', api: 'claude-fable-5-2', name: 'Claude Fable 5.2', provider: 'anthropic', family: 'claude', engine: 'api', supports_effort: true },
      { id: 'claude-mythos-5-2', api: 'claude-mythos-5-2', name: 'Claude Mythos 5.2', provider: 'anthropic', family: 'claude', engine: 'api', supports_effort: true }
    ];
    function injectIntoModels() {
      const target = window.__prismLiveModels || window.MODELS || null;
      if (!Array.isArray(target)) return;
      const all = [...BUILTIN_EXTRAS, ...loadCM()];
      for (const m of all) {
        if (!target.some(x => x && (x.id === m.id || x.api === m.api))) {
          target.push(m);
        }
      }
      try { window.renderModelTrigger?.(); } catch {}
    }
    if (typeof setInterval === 'function') setInterval(injectIntoModels, 2500);
    setTimeout(injectIntoModels, 600);
  })();
