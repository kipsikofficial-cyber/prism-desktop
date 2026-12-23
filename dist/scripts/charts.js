/* === PRISM v9.2.4 — THEME-AWARE EDITORIAL ANALYTICS CHARTS === */
(() => {
  const DARK_PALETTE = ['#ffffff', '#d4d4d8', '#a1a1aa', '#71717a', '#52525b', '#e4e4e7'];
  const LIGHT_PALETTE = ['#0f172a', '#334155', '#475569', '#64748b', '#94a3b8', '#1e293b'];
  const TERMINAL_PALETTE = ['#71e6ae', '#38bdf8', '#a7f3d0', '#34d399', '#94a3b8', '#e2e8f0'];

  function getChartColors() {
    const el = document.documentElement;
    const theme = el.dataset.prismTheme || 'liquid';
    const isLight = (el.dataset.prismTone === 'light' || el.dataset.resolvedTheme === 'light') && theme !== 'terminal';
    if (theme === 'terminal') {
      return {
        isLight: false,
        palette: TERMINAL_PALETTE,
        line: '#71e6ae',
        barTop: '#71e6ae',
        barPeak: '#a7f3d0',
        gridStrong: 'rgba(113,230,174,0.22)',
        gridSoft: 'rgba(113,230,174,0.09)',
        axis: 'rgba(180,220,205,0.68)',
        axisPeak: '#71e6ae',
        dotFill: '#71e6ae',
        dotDim: 'rgba(113,230,174,0.32)',
        dotStroke: '#090e10',
        crosshair: 'rgba(113,230,174,0.32)',
        barBg: 'rgba(113,230,174,0.04)',
        valueTxt: 'rgba(222,245,235,0.88)'
      };
    }
    if (isLight) {
      return {
        isLight: true,
        palette: LIGHT_PALETTE,
        line: '#0f172a',
        barTop: '#0f172a',
        barPeak: '#1d4ed8',
        gridStrong: 'rgba(15,23,42,0.16)',
        gridSoft: 'rgba(15,23,42,0.07)',
        axis: 'rgba(15,23,42,0.56)',
        axisPeak: '#0f172a',
        dotFill: '#0f172a',
        dotDim: 'rgba(15,23,42,0.28)',
        dotStroke: '#ffffff',
        crosshair: 'rgba(15,23,42,0.24)',
        barBg: 'rgba(15,23,42,0.035)',
        valueTxt: 'rgba(15,23,42,0.82)'
      };
    }
    return {
      isLight: false,
      palette: DARK_PALETTE,
      line: '#ffffff',
      barTop: '#ffffff',
      barPeak: '#ffffff',
      gridStrong: 'rgba(255,255,255,0.16)',
      gridSoft: 'rgba(255,255,255,0.07)',
      axis: 'rgba(255,255,255,0.50)',
      axisPeak: 'rgba(255,255,255,0.92)',
      dotFill: '#ffffff',
      dotDim: 'rgba(255,255,255,0.28)',
      dotStroke: '#0a0a0a',
      crosshair: 'rgba(255,255,255,0.22)',
      barBg: 'rgba(255,255,255,0.025)',
      valueTxt: 'rgba(255,255,255,0.84)'
    };
  }

  function safeNum(v) {
    const n = Number(v);
    return Number.isFinite(n) && n > 0 ? n : 0;
  }

  function escHtml(s) {
    return String(s || '').replace(/[&<>"']/g, c => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;', "'": '&#39;' }[c]));
  }

  // Fritsch-Carlson monotone cubic spline clamped strictly to [topY, baseY]
  function monotonePath(pts, topY, baseY) {
    const n = pts.length;
    if (!n) return '';
    if (n === 1) return `M ${pts[0].x.toFixed(1)} ${pts[0].y.toFixed(1)}`;
    const dx = [], dy = [], m = [];
    for (let i = 0; i < n - 1; i++) {
      dx[i] = pts[i + 1].x - pts[i].x || 1;
      dy[i] = pts[i + 1].y - pts[i].y;
      m[i] = dy[i] / dx[i];
    }
    const t = new Array(n).fill(0);
    t[0] = m[0];
    t[n - 1] = m[n - 2];
    for (let i = 1; i < n - 1; i++) {
      if (m[i - 1] * m[i] <= 0) {
        t[i] = 0;
      } else {
        const w1 = 2 * dx[i] + dx[i - 1];
        const w2 = dx[i] + 2 * dx[i - 1];
        t[i] = (w1 + w2) / (w1 / m[i - 1] + w2 / m[i]);
      }
    }
    for (let i = 0; i < n - 1; i++) {
      if (Math.abs(m[i]) < 1e-6) {
        t[i] = 0;
        t[i + 1] = 0;
      } else {
        const a = t[i] / m[i];
        const b = t[i + 1] / m[i];
        const s = a * a + b * b;
        if (s > 9) {
          const tau = 3 / Math.sqrt(s);
          t[i] = tau * a * m[i];
          t[i + 1] = tau * b * m[i];
        }
      }
    }
    const clampY = y => Math.max(topY, Math.min(baseY, y));
    let d = `M ${pts[0].x.toFixed(1)} ${pts[0].y.toFixed(1)}`;
    for (let i = 0; i < n - 1; i++) {
      const h = dx[i] / 3;
      const c1x = pts[i].x + h;
      const c1y = clampY(pts[i].y + t[i] * h);
      const c2x = pts[i + 1].x - h;
      const c2y = clampY(pts[i + 1].y - t[i + 1] * h);
      d += ` C ${c1x.toFixed(1)} ${c1y.toFixed(1)}, ${c2x.toFixed(1)} ${c2y.toFixed(1)}, ${pts[i + 1].x.toFixed(1)} ${pts[i + 1].y.toFixed(1)}`;
    }
    return d;
  }

  function fmtTok(n) {
    const val = safeNum(n);
    if (typeof window.fmtTokCount === 'function') return window.fmtTokCount(val);
    if (val >= 1e6) return (val / 1e6).toFixed(1) + 'M';
    if (val >= 1e3) return (val / 1e3).toFixed(1) + 'K';
    return String(Math.round(val));
  }

  function buildBuckets(range) {
    const today = new Date();
    const mos = typeof window.locMonths === 'function'
      ? window.locMonths()
      : ['янв', 'фев', 'мар', 'апр', 'май', 'июн', 'июл', 'авг', 'сен', 'окт', 'ноя', 'дек'];
    const log = Array.isArray(window.state?.usageLog) ? window.state.usageLog : [];

    if (range === 'all') {
      const buckets = [];
      for (let m = 5; m >= 0; m--) {
        const dt = new Date(today.getFullYear(), today.getMonth() - m, 1);
        const key = `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}`;
        const raw = mos[dt.getMonth()] || '';
        const lbl = raw ? raw[0].toUpperCase() + raw.slice(1) : key;
        buckets.push({ key, lbl, tok: 0, inTok: 0, outTok: 0, reqs: 0, byModel: {} });
      }
      const map = new Map(buckets.map(b => [b.key, b]));
      log.forEach(e => {
        if (!e || !e.date) return;
        const b = map.get(String(e.date).slice(0, 7));
        if (!b) return;
        const iT = safeNum(e.inTok), oT = safeNum(e.outTok), t = iT + oT;
        b.tok += t; b.inTok += iT; b.outTok += oT; b.reqs += 1;
        const mk = String(e.modelName || e.modelId || 'Model').trim();
        b.byModel[mk] = (b.byModel[mk] || 0) + t;
      });
      return buckets;
    }

    const numDays = range === '7d' ? 7 : 30;
    const buckets = [];
    for (let i = numDays - 1; i >= 0; i--) {
      const dt = new Date(today.getFullYear(), today.getMonth(), today.getDate() - i);
      const key = typeof window.localDateKey === 'function'
        ? window.localDateKey(dt)
        : `${dt.getFullYear()}-${String(dt.getMonth() + 1).padStart(2, '0')}-${String(dt.getDate()).padStart(2, '0')}`;
      buckets.push({
        key,
        lbl: `${dt.getDate()} ${mos[dt.getMonth()]}`,
        tok: 0, inTok: 0, outTok: 0, reqs: 0, byModel: {}
      });
    }
    const map = new Map(buckets.map(b => [b.key, b]));
    log.forEach(e => {
      if (!e || !e.date) return;
      const b = map.get(e.date);
      if (!b) return;
      const iT = safeNum(e.inTok), oT = safeNum(e.outTok), t = iT + oT;
      b.tok += t; b.inTok += iT; b.outTok += oT; b.reqs += 1;
      const mk = String(e.modelName || e.modelId || 'Model').trim();
      b.byModel[mk] = (b.byModel[mk] || 0) + t;
    });
    return buckets;
  }

  function renderOverview() {
    const ov = document.getElementById('tabOverview');
    const heat = document.getElementById('heatmapGrid');
    if (!ov || !heat || !window.state) return;

    let wrap = document.getElementById('overviewSparkWrap');
    if (!wrap) {
      wrap = document.createElement('div');
      wrap.id = 'overviewSparkWrap';
      wrap.className = 'ov-spark-card';
      wrap.setAttribute('data-no-i18n', '');
      ov.insertBefore(wrap, heat);
    }

    const C = getChartColors();
    const range = window.state.range || '30d';
    const days = buildBuckets(range);
    const maxTok = Math.max(100, ...days.map(d => d.tok));
    const maxY = maxTok * 1.16;
    const peakDay = days.reduce((a, b) => (b.tok > a.tok ? b : a), days[0]);
    const W = 584, H = 142, pL = 46, pR = 14, pT = 16, pB = 24;
    const pw = W - pL - pR, ph = H - pT - pB, baseY = pT + ph;
    const stepW = pw / Math.max(1, days.length);
    const barW = Math.min(26, Math.max(5, stepW * 0.48));

    const pts = days.map((d, i) => ({
      x: pL + stepW * i + stepW / 2,
      y: baseY - (d.tok / maxY) * ph,
      d
    }));

    let gridSvg = '';
    [0, 0.5, 1].forEach((k, idx) => {
      const y = baseY - ph * k;
      gridSvg += `<line x1="${pL}" y1="${y.toFixed(1)}" x2="${W - pR}" y2="${y.toFixed(1)}" stroke="${idx ? C.gridSoft : C.gridStrong}" stroke-dasharray="${idx ? '2 5' : ''}"/>`;
      gridSvg += `<text x="${pL - 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" fill="${C.axis}" font-size="9.5" font-family="ui-monospace,monospace">${fmtTok(maxY * k)}</text>`;
    });

    let barsSvg = '';
    const stepX = days.length > 14 ? 6 : Math.max(1, Math.ceil(days.length / 7));
    pts.forEach((p, i) => {
      const bx = p.x - barW / 2;
      const bh = Math.max(0, baseY - p.y);
      const isPeak = peakDay && p.d.tok > 0 && p.d.key === peakDay.key;
      if (bh > 1.5) {
        barsSvg += `<g class="mc-bar-g" style="animation-delay:${i * 22}ms">
          <rect x="${bx.toFixed(1)}" y="${p.y.toFixed(1)}" width="${barW.toFixed(1)}" height="${bh.toFixed(1)}" rx="4" fill="${isPeak ? 'url(#ovPeakBarGrad)' : 'url(#ovBarGrad)'}" stroke="${isPeak ? C.gridStrong : C.gridSoft}" stroke-width="0.8"/>
        </g>`;
      }
      if (i === 0 || i === pts.length - 1 || (i % stepX === 0 && (pts.length - 1 - i) >= Math.floor(stepX / 2))) {
        barsSvg += `<text x="${p.x.toFixed(1)}" y="${H - 5}" text-anchor="middle" fill="${isPeak ? C.axisPeak : C.axis}" font-size="9.5" font-family="ui-monospace,monospace">${escHtml(p.d.lbl)}</text>`;
      }
    });

    const lineD = monotonePath(pts, pT, baseY);
    const areaD = pts.length > 1
      ? `${lineD} L ${pts[pts.length - 1].x.toFixed(1)} ${baseY.toFixed(1)} L ${pts[0].x.toFixed(1)} ${baseY.toFixed(1)} Z`
      : '';

    const hitsSvg = pts.map((p, i) => `
      <line x1="${p.x.toFixed(1)}" y1="${pT}" x2="${p.x.toFixed(1)}" y2="${baseY}" stroke="${C.crosshair}" stroke-dasharray="2 3" class="ov-crosshair" data-ch="${i}"/>
      <circle cx="${p.x.toFixed(1)}" cy="${p.y.toFixed(1)}" r="${p.d.tok > 0 ? 3.2 : 2}"
        fill="${p.d.tok > 0 ? C.dotFill : C.dotDim}" stroke="${C.dotStroke}" stroke-width="1.6" class="ov-pt" data-idx="${i}"/>
      <rect x="${(p.x - stepW / 2).toFixed(1)}" y="${pT}" width="${stepW.toFixed(1)}" height="${ph}" fill="transparent" class="ov-hit" data-idx="${i}"/>
    `).join('');

    const firstLbl = days[0]?.lbl || '';
    const todayLbl = days[days.length - 1]?.lbl || '';
    const rangeTitle = range === '7d'
      ? `Сводка за 7 дней · ${firstLbl} — ${todayLbl}`
      : (range === 'all' ? `Сводка за 6 мес. · ${firstLbl} — ${todayLbl}` : `Сводка за 30 дней · ${firstLbl} — ${todayLbl}`);
    wrap.innerHTML = `
      <div class="ov-spark-head">
        <span class="ov-spark-title"><span class="ov-spark-dot"></span>${escHtml(rangeTitle)}</span>
        <span class="ov-spark-peak">${peakDay && peakDay.tok > 0 ? `Пик: ${fmtTok(peakDay.tok)} · ${escHtml(peakDay.lbl)}` : 'Нет активности'}</span>
      </div>
      <svg class="ov-spark-svg" viewBox="0 0 ${W} ${H}" preserveAspectRatio="none">
        <defs>
          <linearGradient id="ovBarGrad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="${C.barTop}" stop-opacity="${C.isLight ? '0.18' : '0.22'}"/>
            <stop offset="100%" stop-color="${C.barTop}" stop-opacity="0.03"/>
          </linearGradient>
          <linearGradient id="ovPeakBarGrad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="${C.barPeak}" stop-opacity="${C.isLight ? '0.32' : '0.42'}"/>
            <stop offset="100%" stop-color="${C.barPeak}" stop-opacity="0.05"/>
          </linearGradient>
          <linearGradient id="ovAreaGrad" x1="0" y1="0" x2="0" y2="1">
            <stop offset="0%" stop-color="${C.line}" stop-opacity="${C.isLight ? '0.12' : '0.14'}"/>
            <stop offset="100%" stop-color="${C.line}" stop-opacity="0"/>
          </linearGradient>
        </defs>
        ${gridSvg}
        ${areaD ? `<path d="${areaD}" fill="url(#ovAreaGrad)" class="ov-spark-area"/>` : ''}
        ${barsSvg}
        <path d="${lineD}" fill="none" stroke="${C.line}" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" class="ov-spark-line"/>
        ${hitsSvg}
      </svg>`;

    wrap.querySelectorAll('.ov-hit, .ov-pt').forEach(el => {
      el.addEventListener('mouseenter', (ev) => {
        const idx = Number(el.dataset.idx);
        const p = pts[idx];
        wrap.querySelector(`[data-ch="${idx}"]`)?.classList.add('visible');
        if (!p || typeof window.showTip !== 'function') return;
        const rc = ev.target.getBoundingClientRect();
        window.showTip(
          rc.left + rc.width / 2, rc.top,
          `<strong>${escHtml(p.d.lbl)}</strong><div style="color:var(--text,#fff);margin-top:2px">${fmtTok(p.d.tok)} токенов · ${p.d.reqs} запр.</div>`
        );
      });
      el.addEventListener('mouseleave', () => {
        const idx = Number(el.dataset.idx);
        wrap.querySelector(`[data-ch="${idx}"]`)?.classList.remove('visible');
        window.hideTip?.();
      });
    });
  }

  function renderModels() {
    const pane = document.getElementById('tabModels');
    const svgEl = document.getElementById('modelsSvg');
    if (!pane || !svgEl || !window.state || typeof window.filterUsageByRange !== 'function') return;

    const C = getChartColors();
    const range = window.state.range || '7d';
    const items = window.filterUsageByRange(range);
    const byModel = {};
    items.forEach(e => {
      if (!e) return;
      const k = String(e.modelName || e.modelId || 'Model').trim();
      if (!byModel[k]) byModel[k] = { name: k, reqs: 0, tok: 0, inTok: 0, outTok: 0 };
      const iT = safeNum(e.inTok), oT = safeNum(e.outTok);
      byModel[k].reqs += 1;
      byModel[k].inTok += iT;
      byModel[k].outTok += oT;
      byModel[k].tok += iT + oT;
    });
    const sorted = Object.values(byModel).sort((a, b) => b.tok - a.tok || b.reqs - a.reqs).slice(0, 6);
    const colorMap = new Map(sorted.map((m, i) => [m.name, C.palette[i % C.palette.length]]));

    const buckets = buildBuckets(range);
    const W = 612, H = 188, pL = 46, pR = 16, pT = 18, pB = 26;
    const pw = W - pL - pR, ph = H - pT - pB, baseY = pT + ph;
    const maxTok = Math.max(100, ...buckets.map(b => b.tok));
    const maxY = maxTok * 1.18;
    const stepW = pw / Math.max(1, buckets.length);
    const barW = Math.min(32, Math.max(7, stepW * 0.56));
    const stepX = buckets.length > 14 ? 5 : (buckets.length > 8 ? 2 : 1);
    const showBarLabels = buckets.length <= 12;

    const pts = buckets.map((b, i) => ({
      x: pL + stepW * i + stepW / 2,
      y: baseY - (b.tok / maxY) * ph,
      b
    }));

    let gridSvg = '';
    [0, 0.25, 0.5, 0.75, 1].forEach((k, idx) => {
      const y = baseY - ph * k;
      gridSvg += `<line x1="${pL}" y1="${y.toFixed(1)}" x2="${W - pR}" y2="${y.toFixed(1)}" stroke="${idx ? C.gridSoft : C.gridStrong}" stroke-dasharray="${idx ? '2 5' : ''}"/>`;
      gridSvg += `<text x="${pL - 8}" y="${(y + 3.5).toFixed(1)}" text-anchor="end" fill="${C.axis}" font-size="9.5" font-family="ui-monospace,monospace">${fmtTok(maxY * k)}</text>`;
    });

    let barsSvg = '';
    pts.forEach((p, i) => {
      const bx = p.x - barW / 2;
      barsSvg += `<rect x="${bx.toFixed(1)}" y="${pT}" width="${barW.toFixed(1)}" height="${ph}" rx="4" fill="${C.barBg}"/>`;

      const entries = Object.entries(p.b.byModel).sort((a, b) => b[1] - a[1]);
      let curY = baseY;
      if (entries.length && p.b.tok > 0) {
        let segs = '';
        entries.forEach(([mName, mTok]) => {
          const segH = Math.max(2, (mTok / maxY) * ph);
          curY = Math.max(pT, curY - segH);
          const col = colorMap.get(mName) || C.palette[2];
          segs += `<rect x="${bx.toFixed(1)}" y="${curY.toFixed(1)}" width="${barW.toFixed(1)}" height="${Math.max(1.5, segH - 1.2).toFixed(1)}" rx="2.5" fill="${col}" fill-opacity="0.88"/>`;
        });
        barsSvg += `<g class="mc-bar-g" style="animation-delay:${i * 22}ms">${segs}</g>`;
        if (showBarLabels) {
          barsSvg += `<text x="${p.x.toFixed(1)}" y="${Math.max(pT - 3, curY - 4).toFixed(1)}" text-anchor="middle" fill="${C.valueTxt}" font-size="9" font-family="ui-monospace,monospace">${fmtTok(p.b.tok)}</text>`;
        }
      }
      if (i === 0 || i === pts.length - 1 || (i % stepX === 0 && (pts.length - 1 - i) >= Math.floor(stepX / 2))) {
        barsSvg += `<text x="${p.x.toFixed(1)}" y="${H - 6}" text-anchor="middle" fill="${C.axis}" font-size="9.5" font-family="ui-monospace,monospace">${escHtml(p.b.lbl)}</text>`;
      }
    });

    const hitsSvg = pts.map((p, i) => `
      <rect x="${(p.x - stepW / 2).toFixed(1)}" y="${pT}" width="${stepW.toFixed(1)}" height="${ph}" fill="transparent" class="mc-hit" data-idx="${i}"/>
    `).join('');

    svgEl.innerHTML = `${gridSvg}${barsSvg}${hitsSvg}`;

    svgEl.querySelectorAll('.mc-hit').forEach(el => {
      el.addEventListener('mouseenter', (ev) => {
        const p = pts[Number(el.dataset.idx)];
        if (!p || typeof window.showTip !== 'function') return;
        const rc = ev.target.getBoundingClientRect();
        const topModels = Object.entries(p.b.byModel)
          .sort((a, b) => b[1] - a[1])
          .slice(0, 4)
          .map(([mn, mv]) => {
            const c = colorMap.get(mn) || C.line;
            return `<div style="display:flex;justify-content:space-between;align-items:center;gap:12px;font-size:11px;color:var(--text-secondary,#a1a1aa)"><span style="display:inline-flex;align-items:center;gap:5px"><i style="width:6px;height:6px;border-radius:99px;background:${c};display:inline-block"></i>${escHtml(mn)}</span><span style="color:var(--text,#fff)">${fmtTok(mv)}</span></div>`;
          }).join('');
        window.showTip(
          rc.left + rc.width / 2, rc.top,
          `<strong>${escHtml(p.b.lbl)}</strong> · <span style="color:var(--text,#fff)">${fmtTok(p.b.tok)}</span><div style="font-size:10.5px;color:var(--text-secondary,#a1a1aa);margin-bottom:4px">вх. ${fmtTok(p.b.inTok)} · исх. ${fmtTok(p.b.outTok)} · ${p.b.reqs} запр.</div>${topModels}`
        );
      });
      el.addEventListener('mouseleave', () => window.hideTip?.());
    });

    const totalTok = Math.max(1, sorted.reduce((s, x) => s + x.tok, 0));
    let list = document.getElementById('modelsShareList');
    if (!list) {
      list = document.createElement('div');
      list.id = 'modelsShareList';
      list.className = 'mshare-list';
      list.setAttribute('data-no-i18n', '');
      pane.appendChild(list);
    }

    if (!sorted.length) {
      list.innerHTML = '<div class="mshare-empty">Пока нет данных по моделям за выбранный период.</div>';
      return;
    }

    list.innerHTML = sorted.map((m) => {
      const pct = Math.max(1, Math.round((m.tok / totalTok) * 100));
      const col = colorMap.get(m.name) || C.line;
      return `<div class="mshare-row">
        <div class="mshare-top">
          <span class="mshare-name"><span class="mshare-swatch" style="background:${col}"></span>${escHtml(m.name)}</span>
          <span class="mshare-pct">${pct}%</span>
        </div>
        <div class="mshare-track"><div class="mshare-fill" style="width:${pct}%;background:${col}"></div></div>
        <div class="mshare-meta"><span>вх. ${fmtTok(m.inTok)} · исх. ${fmtTok(m.outTok)}</span><span>${m.reqs} запр.</span></div>
      </div>`;
    }).join('');
  }

  window.PrismCharts = { renderOverview, renderModels };
  window.addEventListener('prism:appearance', () => {
    renderOverview();
    renderModels();
  });
  setTimeout(() => { renderOverview(); renderModels(); }, 300);
})();
