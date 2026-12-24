/* === PRISM BLACK v6.0.2 — TERMINAL MODE CONTROLLER === */
(() => {
  function ensureTerminalHeroBanner() {
    const vc = document.getElementById('view-chat');
    if (!vc || document.getElementById('termHeroBanner')) return;
    const banner = document.createElement('div');
    banner.id = 'termHeroBanner';
    banner.className = 'term-hero-banner';
    banner.setAttribute('data-no-i18n', '');
    banner.innerHTML = `
      <svg class="thb-icon" viewBox="0 0 12 10" xmlns="http://www.w3.org/2000/svg" aria-hidden="true">
        <rect x="2" y="0" width="8" height="6" fill="#f97316"/>
        <rect x="0" y="2" width="12" height="3" fill="#f97316"/>
        <rect x="3" y="2.5" width="1.3" height="1.5" fill="#0d1016"/>
        <rect x="7.7" y="2.5" width="1.3" height="1.5" fill="#0d1016"/>
        <rect x="2" y="6" width="2" height="3" fill="#f97316"/>
        <rect x="8" y="6" width="2" height="3" fill="#f97316"/>
      </svg>
      <div>
        <div class="thb-title">Prism Black <span class="thb-ver">v6.0.2</span></div>
        <div id="termModelMeta" class="thb-meta">Prism Model · 1M context</div>
        <div id="termCwdMeta" class="thb-cwd">~/PrismProjects</div>
      </div>`;
    vc.insertBefore(banner, vc.firstChild);
  }

  function syncTerminalChrome() {
    ensureTerminalHeroBanner();
    const isTerm = document.documentElement.getAttribute('data-visual-theme') === 'terminal';
    if (isTerm && !window.__prismTermSidebarInit) {
      window.__prismTermSidebarInit = true;
      document.getElementById('sidebar')?.classList.add('collapsed');
    } else if (!isTerm) {
      window.__prismTermSidebarInit = false;
    }
    const modLbl = document.getElementById('modelNameLbl')?.textContent?.trim() || 'Prism Model';
    const metaEl = document.getElementById('termModelMeta');
    if (metaEl) metaEl.textContent = `${modLbl} · 1M context`;
    const langEl = document.getElementById('termStatusLang');
    if (langEl) langEl.textContent = modLbl;
    const cwdEl = document.getElementById('termCwdMeta');
    if (cwdEl && typeof state !== 'undefined') {
      cwdEl.textContent = state?.nativeFolder?.path || state?.nativeFolder?.name || '~/PrismProjects';
    }
  }
  window.__prismSyncTerminalChrome = syncTerminalChrome;

  document.getElementById('termPluginsQuickBtn')?.addEventListener('click', () => window.PrismPlugins?.open?.('catalog'));
  document.getElementById('termSettingsBtn')?.addEventListener('click', () => document.getElementById('openSettingsBtn')?.click());
  document.getElementById('termToMonolithBtn')?.addEventListener('click', (e) => { window.applyPrismVisualTheme?.('monolith', e); syncTerminalChrome(); });
  document.getElementById('termNewChatBtn')?.addEventListener('click', () => document.getElementById('navNewDialog')?.click());
  document.getElementById('termModelBtn')?.addEventListener('click', (e) => { e.stopPropagation(); document.getElementById('modelBtn')?.click(); });

  document.querySelectorAll('#termPanelTabs .tpt-act').forEach(b => {
    if (!b.id && b.textContent.trim() === '×') {
      b.addEventListener('click', (e) => { window.applyPrismVisualTheme?.('monolith', e); syncTerminalChrome(); });
    }
  });
  document.querySelectorAll('#termPanelTabs .tpt-tab').forEach(tab => {
    tab.addEventListener('click', () => {
      document.querySelectorAll('#termPanelTabs .tpt-tab').forEach(x => x.classList.toggle('active', x === tab));
      if (tab.dataset.ttab !== 'terminal' && typeof toast === 'function') toast(`${tab.textContent.trim()} — активен терминал`);
    });
  });

  document.querySelectorAll('#termActivityRail .tar-btn').forEach(btn => {
    btn.addEventListener('click', () => {
      const act = btn.dataset.tar;
      if (act === 'plugins') { window.PrismPlugins?.open?.('catalog'); return; }
      document.querySelectorAll('#termActivityRail .tar-btn').forEach(x => x.classList.toggle('active', x === btn));
      if (act === 'chats') { document.getElementById('toggleSidebarBtn')?.click(); }
      else if (act === 'search') { document.getElementById('composerInput')?.focus(); }
      else if (act === 'sandbox') { window.PrismCloudProjects?.open?.(); }
      else if (act === 'run') { if (typeof setView === 'function') setView('room'); }
    });
  });

  setTimeout(() => {
    try {
      if (typeof state !== 'undefined' && state?.s && state.s.visualTheme !== 'terminal') {
        if (state.s.glow === 0 || state.s.homeHorizon === false || state.s.motion === 'off') {
          window.applyPrismVisualTheme?.('monolith', null, { silent: false });
        }
      }
    } catch {}
    syncTerminalChrome();
  }, 250);
  setInterval(syncTerminalChrome, 2500);
})();
