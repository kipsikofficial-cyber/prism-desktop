// Prism v9.2.0 — 3 Architectural Themes (Liquid | Минимал | Терминал) + System/Manual Light & Dark Tone
(function () {
  const THEME_KEY = 'prism_theme_v9';
  const TONE_KEY = 'prism_tone_v9';
  const VALID_THEMES = new Set(['liquid', 'minimal', 'terminal']);

  function sysTone() {
    return window.matchMedia?.('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  function getTheme() {
    try { const t = localStorage.getItem(THEME_KEY); if (t && VALID_THEMES.has(t)) return t; } catch {}
    return 'liquid';
  }
  function getTonePref() {
    try { const p = localStorage.getItem(TONE_KEY); if (p === 'light' || p === 'dark' || p === 'auto') return p; } catch {}
    return 'auto';
  }
  function applyAll() {
    const theme = getTheme();
    const pref = getTonePref();
    const effectiveTone = theme === 'terminal' ? 'dark' : (pref === 'auto' ? sysTone() : pref);
    document.documentElement.dataset.prismTheme = theme;
    document.documentElement.dataset.prismTone = effectiveTone;
    document.documentElement.dataset.resolvedTheme = effectiveTone;
    document.documentElement.dataset.theme = effectiveTone;
    window.dispatchEvent(new CustomEvent('prism:appearance', { detail: { theme, pref, effectiveTone } }));
    document.querySelectorAll('.p9-theme-btn').forEach(b => b.classList.toggle('active', b.dataset.theme === theme));
    const toneBtn = document.getElementById('p9ToneBtn');
    if (toneBtn) {
      toneBtn.textContent = pref === 'auto' ? `Авто (${effectiveTone === 'light' ? 'Светлая' : 'Тёмная'})` : (pref === 'light' ? 'Светлая' : 'Тёмная');
    }
    const toneRow = document.getElementById('p9ToneRow');
    if (toneRow) toneRow.style.display = theme === 'terminal' ? 'none' : 'flex';
  }

  function mountSwitcher() {
    applyAll();
    const footer = document.querySelector('.sidebar-footer');
    if (!footer || document.getElementById('p9ThemeWrap')) return;
    const wrap = document.createElement('div');
    wrap.id = 'p9ThemeWrap';
    wrap.className = 'p9-theme-wrap';
    wrap.innerHTML = `
      <div class="p9-theme-bar">
        <button type="button" class="p9-theme-btn" data-theme="liquid">Liquid</button>
        <button type="button" class="p9-theme-btn" data-theme="minimal">Минимал</button>
        <button type="button" class="p9-theme-btn" data-theme="terminal">Терминал</button>
      </div>
      <div id="p9ToneRow" class="p9-tone-row">
        <span>Оформление</span>
        <button type="button" id="p9ToneBtn" class="p9-tone-btn">Авто</button>
      </div>`;
    wrap.addEventListener('click', (e) => {
      const tb = e.target.closest('.p9-theme-btn');
      if (tb) { try { localStorage.setItem(THEME_KEY, tb.dataset.theme); } catch {} applyAll(); return; }
      if (e.target.closest('#p9ToneBtn')) {
        const cur = getTonePref();
        const next = cur === 'auto' ? 'dark' : (cur === 'dark' ? 'light' : 'auto');
        try { localStorage.setItem(TONE_KEY, next); } catch {}
        applyAll();
      }
    });
    footer.parentNode.insertBefore(wrap, footer);
    applyAll();
  }

  window.matchMedia?.('(prefers-color-scheme: light)').addEventListener?.('change', applyAll);
  document.addEventListener('click', (e) => {
    if (e.target?.closest?.('#toggleStatsBtn')) {
      document.getElementById('telemetryCard')?.classList.toggle('p9-force-show');
    }
  }, true);

  applyAll();
  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', mountSwitcher);
  else mountSwitcher();
  window.PrismTheme = {
    set: (t) => { try { localStorage.setItem(THEME_KEY, t); } catch {} applyAll(); },
    get: getTheme,
    setTone: (p) => { try { localStorage.setItem(TONE_KEY, p); } catch {} applyAll(); },
    getTone: getTonePref,
    apply: applyAll
  };
})();
