// Prism v9.2.1 — PrismDive Settings Modal (Clean Provider + Model Selectors)
(function () {
  const tauriInvoke = () => window.__TAURI__?.core?.invoke || window.__TAURI_INTERNALS__?.invoke;
  const esc = (s) => String(s || '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));

  const PROV_LIST = [
    { id: 'auto', label: 'Автовыбор (быстрый)' },
    { id: 'gemini', label: 'Google Gemini' },
    { id: 'openai', label: 'OpenAI / ChatGPT' },
    { id: 'anthropic', label: 'Anthropic Claude' },
    { id: 'openai_compatible', label: 'Свой API / Прокси' },
  ];

  function collectAllModels() {
    const raw = (typeof window.getAvailableModels === 'function' ? window.getAvailableModels() : null)
      || (Array.isArray(window.__prismLiveModels) ? window.__prismLiveModels : []);
    const out = [];
    const seen = new Set();
    for (const m of raw) {
      if (!m || m.unavailable) continue;
      const id = String(m.id || m.model || '').trim();
      const prov = String(m.provider || 'openai').trim().toLowerCase();
      if (!id || seen.has(prov + ':' + id)) continue;
      seen.add(prov + ':' + id);
      out.push({ provider: prov, id, label: m.name || id });
    }
    return out;
  }

  function renderModelOptions(selEl, provider, currentModel) {
    if (!selEl) return;
    const all = collectAllModels();
    const list = provider === 'auto' ? all : all.filter(m => m.provider === provider);
    const opts = [`<option value="">Авто (по провайдеру)</option>`];
    for (const m of list) {
      const sel = m.id === currentModel ? ' selected' : '';
      opts.push(`<option value="${esc(m.id)}"${sel}>${esc(m.label)}${provider === 'auto' ? ' · ' + esc(m.provider) : ''}</option>`);
    }
    if (currentModel && !list.some(m => m.id === currentModel)) {
      opts.push(`<option value="${esc(currentModel)}" selected>${esc(currentModel)}</option>`);
    }
    selEl.innerHTML = opts.join('');
  }

  async function launchStandalone() {
    const inv = tauriInvoke();
    if (typeof inv !== 'function') return window.toast?.('PrismDive доступен в настольном Prism');
    try {
      const r = await inv('skydive_launch_app');
      if (r?.launched) window.toast?.('PrismDive запущен (Control + Space · Esc × 2 стоп)');
    } catch (e) {
      window.toast?.(e?.message || String(e));
    }
  }

  async function openSkyDiveSettings() {
    const inv = tauriInvoke();
    let cfg = { provider: 'auto', model: '', voice_lang: 'ru-RU', cursor_speed: 'fast' };
    let st = {};
    if (typeof inv === 'function') {
      try {
        st = await inv('skydive_status') || {};
        if (st.settings) cfg = { ...cfg, ...st.settings };
      } catch {}
    }

    let modal = document.getElementById('skydiveModal');
    if (!modal) {
      modal = document.createElement('div');
      modal.id = 'skydiveModal';
      modal.className = 'sd-backdrop';
      modal.addEventListener('click', (e) => { if (e.target === modal) modal.hidden = true; });
      document.body.appendChild(modal);
    }
    modal.hidden = false;
    const curProv = cfg.provider || 'auto';
    const hasMetrics = Number(st.total_ms || 0) > 0;
    const metricsHtml = hasMetrics
      ? `<div class="sd-metrics">Последний запуск: <b>${st.first_action_ms || 0} мс</b> до 1-го действия · всего <b>${st.total_ms} мс</b> (кадр ${st.last_capture_ms || 0} мс, ИИ ${st.last_ai_ms || 0} мс)</div>`
      : `<div class="sd-metrics">Замеры задержки появятся после первого запуска PrismDive.</div>`;

    modal.innerHTML = `
      <div class="sd-panel" role="dialog" aria-label="Настройки PrismDive">
        <div class="sd-top">
          <div class="sd-brand">
            <div class="sd-brand-ico">
              <svg width="20" height="20" viewBox="0 0 24 24" fill="none"><path d="M5 3.5L19 11.8L12.5 13.6L9.4 20L5 3.5Z" fill="#fff" stroke="#60a5fa" stroke-width="1.4" stroke-linejoin="round"/></svg>
            </div>
            <div>
              <div class="sd-h1">PrismDive</div>
              <div class="sd-h2">Control + Space · Esc × 2 для стопа</div>
            </div>
          </div>
          <button type="button" class="sd-close-x" id="sdCloseBtn" aria-label="Закрыть">×</button>
        </div>

        <div class="sd-row-2">
          <div class="sd-field">
            <label class="sd-label">Провайдер</label>
            <select id="sdCfgProv" class="sd-select-clean">
              ${PROV_LIST.map(p => `<option value="${p.id}"${p.id === curProv ? ' selected' : ''}>${p.label}</option>`).join('')}
            </select>
          </div>
          <div class="sd-field">
            <label class="sd-label">Модель</label>
            <select id="sdCfgModel" class="sd-select-clean"></select>
          </div>
        </div>

        <div class="sd-row-2">
          <div class="sd-field">
            <label class="sd-label">Язык речи</label>
            <select id="sdCfgLang" class="sd-select-clean">
              <option value="ru-RU"${cfg.voice_lang === 'ru-RU' ? ' selected' : ''}>Русский</option>
              <option value="en-US"${cfg.voice_lang === 'en-US' ? ' selected' : ''}>English</option>
            </select>
          </div>
          <div class="sd-field">
            <label class="sd-label">Скорость курсора</label>
            <select id="sdCfgSpeed" class="sd-select-clean">
              <option value="slow"${cfg.cursor_speed === 'slow' ? ' selected' : ''}>Плавная</option>
              <option value="normal"${cfg.cursor_speed === 'normal' ? ' selected' : ''}>Обычная</option>
              <option value="fast"${cfg.cursor_speed === 'fast' ? ' selected' : ''}>Быстрая</option>
            </select>
          </div>
        </div>

        ${metricsHtml}
        <div class="sd-actions">
          <button type="button" class="sd-btn-primary" id="sdLaunchAppBtn">Открыть PrismDive</button>
          <button type="button" class="sd-btn-sec" id="sdSaveCfgBtn">Сохранить</button>
        </div>
      </div>`;

    const provSel = document.getElementById('sdCfgProv');
    const modSel = document.getElementById('sdCfgModel');
    renderModelOptions(modSel, curProv, cfg.model || '');
    provSel.addEventListener('change', () => renderModelOptions(modSel, provSel.value, ''));

    document.getElementById('sdCloseBtn').onclick = () => { modal.hidden = true; };
    document.getElementById('sdLaunchAppBtn').onclick = async () => { await launchStandalone(); modal.hidden = true; };
    document.getElementById('sdSaveCfgBtn').onclick = async () => {
      const provider = provSel.value || 'auto';
      const model = modSel.value || '';
      const voice_lang = document.getElementById('sdCfgLang')?.value || 'ru-RU';
      const cursor_speed = document.getElementById('sdCfgSpeed')?.value || 'fast';
      if (typeof inv === 'function') {
        await inv('skydive_save_settings', { settings: { provider, model, voice_lang, cursor_speed } }).catch(() => {});
      }
      window.toast?.('Настройки PrismDive сохранены');
      modal.hidden = true;
    };
  }

  document.addEventListener('click', (e) => {
    if (e.target?.closest?.('#navSkyDiveBtn')) {
      e.preventDefault(); e.stopPropagation(); openSkyDiveSettings();
    }
  }, true);

  window.PrismSkyDive = { open: openSkyDiveSettings, launch: launchStandalone };
})();
