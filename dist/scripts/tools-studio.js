// Prism Black 7.5 — Monochrome Built-in Tools Studio (clear, intuitive, black & white)
(function () {
  'use strict';

  const state = {
    open: false,
    tab: 'design',
    gradC1: '#27272a',
    gradC2: '#09090b',
    gradAngle: 135,
    glassBlur: 18,
    glassAlpha: 0.12,
    contrastFg: '#ffffff',
    contrastBg: '#09090b',
    bezier: [0.22, 1.0, 0.36, 1.0],
    rotX: 14,
    rotY: -18,
    persp: 640
  };

  function notify(msg) {
    if (typeof window.toast === 'function') window.toast(msg);
  }

  function copyOut(text, label) {
    if (!text) return;
    if (navigator.clipboard && navigator.clipboard.writeText) {
      navigator.clipboard.writeText(text).then(() => notify(label || 'Скопировано')).catch(() => {});
    }
  }

  function sendToComposer(text) {
    const input = document.getElementById('composerInput');
    if (!input) return;
    const prev = input.value ? input.value + '\n\n' : '';
    input.value = prev + text;
    input.dispatchEvent(new Event('input', { bubbles: true }));
    close();
    input.focus();
    notify('Вставлено в поле ввода');
  }

  function hexToRgb(hex) {
    const clean = String(hex || '#000000').replace('#', '').trim();
    const full = clean.length === 3 ? clean.split('').map(c => c + c).join('') : clean.padEnd(6, '0').slice(0, 6);
    const num = parseInt(full, 16);
    return [(num >> 16) & 255, (num >> 8) & 255, num & 255];
  }

  function relLuminance([r, g, b]) {
    const lin = [r, g, b].map(v => {
      const s = v / 255;
      return s <= 0.03928 ? s / 12.92 : Math.pow((s + 0.055) / 1.055, 2.4);
    });
    return 0.2126 * lin[0] + 0.7152 * lin[1] + 0.0722 * lin[2];
  }

  function contrastRatio(fgHex, bgHex) {
    const l1 = relLuminance(hexToRgb(fgHex));
    const l2 = relLuminance(hexToRgb(bgHex));
    const hi = Math.max(l1, l2);
    const lo = Math.min(l1, l2);
    return (hi + 0.05) / (lo + 0.05);
  }

  function estimateTokens(text) {
    if (!text) return 0;
    const cyr = (text.match(/[а-яёА-ЯЁ]/g) || []).length;
    const rest = Math.max(0, text.length - cyr);
    return Math.max(1, Math.ceil(cyr / 2.25 + rest / 3.85));
  }

  function ensureModal() {
    if (document.getElementById('prismToolsModal')) return;
    const modal = document.createElement('div');
    modal.id = 'prismToolsModal';
    modal.className = 'prism-tools-backdrop';
    modal.hidden = true;
    modal.setAttribute('role', 'dialog');
    modal.setAttribute('aria-modal', 'true');
    modal.setAttribute('aria-label', 'Встроенные инструменты');
    modal.innerHTML = `
      <div class="prism-tools-card">
        <div class="pt-head">
          <div class="pt-head-left">
            <span class="pt-head-ico" aria-hidden="true">
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M14.7 6.3a1 1 0 0 0 0 1.4l1.6 1.6a1 1 0 0 0 1.4 0l3.77-3.77a6 6 0 0 1-7.94 7.94l-6.91 6.91a2.12 2.12 0 0 1-3-3l6.91-6.91a6 6 0 0 1 7.94-7.94l-3.76 3.76Z"/></svg>
            </span>
            <div>
              <div class="pt-title">Инструменты</div>
              <div class="pt-sub">Простые встроенные помощники для дизайна, текста, анимации и расчёта объёма запроса</div>
            </div>
          </div>
          <button type="button" id="ptCloseBtn" class="pp-close" aria-label="Закрыть">×</button>
        </div>
        <div class="pt-tabs" id="ptTabs" role="tablist">
          <button type="button" class="pt-tab active" data-ptab="design" role="tab">Цвета и стиль</button>
          <button type="button" class="pt-tab" data-ptab="coding" role="tab">Текст и данные</button>
          <button type="button" class="pt-tab" data-ptab="modeling" role="tab">Движение и 3D</button>
          <button type="button" class="pt-tab" data-ptab="optimization" role="tab">Длина и сжатие</button>
        </div>
        <div class="pt-body" id="ptBody"></div>
      </div>
    `;
    document.body.appendChild(modal);
    modal.addEventListener('click', e => {
      if (e.target === modal) close();
    });
    modal.querySelector('#ptCloseBtn')?.addEventListener('click', close);
    modal.querySelector('#ptTabs')?.addEventListener('click', e => {
      const btn = e.target.closest('.pt-tab');
      if (!btn) return;
      state.tab = btn.dataset.ptab;
      renderBody();
    });
  }

  function renderBody() {
    const body = document.getElementById('ptBody');
    const tabs = document.getElementById('ptTabs');
    if (!body) return;
    if (tabs) {
      tabs.querySelectorAll('.pt-tab').forEach(b => b.classList.toggle('active', b.dataset.ptab === state.tab));
    }
    if (state.tab === 'design') renderDesignTab(body);
    else if (state.tab === 'coding') renderCodingTab(body);
    else if (state.tab === 'modeling') renderModelingTab(body);
    else renderOptimizationTab(body);
  }

  function renderDesignTab(body) {
    body.innerHTML = `
      <div class="pt-grid">
        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Фон и стекло</div>
              <div class="pt-panel-hint">Подберите переход оттенков и размытие — готовый CSS-код можно сразу скопировать.</div>
            </div>
            <span class="pt-badge ok">Готово</span>
          </div>
          <div id="ptGradPreview" class="pt-preview-box">Пример поверхности</div>
          <div class="pt-row">
            <label class="pt-field"><span class="pt-label">Оттенок 1</span><input id="ptGradC1" type="color" class="pt-color" value="${state.gradC1}"></label>
            <label class="pt-field"><span class="pt-label">Оттенок 2</span><input id="ptGradC2" type="color" class="pt-color" value="${state.gradC2}"></label>
            <label class="pt-field"><span class="pt-label">Угол (<span id="ptAngleVal">${state.gradAngle}°</span>)</span><input id="ptGradAngle" type="range" min="0" max="360" value="${state.gradAngle}" class="pt-range"></label>
          </div>
          <div class="pt-row">
            <label class="pt-field"><span class="pt-label">Размытие (<span id="ptBlurVal">${state.glassBlur}px</span>)</span><input id="ptGlassBlur" type="range" min="0" max="40" value="${state.glassBlur}" class="pt-range"></label>
            <label class="pt-field"><span class="pt-label">Прозрачность (<span id="ptAlphaVal">${Math.round(state.glassAlpha * 100)}%</span>)</span><input id="ptGlassAlpha" type="range" min="4" max="50" value="${Math.round(state.glassAlpha * 100)}" class="pt-range"></label>
          </div>
          <div id="ptGradCss" class="pt-code-out"></div>
          <div class="pt-actions">
            <button type="button" id="ptCopyGrad" class="pt-btn primary">Копировать код</button>
            <button type="button" id="ptChatGrad" class="pt-btn">Отправить в чат</button>
          </div>
        </div>

        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Читаемость текста</div>
              <div class="pt-panel-hint">Проверьте, хорошо ли виден цвет текста на выбранном фоне.</div>
            </div>
            <span id="ptWcagBadge" class="pt-badge ok">—</span>
          </div>
          <div id="ptContrastPreview" class="pt-preview-box" style="flex-direction:column;gap:4px">
            <span>Заголовок страницы</span>
            <span style="font-size:11.5px;font-weight:400;opacity:0.9">Обычный текст · проверка удобства чтения</span>
          </div>
          <div class="pt-row">
            <label class="pt-field"><span class="pt-label">Цвет текста</span><input id="ptCfgFg" type="color" class="pt-color" value="${state.contrastFg}"></label>
            <label class="pt-field"><span class="pt-label">Цвет фона</span><input id="ptCfgBg" type="color" class="pt-color" value="${state.contrastBg}"></label>
            <div class="pt-field"><span class="pt-label">Контраст</span><strong id="ptRatioTxt" style="font-size:15px">—</strong></div>
          </div>
          <div id="ptWcagHint" class="pt-code-out"></div>
          <div class="pt-actions">
            <button type="button" id="ptSwapColors" class="pt-btn">Поменять местами</button>
            <button type="button" id="ptCopyTokens" class="pt-btn primary">Копировать цвета</button>
          </div>
        </div>
      </div>
    `;

    const updateDesign = () => {
      const css = `background: linear-gradient(${state.gradAngle}deg, ${state.gradC1}, ${state.gradC2});\nbackdrop-filter: blur(${state.glassBlur}px);\nbackground-color: rgba(255, 255, 255, ${state.glassAlpha.toFixed(2)});\nborder: 1px solid rgba(255, 255, 255, 0.14);`;
      const prev = body.querySelector('#ptGradPreview');
      if (prev) prev.style.background = `linear-gradient(${state.gradAngle}deg, ${state.gradC1}, ${state.gradC2})`;
      const out = body.querySelector('#ptGradCss');
      if (out) out.textContent = css;
      const aV = body.querySelector('#ptAngleVal'); if (aV) aV.textContent = `${state.gradAngle}°`;
      const bV = body.querySelector('#ptBlurVal'); if (bV) bV.textContent = `${state.glassBlur}px`;
      const alV = body.querySelector('#ptAlphaVal'); if (alV) alV.textContent = `${Math.round(state.glassAlpha * 100)}%`;

      const ratio = contrastRatio(state.contrastFg, state.contrastBg);
      const cp = body.querySelector('#ptContrastPreview');
      if (cp) { cp.style.color = state.contrastFg; cp.style.background = state.contrastBg; }
      const rt = body.querySelector('#ptRatioTxt');
      if (rt) rt.textContent = `${ratio.toFixed(2)}:1`;
      const badge = body.querySelector('#ptWcagBadge');
      const hint = body.querySelector('#ptWcagHint');
      if (badge && hint) {
        if (ratio >= 7) {
          badge.className = 'pt-badge ok'; badge.textContent = 'Идеально';
          hint.textContent = `Текст отлично читается в любом размере.\n--ink: ${state.contrastFg};\n--surface: ${state.contrastBg};`;
        } else if (ratio >= 4.5) {
          badge.className = 'pt-badge ok'; badge.textContent = 'Хорошо';
          hint.textContent = `Комфортный контраст для основного текста.\n--ink: ${state.contrastFg};\n--surface: ${state.contrastBg};`;
        } else if (ratio >= 3) {
          badge.className = 'pt-badge warn'; badge.textContent = 'Для заголовков';
          hint.textContent = `Подходит для крупных заголовков. Для мелкого текста лучше усилить контраст.`;
        } else {
          badge.className = 'pt-badge err'; badge.textContent = 'Слабо видно';
          hint.textContent = `Текст сливается с фоном — сделайте один из цветов светлее или темнее.`;
        }
      }
    };

    body.querySelector('#ptGradC1')?.addEventListener('input', e => { state.gradC1 = e.target.value; updateDesign(); });
    body.querySelector('#ptGradC2')?.addEventListener('input', e => { state.gradC2 = e.target.value; updateDesign(); });
    body.querySelector('#ptGradAngle')?.addEventListener('input', e => { state.gradAngle = Number(e.target.value); updateDesign(); });
    body.querySelector('#ptGlassBlur')?.addEventListener('input', e => { state.glassBlur = Number(e.target.value); updateDesign(); });
    body.querySelector('#ptGlassAlpha')?.addEventListener('input', e => { state.glassAlpha = Number(e.target.value) / 100; updateDesign(); });
    body.querySelector('#ptCfgFg')?.addEventListener('input', e => { state.contrastFg = e.target.value; updateDesign(); });
    body.querySelector('#ptCfgBg')?.addEventListener('input', e => { state.contrastBg = e.target.value; updateDesign(); });
    body.querySelector('#ptSwapColors')?.addEventListener('click', () => {
      const tmp = state.contrastFg; state.contrastFg = state.contrastBg; state.contrastBg = tmp;
      body.querySelector('#ptCfgFg').value = state.contrastFg;
      body.querySelector('#ptCfgBg').value = state.contrastBg;
      updateDesign();
    });
    body.querySelector('#ptCopyGrad')?.addEventListener('click', () => copyOut(body.querySelector('#ptGradCss')?.textContent, 'Стиль скопирован'));
    body.querySelector('#ptChatGrad')?.addEventListener('click', () => sendToComposer('Используй этот стиль для оформления:\n```css\n' + (body.querySelector('#ptGradCss')?.textContent || '') + '\n```'));
    body.querySelector('#ptCopyTokens')?.addEventListener('click', () => copyOut(`--ink: ${state.contrastFg};\n--surface: ${state.contrastBg};`, 'Цвета скопированы'));
    updateDesign();
  }

  function renderCodingTab(body) {
    body.innerHTML = `
      <div class="pt-grid">
        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Аккуратный JSON</div>
              <div class="pt-panel-hint">Расставит отступы и сразу покажет, если в данных есть опечатка.</div>
            </div>
            <span id="ptJsonBadge" class="pt-badge">Готов</span>
          </div>
          <textarea id="ptJsonIn" class="pt-textarea" placeholder='{"name":"Prism","clean":true}'></textarea>
          <div class="pt-actions">
            <button type="button" id="ptJsonFmt" class="pt-btn primary">Выровнять</button>
            <button type="button" id="ptJsonMin" class="pt-btn">В одну строку</button>
            <button type="button" id="ptJsonCopy" class="pt-btn">Копировать</button>
          </div>
        </div>

        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Поиск по шаблону (RegExp)</div>
              <div class="pt-panel-hint">Проверьте, какие слова или числа найдёт шаблон в тексте.</div>
            </div>
            <span id="ptRxBadge" class="pt-badge">0 совп.</span>
          </div>
          <div class="pt-row">
            <input id="ptRxPat" class="pt-input" style="flex:3" placeholder="Шаблон поиска" value="\\b[A-Z][a-z]+\\b">
            <input id="ptRxFlags" class="pt-input" style="flex:0 0 60px" value="g" placeholder="g">
          </div>
          <textarea id="ptRxText" class="pt-textarea" style="min-height:68px" placeholder="Текст для проверки…">Prism Studio works with ChatGPT, Claude and Gemini.</textarea>
          <div id="ptRxOut" class="pt-code-out"></div>
        </div>

        <div class="pt-panel full">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Кодировка текста, ссылок и токенов</div>
              <div class="pt-panel-hint">Быстрая расшифровка Base64, URL-ссылок и JWT-токенов прямо на вашем устройстве.</div>
            </div>
            <span class="pt-badge">Локально</span>
          </div>
          <div class="pt-row">
            <input id="ptEncIn" class="pt-input" placeholder="Вставьте текст, ссылку, Base64 или JWT-токен…">
          </div>
          <div class="pt-actions">
            <button type="button" id="ptB64Enc" class="pt-btn">В Base64</button>
            <button type="button" id="ptB64Dec" class="pt-btn">Из Base64</button>
            <button type="button" id="ptJwtDec" class="pt-btn primary">Разобрать JWT</button>
            <button type="button" id="ptUrlEnc" class="pt-btn">Ссылка URL</button>
            <button type="button" id="ptEncCopy" class="pt-btn">Копировать</button>
          </div>
          <div id="ptEncOut" class="pt-code-out">Результат появится здесь…</div>
        </div>
      </div>
    `;

    const jsonIn = body.querySelector('#ptJsonIn');
    const jsonBadge = body.querySelector('#ptJsonBadge');
    const fmtJson = (indent) => {
      try {
        const obj = JSON.parse(jsonIn.value);
        jsonIn.value = JSON.stringify(obj, null, indent);
        jsonBadge.className = 'pt-badge ok';
        jsonBadge.textContent = 'Без ошибок';
      } catch (err) {
        jsonBadge.className = 'pt-badge err';
        jsonBadge.textContent = 'Есть ошибка';
        notify('Ошибка в JSON: ' + err.message);
      }
    };
    body.querySelector('#ptJsonFmt')?.addEventListener('click', () => fmtJson(2));
    body.querySelector('#ptJsonMin')?.addEventListener('click', () => fmtJson(0));
    body.querySelector('#ptJsonCopy')?.addEventListener('click', () => copyOut(jsonIn.value, 'JSON скопирован'));

    const runRegex = () => {
      const pat = body.querySelector('#ptRxPat').value;
      const flags = body.querySelector('#ptRxFlags').value;
      const txt = body.querySelector('#ptRxText').value;
      const out = body.querySelector('#ptRxOut');
      const badge = body.querySelector('#ptRxBadge');
      try {
        const re = new RegExp(pat, flags || 'g');
        const matches = [...txt.matchAll(flags.includes('g') ? re : new RegExp(pat, flags + 'g'))].map(m => m[0]);
        badge.className = matches.length ? 'pt-badge ok' : 'pt-badge';
        badge.textContent = `${matches.length} совп.`;
        out.textContent = matches.length ? matches.join('  ·  ') : 'Совпадений нет';
      } catch (e) {
        badge.className = 'pt-badge err';
        badge.textContent = 'Ошибка';
        out.textContent = e.message;
      }
    };
    body.querySelector('#ptRxPat')?.addEventListener('input', runRegex);
    body.querySelector('#ptRxFlags')?.addEventListener('input', runRegex);
    body.querySelector('#ptRxText')?.addEventListener('input', runRegex);
    runRegex();

    const encIn = body.querySelector('#ptEncIn');
    const encOut = body.querySelector('#ptEncOut');
    body.querySelector('#ptB64Enc')?.addEventListener('click', () => {
      try { encOut.textContent = btoa(unescape(encodeURIComponent(encIn.value))); } catch (e) { encOut.textContent = e.message; }
    });
    body.querySelector('#ptB64Dec')?.addEventListener('click', () => {
      try { encOut.textContent = decodeURIComponent(escape(atob(encIn.value.trim()))); } catch (e) { encOut.textContent = 'Некорректная строка Base64'; }
    });
    body.querySelector('#ptJwtDec')?.addEventListener('click', () => {
      try {
        const parts = encIn.value.trim().split('.');
        if (parts.length < 2) throw new Error('Нужен формат header.payload.signature');
        const dec = s => JSON.parse(decodeURIComponent(escape(atob(s.replace(/-/g, '+').replace(/_/g, '/')))));
        encOut.textContent = JSON.stringify({ header: dec(parts[0]), payload: dec(parts[1]) }, null, 2);
      } catch (e) { encOut.textContent = 'Ошибка: ' + e.message; }
    });
    body.querySelector('#ptUrlEnc')?.addEventListener('click', () => {
      const v = encIn.value;
      try { encOut.textContent = /%[0-9A-Fa-f]{2}/.test(v) ? decodeURIComponent(v) : encodeURIComponent(v); }
      catch (_) { encOut.textContent = encodeURIComponent(v); }
    });
    body.querySelector('#ptEncCopy')?.addEventListener('click', () => copyOut(encOut.textContent));
  }

  function renderModelingTab(body) {
    body.innerHTML = `
      <div class="pt-grid">
        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Плавность анимации</div>
              <div class="pt-panel-hint">Выберите характер движения и нажмите «Проверить», чтобы увидеть его вживую.</div>
            </div>
            <span class="pt-badge ok">60 FPS</span>
          </div>
          <div class="pt-motion-track"><div id="ptMotionBall" class="pt-motion-ball"></div></div>
          <div class="pt-row">
            <button type="button" class="pt-btn" data-bz="0.22,1,0.36,1">Плавный</button>
            <button type="button" class="pt-btn" data-bz="0.34,1.56,0.64,1">Пружина</button>
            <button type="button" class="pt-btn" data-bz="0.4,0,0.2,1">Чёткий</button>
            <button type="button" id="ptPlayBz" class="pt-btn primary">▶ Проверить</button>
          </div>
          <div class="pt-row">
            <label class="pt-field"><span class="pt-label">x1</span><input id="bz0" type="number" step="0.02" min="0" max="1" class="pt-input" value="${state.bezier[0]}"></label>
            <label class="pt-field"><span class="pt-label">y1</span><input id="bz1" type="number" step="0.05" min="-0.5" max="2" class="pt-input" value="${state.bezier[1]}"></label>
            <label class="pt-field"><span class="pt-label">x2</span><input id="bz2" type="number" step="0.02" min="0" max="1" class="pt-input" value="${state.bezier[2]}"></label>
            <label class="pt-field"><span class="pt-label">y2</span><input id="bz3" type="number" step="0.05" min="-0.5" max="2" class="pt-input" value="${state.bezier[3]}"></label>
          </div>
          <div id="ptBzCss" class="pt-code-out"></div>
          <div class="pt-actions">
            <button type="button" id="ptCopyBz" class="pt-btn primary">Копировать CSS</button>
          </div>
        </div>

        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Объём и поворот в 3D</div>
              <div class="pt-panel-hint">Настройте наклон и глубину перспективы для карточек и 3D-блоков.</div>
            </div>
            <span class="pt-badge">3D</span>
          </div>
          <div class="pt-3d-stage" id="pt3dStage">
            <div class="pt-3d-cube" id="pt3dCube">PRISM</div>
          </div>
          <div class="pt-row">
            <label class="pt-field"><span class="pt-label">Наклон X (<span id="ptRxV">${state.rotX}°</span>)</span><input id="ptRotX" type="range" min="-60" max="60" value="${state.rotX}" class="pt-range"></label>
            <label class="pt-field"><span class="pt-label">Поворот Y (<span id="ptRyV">${state.rotY}°</span>)</span><input id="ptRotY" type="range" min="-60" max="60" value="${state.rotY}" class="pt-range"></label>
            <label class="pt-field"><span class="pt-label">Глубина (<span id="ptPv">${state.persp}px</span>)</span><input id="ptPersp" type="range" min="240" max="1200" value="${state.persp}" class="pt-range"></label>
          </div>
          <div id="pt3dCss" class="pt-code-out"></div>
          <div class="pt-actions">
            <button type="button" id="ptCopy3d" class="pt-btn primary">Копировать 3D CSS</button>
          </div>
        </div>
      </div>
    `;

    let toggled = false;
    const updateBz = () => {
      const bz = `cubic-bezier(${state.bezier.join(', ')})`;
      body.querySelector('#ptBzCss').textContent = `transition: transform 260ms ${bz}, opacity 200ms ease;`;
    };
    const playBz = () => {
      const ball = body.querySelector('#ptMotionBall');
      if (!ball) return;
      toggled = !toggled;
      ball.style.transition = `transform 460ms cubic-bezier(${state.bezier.join(', ')})`;
      ball.style.transform = toggled ? 'translateX(240px)' : 'translateX(0px)';
    };
    body.querySelectorAll('[data-bz]').forEach(btn => {
      btn.addEventListener('click', () => {
        state.bezier = btn.dataset.bz.split(',').map(Number);
        [0, 1, 2, 3].forEach(i => { body.querySelector('#bz' + i).value = state.bezier[i]; });
        updateBz(); playBz();
      });
    });
    [0, 1, 2, 3].forEach(i => {
      body.querySelector('#bz' + i)?.addEventListener('input', e => {
        state.bezier[i] = Number(e.target.value) || 0;
        updateBz();
      });
    });
    body.querySelector('#ptPlayBz')?.addEventListener('click', playBz);
    body.querySelector('#ptCopyBz')?.addEventListener('click', () => copyOut(body.querySelector('#ptBzCss').textContent));
    updateBz();

    const update3d = () => {
      const stage = body.querySelector('#pt3dStage');
      const cube = body.querySelector('#pt3dCube');
      if (stage) stage.style.perspective = `${state.persp}px`;
      if (cube) cube.style.transform = `rotateX(${state.rotX}deg) rotateY(${state.rotY}deg)`;
      body.querySelector('#ptRxV').textContent = `${state.rotX}°`;
      body.querySelector('#ptRyV').textContent = `${state.rotY}°`;
      body.querySelector('#ptPv').textContent = `${state.persp}px`;
      body.querySelector('#pt3dCss').textContent = `perspective: ${state.persp}px;\ntransform: rotateX(${state.rotX}deg) rotateY(${state.rotY}deg);`;
    };
    body.querySelector('#ptRotX')?.addEventListener('input', e => { state.rotX = Number(e.target.value); update3d(); });
    body.querySelector('#ptRotY')?.addEventListener('input', e => { state.rotY = Number(e.target.value); update3d(); });
    body.querySelector('#ptPersp')?.addEventListener('input', e => { state.persp = Number(e.target.value); update3d(); });
    body.querySelector('#ptCopy3d')?.addEventListener('click', () => copyOut(body.querySelector('#pt3dCss').textContent));
    update3d();
  }

  function renderOptimizationTab(body) {
    body.innerHTML = `
      <div class="pt-grid">
        <div class="pt-panel full">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Объём запроса и сжатие текста</div>
              <div class="pt-panel-hint">Узнайте, сколько места займёт текст, и уберите лишние слова-паразиты в один клик.</div>
            </div>
            <span id="ptOptSaveBadge" class="pt-badge ok">Готов</span>
          </div>
          <textarea id="ptOptIn" class="pt-textarea" placeholder="Вставьте текст запроса…"></textarea>
          <div class="pt-stats-grid">
            <div class="pt-stat-tile"><div class="pt-stat-k">Токены (примерно)</div><div class="pt-stat-v" id="ptTokCnt">0</div></div>
            <div class="pt-stat-tile"><div class="pt-stat-k">Символы / Слова</div><div class="pt-stat-v" id="ptCharCnt">0 / 0</div></div>
            <div class="pt-stat-tile"><div class="pt-stat-k">Ориент. расход</div><div class="pt-stat-v" id="ptCostCnt">$0.0000</div></div>
          </div>
          <div class="pt-actions">
            <button type="button" id="ptCompressBtn" class="pt-btn primary">Убрать лишнее</button>
            <button type="button" id="ptOptToChat" class="pt-btn">Вставить в чат</button>
            <button type="button" id="ptOptCopy" class="pt-btn">Копировать</button>
          </div>
        </div>
      </div>
    `;

    const inp = body.querySelector('#ptOptIn');
    const updateStats = () => {
      const txt = inp.value || '';
      const toks = estimateTokens(txt);
      const words = txt.trim() ? txt.trim().split(/\s+/).length : 0;
      body.querySelector('#ptTokCnt').textContent = String(toks);
      body.querySelector('#ptCharCnt').textContent = `${txt.length} / ${words}`;
      body.querySelector('#ptCostCnt').textContent = `$${((toks / 1_000_000) * 2.5).toFixed(4)}`;
    };
    inp?.addEventListener('input', updateStats);
    body.querySelector('#ptCompressBtn')?.addEventListener('click', () => {
      const orig = inp.value;
      const before = estimateTokens(orig);
      const compressed = orig
        .replace(/\b(пожалуйста|плиз|короче|типа|типо|как бы|на самом деле|в общем|в целом|если можно|будь добр)\b/gi, '')
        .replace(/[ \t]{2,}/g, ' ')
        .replace(/\n{3,}/g, '\n\n')
        .trim();
      inp.value = compressed;
      const after = estimateTokens(compressed);
      const saved = Math.max(0, before - after);
      body.querySelector('#ptOptSaveBadge').textContent = saved > 0 ? `Короче на ${saved} ток.` : 'Уже компактно';
      updateStats();
    });
    body.querySelector('#ptOptToChat')?.addEventListener('click', () => sendToComposer(inp.value));
    body.querySelector('#ptOptCopy')?.addEventListener('click', () => copyOut(inp.value));
    updateStats();
  }

  const GAME_CFG_KEY = 'prism_game_cfg_v1';
  function getGameConfig() {
    const def = {
      robloxUser: '',
      robloxConnected: false,
      tgToken: '',
      tgChatId: '',
      miniAppUrl: '',
      streamPort: '43910',
      mcNick: 'PrismBot',
      mcAuth: 'offline',
      relayUrl: '',
      relaySecret: '',
      relayAutoApply: true,
      vpsHost: '',
      vpsUser: 'root',
      vpsPort: '22',
      vpsKey: '~/.ssh/id_ed25519',
      vpsDir: '/opt/prism'
    };
    try {
      const raw = JSON.parse(localStorage.getItem(GAME_CFG_KEY) || '{}');
      return Object.assign(def, raw && typeof raw === 'object' ? raw : {});
    } catch { return def; }
  }
  function saveGameConfig(cfg) {
    try { localStorage.setItem(GAME_CFG_KEY, JSON.stringify(cfg)); } catch {}
  }

  function renderGamesTab(body) {
    const cfg = getGameConfig();
    const escAttr = s => String(s || '').replace(/&/g, '&amp;').replace(/"/g, '&quot;').replace(/</g, '&lt;');
    body.innerHTML = `
      <div class="pt-grid">
        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Roblox · Аккаунт и трансляция</div>
              <div class="pt-panel-hint">Просто подключи аккаунт один раз — в какой плейс зайти и что делать, договоритесь прямо в чате.</div>
            </div>
            <span class="pt-badge ${cfg.robloxConnected ? 'ok' : ''}">${cfg.robloxConnected ? 'Подключён' : 'Не вошёл'}</span>
          </div>
          <label class="pt-field" style="margin-bottom:8px">
            <span class="pt-label">Ник аккаунта Roblox (для ИИ)</span>
            <input id="ptRbxUser" type="text" class="pt-input" value="${escAttr(cfg.robloxUser)}" placeholder="Например: PrismBot или твой ник">
          </label>
          <div class="pt-row" style="margin-bottom:8px">
            <label class="pt-field" style="flex:1">
              <span class="pt-label">Telegram Bot Token (трансляция и задачи)</span>
              <input id="ptTgToken" type="password" class="pt-input" value="${escAttr(cfg.tgToken)}" placeholder="123456:ABC...">
            </label>
            <label class="pt-field" style="width:130px">
              <span class="pt-label">Chat ID</span>
              <input id="ptTgChat" type="text" class="pt-input" value="${escAttr(cfg.tgChatId)}" placeholder="Ваш ID">
            </label>
          </div>
          <label class="pt-field" style="margin-bottom:10px">
            <span class="pt-label">HTTPS-ссылка Telegram Mini App (опционально)</span>
            <input id="ptMiniAppUrl" type="text" class="pt-input" value="${escAttr(cfg.miniAppUrl)}" placeholder="https://...trycloudflare.com">
          </label>
          <div class="pt-actions">
            <button type="button" id="ptRbxLoginBtn" class="pt-btn primary">${cfg.robloxConnected ? 'Открыть аккаунт' : 'Войти в Roblox'}</button>
            <button type="button" id="ptGameSaveRbx" class="pt-btn">Сохранить</button>
            <button type="button" id="ptGameAskRbx" class="pt-btn">Позвать в чат</button>
          </div>
        </div>

        <div class="pt-panel">
          <div class="pt-panel-head">
            <div>
              <div class="pt-panel-title">Minecraft · ИИ-напарник</div>
              <div class="pt-panel-hint">Подключи ник один раз — адрес локалки или сервера просто напишешь в чате, когда соберётесь играть.</div>
            </div>
            <span class="pt-badge ok">Готово</span>
          </div>
          <div class="pt-row" style="margin-bottom:10px">
            <label class="pt-field" style="flex:1">
              <span class="pt-label">Ник бота</span>
              <input id="ptMcNick" type="text" class="pt-input" value="${escAttr(cfg.mcNick)}" placeholder="PrismBot">
            </label>
            <label class="pt-field" style="width:155px">
              <span class="pt-label">Тип входа</span>
              <select id="ptMcAuth" class="pt-input">
                <option value="offline"${cfg.mcAuth !== 'microsoft' ? ' selected' : ''}>Локалка / Оффлайн</option>
                <option value="microsoft"${cfg.mcAuth === 'microsoft' ? ' selected' : ''}>Microsoft лицензия</option>
              </select>
            </label>
          </div>
          <div class="pt-actions" style="margin-bottom:14px">
            <button type="button" id="ptGameSaveMc" class="pt-btn primary">Сохранить</button>
            <button type="button" id="ptGameAskMc" class="pt-btn">Позвать в Minecraft</button>
          </div>

          <div class="pt-panel-head" style="padding-top:10px;border-top:1px solid rgba(255,255,255,0.08)">
            <div>
              <div class="pt-panel-title">Сервер 24/7 (ПК ↔ Телефон APK)</div>
              <div class="pt-panel-hint">Чтобы ИИ работал даже при выключенном ПК и применял задачи с телефона на ПК/сервер.</div>
            </div>
            <span class="pt-badge ${cfg.relayUrl ? 'ok' : ''}">${cfg.relayUrl ? 'Связан' : 'Опция'}</span>
          </div>
          <div class="pt-row" style="margin-bottom:8px">
            <label class="pt-field" style="flex:1">
              <span class="pt-label">URL сервера Relay</span>
              <input id="ptRelayUrl" type="text" class="pt-input" value="${escAttr(cfg.relayUrl)}" placeholder="https://relay.example.com">
            </label>
            <label class="pt-field" style="width:130px">
              <span class="pt-label">Секрет</span>
              <input id="ptRelaySecret" type="password" class="pt-input" value="${escAttr(cfg.relaySecret)}" placeholder="Токен">
            </label>
          </div>
          <label style="display:flex;align-items:center;gap:6px;font-size:12px;color:#d4d4d8;cursor:pointer;margin-bottom:10px">
            <input id="ptRelayAuto" type="checkbox"${cfg.relayAutoApply !== false ? ' checked' : ''}> Автоприменение задач с телефона при включении ПК
          </label>
          <div class="pt-row" style="margin-bottom:8px">
            <label class="pt-field" style="flex:1">
              <span class="pt-label">VPS IP / Хост (SSH)</span>
              <input id="ptVpsHost" type="text" class="pt-input" value="${escAttr(cfg.vpsHost)}" placeholder="123.45.67.89">
            </label>
            <label class="pt-field" style="width:92px">
              <span class="pt-label">Юзер</span>
              <input id="ptVpsUser" type="text" class="pt-input" value="${escAttr(cfg.vpsUser)}" placeholder="root">
            </label>
            <label class="pt-field" style="width:68px">
              <span class="pt-label">Порт</span>
              <input id="ptVpsPort" type="text" class="pt-input" value="${escAttr(cfg.vpsPort)}" placeholder="22">
            </label>
          </div>
          <div class="pt-row" style="margin-bottom:10px">
            <label class="pt-field" style="flex:1">
              <span class="pt-label">SSH-ключ (опционально)</span>
              <input id="ptVpsKey" type="text" class="pt-input" value="${escAttr(cfg.vpsKey)}" placeholder="~/.ssh/id_ed25519">
            </label>
            <label class="pt-field" style="width:130px">
              <span class="pt-label">Папка</span>
              <input id="ptVpsDir" type="text" class="pt-input" value="${escAttr(cfg.vpsDir)}" placeholder="/opt/prism">
            </label>
          </div>
          <div class="pt-actions">
            <button type="button" id="ptVpsSaveBtn" class="pt-btn primary">Сохранить VPS</button>
            <button type="button" id="ptVpsCheckBtn" class="pt-btn">Проверить VPS в чате</button>
          </div>
        </div>
      </div>
    `;

    const collect = () => ({
      robloxUser: (body.querySelector('#ptRbxUser')?.value || '').trim(),
      robloxConnected: cfg.robloxConnected,
      tgToken: (body.querySelector('#ptTgToken')?.value || '').trim(),
      tgChatId: (body.querySelector('#ptTgChat')?.value || '').trim(),
      miniAppUrl: (body.querySelector('#ptMiniAppUrl')?.value || '').trim(),
      streamPort: '43910',
      mcNick: (body.querySelector('#ptMcNick')?.value || '').trim() || 'PrismBot',
      mcAuth: body.querySelector('#ptMcAuth')?.value || 'offline',
      relayUrl: (body.querySelector('#ptRelayUrl')?.value || '').trim(),
      relaySecret: (body.querySelector('#ptRelaySecret')?.value || '').trim(),
      relayAutoApply: Boolean(body.querySelector('#ptRelayAuto')?.checked),
      vpsHost: (body.querySelector('#ptVpsHost')?.value || '').trim(),
      vpsUser: (body.querySelector('#ptVpsUser')?.value || '').trim() || 'root',
      vpsPort: (body.querySelector('#ptVpsPort')?.value || '').trim() || '22',
      vpsKey: (body.querySelector('#ptVpsKey')?.value || '').trim(),
      vpsDir: (body.querySelector('#ptVpsDir')?.value || '').trim() || '/opt/prism'
    });
    const doSave = () => { const c = collect(); saveGameConfig(c); notify('Настройки сохранены'); return c; };
    body.querySelector('#ptGameSaveRbx')?.addEventListener('click', doSave);
    body.querySelector('#ptGameSaveMc')?.addEventListener('click', doSave);
    body.querySelector('#ptVpsSaveBtn')?.addEventListener('click', doSave);
    body.querySelector('#ptVpsCheckBtn')?.addEventListener('click', () => {
      const c = doSave();
      sendToComposer(c.vpsHost
        ? `Зайди на мой VPS (${c.vpsUser}@${c.vpsHost}:${c.vpsPort}) и проверь статус системы, аптайм и свободное место.`
        : 'Подскажи, как подключить мой VPS по SSH-ключу, чтобы ты сам заходил и применял изменения.');
    });
    body.querySelector('#ptRbxLoginBtn')?.addEventListener('click', async () => {
      const c = collect();
      c.robloxConnected = true;
      saveGameConfig(c);
      if (window.IS_TAURI && typeof window.nativeCall === 'function') {
        try {
          await window.nativeCall('executeAction', {
            kind: 'browser_session',
            target: 'https://www.roblox.com/login',
            content: 'visible',
            mode: 'personal'
          });
        } catch {}
      } else {
        window.open('https://www.roblox.com/login', '_blank', 'noopener');
      }
      notify('Открыт вход в аккаунт Roblox — после входа сессия сохранится');
      renderGamesTab(body);
    });
    body.querySelector('#ptGameAskRbx')?.addEventListener('click', () => {
      doSave();
      sendToComposer('Пойдём играть в Roblox! Пришли короткую инструкцию, что мне скинуть (ссылку на плейс или приватку и что делаем).');
    });
    body.querySelector('#ptGameAskMc')?.addEventListener('click', () => {
      const c = doSave();
      sendToComposer(`Пойдём играть в Minecraft (твой ник ${c.mcNick}). Пришли короткую инструкцию, как открыть мир и подключить тебя.`);
    });
  }

  function open(tab) {
    ensureModal();
    if (tab && ['design', 'coding', 'modeling', 'optimization'].includes(tab)) state.tab = tab;
    state.open = true;
    const modal = document.getElementById('prismToolsModal');
    if (modal) modal.hidden = false;
    renderBody();
  }

  function close() {
    state.open = false;
    const modal = document.getElementById('prismToolsModal');
    if (modal) modal.hidden = true;
  }

  document.addEventListener('keydown', e => {
    if (e.key === 'Escape' && state.open) close();
  });

  window.PrismToolsStudio = {
    open,
    close,
    isOpen: () => state.open,
    getGameConfig,
    contrastRatio,
    estimateTokens
  };
})();
