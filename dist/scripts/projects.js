/* === PRISM FAST LIGHTWEIGHT MODELS + VIRTUAL CLOUD PROJECTS === */
(() => {
  window.PrismFastModel = {
    score(m) {
      if (!m) return -9999;
      const s = String((m.api || m.id || '') + ' ' + (m.name || '')).toLowerCase();
      if (/\b(tts|whisper|transcribe|realtime|embedding|dall-e|sora|image|audio|search-preview)\b/.test(s)) return -9999;
      let sc = 0;
      if (/\b(instant|nano|flash-lite|flash|haiku)\b/.test(s)) sc += 145;
      else if (/\bmini\b/.test(s) && !/\bo[13]-mini\b/.test(s)) sc += 120;
      else if (/\b(fast|spark|lite)\b/.test(s)) sc += 95;
      else if (/\b(gpt-4\.1|gpt-4o|gemini-2\.5-flash|gemini-2\.0-flash)\b/.test(s) && !/\bpro\b/.test(s)) sc += 80;
      if (m.supports_effort === false) sc += 40;
      if (/\b(astra|pro|opus|ultra|max|o1|o3|deep-research|thinking)\b/.test(s)) sc -= 95;
      return sc;
    },
    pick(models) {
      const list = (Array.isArray(models) ? models : []).filter(m => m && this.score(m) > -9000);
      if (!list.length) return null;
      return [...list].sort((a, b) => this.score(b) - this.score(a))[0];
    }
  };

  const LS_PROJECTS = 'prism_cloud_projects_v1';
  const LS_ACTIVE = 'prism_cloud_project_active_v1';
  const COLORS = ['#38bdf8', '#34d399', '#a78bfa', '#fbbf24', '#fb7185'];
  let projects = [];
  let activeId = null;
  let selectedId = null;

  function load() {
    try { projects = JSON.parse(localStorage.getItem(LS_PROJECTS) || '[]'); if (!Array.isArray(projects)) projects = []; } catch { projects = []; }
    try { activeId = localStorage.getItem(LS_ACTIVE) || null; } catch { activeId = null; }
    if (activeId && !projects.some(p => p.id === activeId)) activeId = null;
  }
  function save() {
    try {
      localStorage.setItem(LS_PROJECTS, JSON.stringify(projects));
    } catch (e) {
      if (typeof toast === 'function') toast('Память проектов переполнена — удали лишние файлы');
    }
    try { if (activeId) localStorage.setItem(LS_ACTIVE, activeId); else localStorage.removeItem(LS_ACTIVE); } catch {}
    syncBannerAndNav();
  }
  function getActive() {
    return projects.find(p => p.id === activeId) || null;
  }
  function syncBannerAndNav() {
    const cnt = document.getElementById('navCloudProjectsCount');
    if (cnt) cnt.textContent = projects.length ? String(projects.length) : '';
    const p = getActive();
    const banner = document.getElementById('cloudProjectBanner');
    if (!banner) return;
    if (!p) { banner.hidden = true; return; }
    banner.hidden = false;
    const dot = document.getElementById('cpAbDot');
    const name = document.getElementById('cpAbName');
    const meta = document.getElementById('cpAbMeta');
    if (dot) dot.style.background = p.color || '#38bdf8';
    if (name) name.textContent = p.name || 'Проект';
    const fCnt = Array.isArray(p.files) ? p.files.length : 0;
    const hasInst = Boolean(String(p.instructions || '').trim());
    if (meta) meta.textContent = [hasInst ? 'инструкции' : '', fCnt ? `${fCnt} файл.` : ''].filter(Boolean).join(' · ') || 'без локальной папки';
  }
  function escHtml(s) {
    return String(s || '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }
  function renderModal() {
    const listEl = document.getElementById('cpListContainer');
    const detailEl = document.getElementById('cpDetailPane');
    if (!listEl || !detailEl) return;
    if (!selectedId && projects.length) selectedId = activeId || projects[0].id;
    if (selectedId && !projects.some(p => p.id === selectedId)) selectedId = projects[0]?.id || null;

    listEl.innerHTML = projects.length
      ? projects.map(p => `<button type="button" class="cp-proj-item${p.id === selectedId ? ' selected' : ''}" data-cpid="${escHtml(p.id)}">
          <span class="cp-proj-item-l">
            <svg viewBox="0 0 24 24" width="15" height="15" style="flex-shrink:0"><path fill="${escHtml(p.color || '#38bdf8')}" d="M3 6.5A2.5 2.5 0 0 1 5.5 4h4.1c.7 0 1.36.32 1.8.86L12.6 6.4c.19.24.48.38.79.38h5.11A2.5 2.5 0 0 1 21 9.28v8.22A2.5 2.5 0 0 1 18.5 20h-13A2.5 2.5 0 0 1 3 17.5v-11Z"/></svg>
            <span class="cp-proj-item-n">${escHtml(p.name || 'Без названия')}</span>
          </span>
          ${p.id === activeId ? '<span class="cp-proj-active-tag">активен</span>' : ''}
        </button>`).join('')
      : '<div style="font-size:12px;color:rgba(255,255,255,.4);padding:10px 4px">Пока нет проектов</div>';

    listEl.querySelectorAll('.cp-proj-item').forEach(btn => {
      btn.addEventListener('click', () => { selectedId = btn.dataset.cpid; renderModal(); });
    });

    const cur = projects.find(p => p.id === selectedId);
    if (!cur) {
      detailEl.innerHTML = '<div class="cp-empty">Нажми <b>«+ Новый проект»</b>, чтобы создать проект с инструкциями и файлами — локальная папка на ПК не нужна.</div>';
      return;
    }
    const filesHtml = (cur.files || []).length
      ? cur.files.map((f, idx) => `<span class="cp-file-chip"><span>${escHtml(f.name)}</span><button type="button" data-rmf="${idx}" aria-label="Удалить файл">×</button></span>`).join('')
      : '<span style="font-size:12px;color:rgba(255,255,255,.42)">Файлы не прикреплены (можно добавить заметки, код, ТЗ, JSON)</span>';

    detailEl.innerHTML = `
      <div>
        <label class="cp-field-lbl">Название проекта</label>
        <input id="cpNameInp" class="cp-input" type="text" value="${escHtml(cur.name)}" placeholder="Например: Учёба, Стартап, Сценарии…">
      </div>
      <div>
        <label class="cp-field-lbl">Цвет папки</label>
        <div class="cp-colors">
          ${COLORS.map(c => `<button type="button" class="cp-color-dot${(cur.color || '#38bdf8') === c ? ' active' : ''}" data-cpcol="${c}" style="background:${c}" aria-label="${c}"></button>`).join('')}
        </div>
      </div>
      <div>
        <label class="cp-field-lbl">Инструкции проекта (автоматически применяются ко всем чатам в проекте)</label>
        <textarea id="cpInstInp" class="cp-textarea" rows="5" placeholder="Опиши стиль ответов, роль, правила или контекст проекта…">${escHtml(cur.instructions || '')}</textarea>
      </div>
      <div class="cp-files-box">
        <div class="cp-files-head">
          <span class="cp-field-lbl" style="margin:0">Файлы проекта (${(cur.files || []).length})</span>
          <button type="button" id="cpAddFilesBtn" class="cp-ab-btn">+ Добавить файлы</button>
          <input type="file" id="cpFileInp" multiple hidden accept=".txt,.md,.json,.js,.ts,.tsx,.jsx,.py,.rs,.html,.css,.csv,.xml,.yaml,.yml,.sql,.sh">
        </div>
        <div class="cp-files-list">${filesHtml}</div>
      </div>
      <div class="cp-m-foot">
        <button type="button" id="cpDelBtn" class="cp-btn danger">Удалить</button>
        <div style="display:flex;gap:8px">
          <button type="button" id="cpSaveBtn" class="cp-btn">Сохранить</button>
          <button type="button" id="cpActivateBtn" class="cp-btn primary">${cur.id === activeId ? 'Открыть чат проекта' : 'Активировать проект'}</button>
        </div>
      </div>
    `;

    const persistFields = () => {
      const n = document.getElementById('cpNameInp')?.value.trim();
      const inst = document.getElementById('cpInstInp')?.value || '';
      if (n) cur.name = n;
      cur.instructions = inst;
      save();
    };
    detailEl.querySelectorAll('.cp-color-dot').forEach(b => {
      b.addEventListener('click', () => { cur.color = b.dataset.cpcol; persistFields(); renderModal(); });
    });
    detailEl.querySelector('#cpAddFilesBtn')?.addEventListener('click', () => detailEl.querySelector('#cpFileInp')?.click());
    detailEl.querySelector('#cpFileInp')?.addEventListener('change', async (ev) => {
      const files = Array.from(ev.target.files || []);
      if (!Array.isArray(cur.files)) cur.files = [];
      for (const f of files.slice(0, 12)) {
        try {
          const txt = await f.text();
          cur.files.push({ name: f.name, content: txt.slice(0, 18000) });
        } catch {}
      }
      persistFields();
      renderModal();
    });
    detailEl.querySelectorAll('[data-rmf]').forEach(b => {
      b.addEventListener('click', () => {
        const idx = Number(b.dataset.rmf);
        if (Array.isArray(cur.files)) cur.files.splice(idx, 1);
        persistFields();
        renderModal();
      });
    });
    detailEl.querySelector('#cpSaveBtn')?.addEventListener('click', () => {
      persistFields();
      renderModal();
      if (typeof toast === 'function') toast('Проект сохранён');
    });
    detailEl.querySelector('#cpActivateBtn')?.addEventListener('click', () => {
      persistFields();
      activeId = cur.id;
      save();
      closeModal();
      if (typeof toast === 'function') toast(`Активный проект: ${cur.name}`);
    });
    detailEl.querySelector('#cpDelBtn')?.addEventListener('click', () => {
      projects = projects.filter(p => p.id !== cur.id);
      if (activeId === cur.id) activeId = null;
      selectedId = projects[0]?.id || null;
      save();
      renderModal();
    });
  }

  function openModal(idToSelect) {
    if (idToSelect) selectedId = idToSelect;
    renderModal();
    const m = document.getElementById('prismCloudProjectsModal');
    if (m) m.hidden = false;
  }
  function closeModal() {
    const m = document.getElementById('prismCloudProjectsModal');
    if (m) m.hidden = true;
  }

  load();
  document.getElementById('navCloudProjectsBtn')?.addEventListener('click', () => openModal(activeId));
  document.getElementById('cpCloseBtn')?.addEventListener('click', closeModal);
  document.getElementById('prismCloudProjectsModal')?.addEventListener('click', (e) => {
    if (e.target.id === 'prismCloudProjectsModal') closeModal();
  });
  document.getElementById('cpCreateBtn')?.addEventListener('click', () => {
    const p = {
      id: 'cp_' + Date.now().toString(36) + '_' + Math.random().toString(36).slice(2, 6),
      name: 'Новый проект',
      color: '#38bdf8',
      instructions: '',
      files: []
    };
    projects.unshift(p);
    selectedId = p.id;
    activeId = p.id;
    save();
    renderModal();
    document.getElementById('cpNameInp')?.focus();
  });
  document.getElementById('cpAbEditBtn')?.addEventListener('click', () => openModal(activeId));
  document.getElementById('cpAbExitBtn')?.addEventListener('click', () => { activeId = null; save(); });
  document.addEventListener('keydown', (e) => {
    if (e.key === 'Escape') {
      const m = document.getElementById('prismCloudProjectsModal');
      if (m && !m.hidden) closeModal();
      const pm = document.getElementById('prismPluginsModal');
      if (pm && !pm.hidden) pm.hidden = true;
    }
  });

  window.PrismCloudProjects = {
    open: openModal,
    getActive,
    list: () => projects.slice(),
    getSystemPromptAddendum() {
      const p = getActive();
      if (!p) return '';
      const chunks = [`[Активный проект: ${p.name}]`];
      if (String(p.instructions || '').trim()) {
        chunks.push(`Инструкции проекта:\n${String(p.instructions).trim()}`);
      }
      if (Array.isArray(p.files) && p.files.length) {
        const fTxt = p.files.map(f => `--- Файл: ${f.name} ---\n${String(f.content || '').slice(0, 6000)}`).join('\n\n');
        chunks.push(`Файлы проекта:\n${fTxt}`);
      }
      return '\n\n' + chunks.join('\n\n');
    }
  };
  syncBannerAndNav();
})();
