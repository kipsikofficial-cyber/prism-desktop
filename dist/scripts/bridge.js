(function(){
  const modal = document.getElementById('prismBridgeModal');
  const openBtn = document.getElementById('roomBridgeBtn');
  const dot = document.getElementById('roomBridgeDot');
  const closeBtn = document.getElementById('pbCloseBtn');
  const toggleBtn = document.getElementById('pbToggleBtn');
  const refreshBtn = document.getElementById('pbRefreshBtn');
  const regenBtn = document.getElementById('pbRegenBtn');
  const copyBtn = document.getElementById('pbCopyPairBtn');
  const urlEl = document.getElementById('pbUrlVal');
  const tokEl = document.getElementById('pbTokenVal');
  const pairEl = document.getElementById('pbPairVal');
  const pillEl = document.getElementById('pbStatusPill');
  const reqEl = document.getElementById('pbReqMeta');
  const qrWrap = document.getElementById('pbQrWrap');
  const qrBox = document.getElementById('pbQrBox');
  if (!modal || !openBtn) return;

  let lastState = { running: false, url: 'http://127.0.0.1:17890', token: '', pair_uri: '', requests_count: 0 };

  function renderBridge(st) {
    if (!st) return;
    lastState = st;
    urlEl.textContent = st.url || '—';
    tokEl.textContent = st.token || '—';
    pairEl.textContent = st.pair_uri || '—';
    reqEl.textContent = 'Запросов: ' + String(st.requests_count || 0);
    if (st.running) {
      pillEl.textContent = 'Активен';
      pillEl.style.color = '#6ee7b7';
      pillEl.style.borderColor = 'rgba(110,231,183,.35)';
      toggleBtn.textContent = 'Остановить мост';
      toggleBtn.className = 'pb-btn danger';
      if (dot) dot.style.background = '#34d399';
      if (qrWrap && qrBox && st.pair_uri && window.PrismQrCode?.toSvg) {
        qrBox.innerHTML = window.PrismQrCode.toSvg(st.pair_uri, 200);
        qrWrap.style.display = 'flex';
      }
    } else {
      pillEl.textContent = 'Выключен';
      pillEl.style.color = 'rgba(255,255,255,.65)';
      pillEl.style.borderColor = 'rgba(255,255,255,.14)';
      toggleBtn.textContent = 'Включить мост';
      toggleBtn.className = 'pb-btn primary';
      if (dot) dot.style.background = 'rgba(255,255,255,.32)';
      if (qrWrap) qrWrap.style.display = 'none';
    }
  }

  async function callBridge(cmd, payload) {
    if (typeof window.__TAURI__?.core?.invoke === 'function') {
      return await window.__TAURI__.core.invoke(cmd, payload || {});
    }
    return { ok: true, running: cmd === 'bridge_start', url: 'http://192.168.1.42:17890', token: 'PRISM-DEMO-8842', pair_uri: 'prism-bridge://192.168.1.42:17890?token=PRISM-DEMO-8842', requests_count: 0 };
  }

  async function refresh() {
    try { renderBridge(await callBridge('bridge_status')); } catch (_) {}
  }

  openBtn.addEventListener('click', () => {
    modal.classList.add('open');
    modal.setAttribute('aria-hidden', 'false');
    refresh();
  });
  closeBtn.addEventListener('click', () => {
    modal.classList.remove('open');
    modal.setAttribute('aria-hidden', 'true');
  });
  modal.addEventListener('click', (e) => {
    if (e.target === modal) closeBtn.click();
  });
  toggleBtn.addEventListener('click', async () => {
    try {
      const st = lastState.running
        ? await callBridge('bridge_stop')
        : await callBridge('bridge_start', { payload: { port: 17890 } });
      renderBridge(st);
    } catch (e) {
      if (typeof window.toast === 'function') window.toast(String(e));
    }
  });
  refreshBtn.addEventListener('click', refresh);
  regenBtn.addEventListener('click', async () => {
    try { renderBridge(await callBridge('bridge_regenerate_token')); } catch (_) {}
  });
  copyBtn.addEventListener('click', async () => {
    if (!lastState.pair_uri) return;
    try {
      await navigator.clipboard.writeText(lastState.pair_uri);
      copyBtn.textContent = 'Скопировано';
      setTimeout(() => { copyBtn.textContent = 'Копировать'; }, 1400);
    } catch (_) {}
  });
})();
