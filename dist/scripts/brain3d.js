/* === PRISM BLACK v6.0.2 — 3D PBR SMOKED-GLASS BRAIN ENGINE (WebGL2) === */
(() => {
  "use strict";

function createPrismBrain3D(canvas, opts = {}) {
  const gl = canvas.getContext('webgl2', {
    alpha: false,
    antialias: true,
    depth: true,
    stencil: false,
    powerPreference: 'high-performance',
    preserveDrawingBuffer: Boolean(opts.preserveDrawingBuffer)
  });
  if (!gl) {
    throw new Error('WebGL2 не поддерживается в данном окружении.');
  }

  // ---------------------------------------------------------------------------
  // 1. ДЕТЕРМИНИРОВАННЫЙ ГЕНЕРАТОР И МАТЕМАТИКА (БЕЗ АЛЛОКАЦИЙ В КАДРЕ)
  // ---------------------------------------------------------------------------
  function mulberry32(seed) {
    let a = seed >>> 0;
    return () => {
      a |= 0;
      a = (a + 0x6d2b79f5) | 0;
      let t = Math.imul(a ^ (a >>> 15), 1 | a);
      t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
      return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
    };
  }
  const rng = mulberry32(20261216);
  const clamp = (x, a, b) => (x < a ? a : x > b ? b : x);
  const smooth = (e0, e1, x) => {
    const t = clamp((x - e0) / (e1 - e0), 0, 1);
    return t * t * (3 - 2 * t);
  };
  const gyroid = (x, y, z) =>
    Math.sin(x) * Math.cos(y) + Math.sin(y) * Math.cos(z) + Math.sin(z) * Math.cos(x);

  // ---------------------------------------------------------------------------
  // 2. АНАТОМИЧЕСКИЕ ЗОНЫ (24 БИЛАТЕРАЛЬНЫХ РЕГИОНА) И ПАЛИТРА ДВУХФОТОННЫХ ИМПУЛЬСОВ
  // ---------------------------------------------------------------------------
  const BASE_REGIONS = [
    { key: 'pfc',   short: 'PFC',  ru: 'Префронтальная кора',    role: 'Планирование и рассуждение', pos: [-0.40,  0.22,  0.98], deep: false, kind: 1 },
    { key: 'pmc',   short: 'PMC',  ru: 'Премоторная кора',       role: 'Подготовка действий',        pos: [-0.46,  0.54,  0.48], deep: false, kind: 0 },
    { key: 'm1',    short: 'M1',   ru: 'Моторная кора',          role: 'Контроль движений',          pos: [-0.50,  0.65,  0.08], deep: false, kind: 0 },
    { key: 's1',    short: 'S1',   ru: 'Соматосенсорная кора',   role: 'Тактильная интеграция',      pos: [-0.50,  0.63, -0.28], deep: false, kind: 0 },
    { key: 'ppc',   short: 'PPC',  ru: 'Теменная ассоциативная', role: 'Внимание и пространство',    pos: [-0.48,  0.46, -0.74], deep: false, kind: 0 },
    { key: 'broca', short: 'Bro',  ru: 'Зона Брока',             role: 'Синтаксис речи и кода',      pos: [-0.74,  0.04,  0.52], deep: false, kind: 1 },
    { key: 'wern',  short: 'Wer',  ru: 'Зона Вернике',           role: 'Семантика и понимание',      pos: [-0.77,  0.04, -0.50], deep: false, kind: 0 },
    { key: 'a1',    short: 'A1',   ru: 'Слуховая кора A1',       role: 'Акустический поток',         pos: [-0.82, -0.09, -0.05], deep: false, kind: 0 },
    { key: 'v1',    short: 'V1',   ru: 'Зрительная кора V1',     role: 'Декодирование образов',      pos: [-0.36,  0.06, -1.12], deep: false, kind: 0 },
    { key: 'limb',  short: 'Hip',  ru: 'Гиппокамп и свод',       role: 'Контекст и долгая память',   pos: [-0.36, -0.20, -0.08], deep: true,  kind: 1 },
    { key: 'thal',  short: 'Thal', ru: 'Таламус',                role: 'Корковый ретранслятор',      pos: [-0.18,  0.02, -0.08], deep: true,  kind: 1 },
    { key: 'cbl',   short: 'Cbl',  ru: 'Мозжечок',               role: 'Точность и синхронизация',   pos: [-0.36, -0.42, -0.68], deep: false, kind: 2 }
  ];

  // Фирменная палитра референса Prism (0: Ice-Cyan exc, 1: Golden-Champagne exec, 2: Soft Amethyst inh)
  const KIND_PAL = [
    { core: [1.00, 1.00, 1.00], mid: [0.46, 0.89, 1.00], tail: [0.15, 0.54, 0.84], css: '#76e2ff' },
    { core: [1.00, 0.98, 0.93], mid: [0.97, 0.78, 0.46], tail: [0.76, 0.45, 0.18], css: '#f6c676' },
    { core: [0.95, 0.93, 1.00], mid: [0.66, 0.58, 0.98], tail: [0.38, 0.31, 0.76], css: '#a894fa' }
  ];

  const N_REG = 24;
  const REGIONS = [];
  const REG_MAP = {};
  for (let h = 0; h < 2; h++) {
    const sign = h === 0 ? 1 : -1;
    const hemi = h === 0 ? 'L' : 'R';
    for (let i = 0; i < 12; i++) {
      const b = BASE_REGIONS[i];
      const idx = REGIONS.length;
      REG_MAP[`${b.key}_${hemi}`] = idx;
      REGIONS.push({
        idx,
        baseIdx: i,
        key: `${b.key}_${hemi}`,
        short: b.short,
        ru: `${b.ru} (${hemi === 'L' ? 'Л' : 'П'})`,
        role: b.role,
        hemi,
        hemiSign: sign,
        kind: b.kind,
        deep: b.deep,
        bx: b.pos[0] * sign,
        by: b.pos[1],
        bz: b.pos[2]
      });
    }
  }

  // SoA состояние нейродинамики Вильсона-Коуэна для 24 регионов (0 GC)
  const regE = new Float32Array(N_REG);
  const regI = new Float32Array(N_REG);
  const regNextE = new Float32Array(N_REG);
  const regNextI = new Float32Array(N_REG);
  const regVMem = new Float32Array(N_REG);
  const regRefrac = new Float32Array(N_REG);
  const regCa = new Float32Array(N_REG);
  const regExt = new Float32Array(N_REG);
  const regOsc = new Float32Array(N_REG);
  const regSig = new Float32Array(N_REG);
  const regSigSmooth = new Float32Array(N_REG);
  const regPosUniform = new Float32Array(N_REG * 3);
  const regScreenX = new Float32Array(N_REG);
  const regScreenY = new Float32Array(N_REG);
  const regScreenZ = new Float32Array(N_REG);
  const regScreenScale = new Float32Array(N_REG);

  for (let i = 0; i < N_REG; i++) {
    regE[i] = 0.16 + rng() * 0.14;
    regI[i] = 0.12 + rng() * 0.08;
    regVMem[i] = rng() * 0.48;
    regRefrac[i] = rng() * 0.22;
    regOsc[i] = rng() * Math.PI * 2;
    regPosUniform[i * 3] = REGIONS[i].bx;
    regPosUniform[i * 3 + 1] = REGIONS[i].by;
    regPosUniform[i * 3 + 2] = REGIONS[i].bz;
  }

  // ---------------------------------------------------------------------------
  // 3. ПРОЦЕДУРНАЯ СКУЛЬПТУРА КОРЫ, МОЗЖЕЧКА, СТВОЛА И ГЛУБОКИХ СТРУКТУР
  // ---------------------------------------------------------------------------
  function majorSulci(xAbs, y, z, lat, med) {
    // 1. Латеральная (Сильвиева) борозда + восходящие ветви зоны Брока
    const sylvY = -0.13 + 0.34 * (-z + 0.14) - 0.14 * (z + 0.06) * (z + 0.06);
    const sylvSpan = z > -0.58 && z < 0.72 ? Math.pow(Math.sin(((z + 0.58) / 1.30) * Math.PI), 0.58) : 0;
    const sylvW = 0.054 + 0.022 * smooth(0.2, 0.62, z);
    const sylv = Math.exp(-Math.pow((y - sylvY) / sylvW, 2)) * sylvSpan * lat;

    const ramiZ = 0.44 + (y + 0.08) * 0.42;
    const ramiSpan = smooth(-0.14, 0.0, y) * (1 - smooth(0.18, 0.34, y));
    const rami = Math.exp(-Math.pow((z - ramiZ) / 0.035, 2)) * ramiSpan * lat * 0.60;

    // 2. Центральная (Роландова) борозда
    const centZ = -0.14 + (0.78 - y) * 0.44 + 0.042 * Math.sin(y * 10.5 + 0.6);
    const centSpan = smooth(0.06, 0.22, y) * (1 - smooth(0.82, 0.94, y));
    const cent = Math.exp(-Math.pow((z - centZ) / 0.040, 2)) * centSpan * (0.35 + 0.65 * lat) * 0.82;

    // 3. Верхняя и нижняя височные борозды
    const stsY = sylvY - 0.185 - 0.024 * Math.sin(z * 6.4);
    const stsSpan = z > -0.68 && z < 0.50 ? Math.pow(Math.sin(((z + 0.68) / 1.18) * Math.PI), 0.7) : 0;
    const sts = Math.exp(-Math.pow((y - stsY) / 0.040, 2)) * stsSpan * lat * 0.74;

    // 4. Верхняя лобная и внутритеменная продольные борозды
    const sfsY = 0.51 + 0.08 * Math.cos(z * 2.5) - 0.16 * Math.max(0, z - 0.35);
    const sfsSpan = smooth(-0.14, 0.18, z) * (1 - smooth(0.88, 1.15, z));
    const sfs = Math.exp(-Math.pow((y - sfsY) / 0.040, 2)) * sfsSpan * lat * 0.52;

    // 5. Теменно-затылочная и шпорная борозды
    const poZ = -0.82 + (0.64 - y) * 0.42 + 0.025 * Math.sin(y * 9.0);
    const po = Math.exp(-Math.pow((z - poZ) / 0.042, 2)) * smooth(0.08, 0.26, y) * (0.45 + 0.55 * lat) * 0.68;

    // 6. Поясная медиальная борозда над мозолистым телом
    const cgR = Math.hypot(z * 0.74, (y - 0.06) * 1.18);
    const cg = Math.exp(-Math.pow((cgR - 0.56) / 0.044, 2)) * smooth(-0.08, 0.16, y) * med * 0.64;

    return clamp(Math.max(sylv, cent * 0.96, sts * 0.96, rami, sfs, po, cg) + 0.18 * (cent * sfs + sylv * sts), 0, 1);
  }

  function cortexGyrusHeight(px, py, pz, hemiSign, lat, med) {
    const sx = px * 6.15 + hemiSign * 1.41;
    const sy = py * 5.75 + 0.38;
    const sz = pz * 6.35 - hemiSign * 0.87;

    const w1x = Math.sin(sy * 1.32 + Math.cos(sz * 1.18));
    const w1y = Math.sin(sz * 1.28 + Math.cos(sx * 1.38));
    const w1z = Math.sin(sx * 1.22 + Math.cos(sy * 1.30));

    const qx = sx + 0.74 * w1x;
    const qy = sy + 0.74 * w1y;
    const qz = sz + 0.74 * w1z;

    const fx = qx + 0.27 * Math.cos(qz * 1.95 - Math.sin(qy * 1.82));
    const fy = qy + 0.27 * Math.cos(qx * 1.92 - Math.sin(qz * 1.88));
    const fz = qz + 0.27 * Math.cos(qy * 2.02 - Math.sin(qx * 1.78));

    const g1 = gyroid(fx * 1.38, fy * 1.38, fz * 1.38) / 1.5;
    const g2 = gyroid(fx * 2.38 + 2.1, fy * 2.38 - 1.7, fz * 2.38 + 0.9) / 1.5;
    const d = Math.abs(g1 * 0.84 + g2 * 0.16);
    const softV = Math.sqrt(d * d + 0.0026) - 0.051;
    const t = clamp(softV / 0.60, 0, 1);
    const dome = 1.0 - Math.pow(1.0 - t, 2.55);

    const micro = Math.abs(gyroid(fx * 4.1 - 0.8, fy * 4.1 + 3.2, fz * 4.1 + 1.4) / 1.5);
    const rawH = dome * (0.91 + 0.09 * smooth(0.0, 0.22, micro));
    const maj = majorSulci(Math.abs(px), py, pz, lat, med);
    return clamp(rawH * (1.0 - maj * 0.94), 0, 1);
  }

  function evalHemisphereMacro(ux, uy, uz, hemiSign) {
    const isMed = ux > 0;
    const lx = isMed ? Math.tanh(ux * 2.55) * 0.092 : ux;
    let x = lx * 0.91 - 0.115;
    let y = uy * 0.78 + 0.155;
    let z = uz * 1.32;

    y += 0.096 * Math.cos((uz + 0.12) * 1.38) - 0.055 * Math.max(0, -uz - 0.15);
    y -= 0.075 * Math.pow(Math.max(0, uz - 0.35), 1.8);
    x *= (1.0 - 0.22 * Math.pow(Math.max(0, uz), 2.05)) * (1.0 - 0.28 * Math.pow(Math.max(0, -uz), 1.95));
    x *= 1.0 - 0.16 * Math.pow(Math.max(0, uy), 2.1);
    x *= 1.0 - 0.28 * Math.pow(Math.max(0, -uy - 0.02), 1.65);

    if (uy < 0.12) {
      const negY = -Math.min(0, uy);
      y += Math.exp(-Math.pow((uz + 0.72) / 0.48, 2)) * negY * 0.39;
      y += Math.exp(-Math.pow((uz - 0.68) / 0.50, 2)) * negY * 0.24;
      const latFactor = smooth(-0.08, -0.68, lx);
      const envY = Math.exp(-Math.pow((uy + 0.42) / 0.34, 2));
      const tempBody = Math.exp(-Math.pow((uz - 0.02) / 0.42, 2)) * envY * latFactor;
      const tempPole = Math.exp(-Math.pow((uz - 0.34) / 0.26, 2)) * Math.exp(-Math.pow((uy + 0.38) / 0.26, 2)) * latFactor;
      x -= tempBody * 0.125 + tempPole * 0.052;
      y -= tempBody * 0.175 + tempPole * 0.086;
      z += tempBody * 0.112 + tempPole * 0.122;
      const insPinch = Math.exp(-Math.pow((uz - 0.50) / 0.18, 2)) * Math.exp(-Math.pow((uy + 0.20) / 0.16, 2)) * latFactor;
      x += insPinch * 0.062;
    }

    const lat = smooth(-0.02, -0.34, lx);
    const med = smooth(0.02, 0.28, ux);
    return { px: x * hemiSign, py: y, pz: z, nx: lx * hemiSign, ny: uy, nz: uz, lat, med };
  }

  function evalHemisphere(ux, uy, uz, hemiSign) {
    const m = evalHemisphereMacro(ux, uy, uz, hemiSign);
    const h = cortexGyrusHeight(m.px, m.py, m.pz, hemiSign, m.lat, m.med);
    const nl = Math.hypot(m.nx, m.ny, m.nz) || 1;
    const snx = m.nx / nl, sny = m.ny / nl, snz = m.nz / nl;
    const amp = 0.026 + m.lat * 0.062;
    const disp = amp * (h - 0.44);
    let x = m.px + snx * disp;
    const y = m.py + sny * disp;
    const z = m.pz + snz * disp;
    const minGap = 0.022;
    if (hemiSign > 0 && x > -minGap) x = -minGap;
    if (hemiSign < 0 && x < minGap) x = minGap;
    // Гладкая макро-нормаль (snx, sny, snz) полностью исключает полигональные ступеньки на сетке!
    return { x, y, z, mx: m.px, my: m.py, mz: m.pz, lx: m.px, ly: m.py, lz: m.pz, groove: 1.0 - h, lat: m.lat };
  }

  function evalCerebellum(ux, uy, uz, hemiSign) {
    const lobeX = -0.255 + ux * 0.365 * (1.0 - 0.20 * Math.abs(uy)) * (1.0 - 0.18 * Math.max(0, -uz));
    const lobeY = -0.378 + uy * 0.222 * (1.0 - 0.14 * Math.max(0, ux)) - 0.035 * Math.pow(uz + 0.1, 2);
    const lobeZ = -0.598 + uz * 0.358 * (1.0 - 0.14 * Math.max(0, ux));
    const notch = Math.exp(-Math.pow((ux - 0.55) / 0.45, 2)) * Math.max(0, uz);
    const bz = lobeZ - notch * 0.10;
    const bx = lobeX * hemiSign;
    const phase = lobeY * 154.0 + Math.sin(Math.abs(bx) * 6.5) * 3.3 - bz * 26.5;
    const s = Math.abs(Math.sin(phase * 0.5));
    const folia = 1.0 - Math.pow(1.0 - clamp((Math.sqrt(s * s + 0.010) - 0.10) / 0.85, 0, 1), 2.05);
    const primaryFiss = Math.exp(-Math.pow((lobeY - (-0.32 - bz * 0.06)) / 0.018, 2));
    const h = folia * (1.0 - primaryFiss * 0.58);
    const disp = 0.0085 * (h - 0.45);
    return {
      x: bx + ux * hemiSign * disp,
      y: lobeY + uy * disp,
      z: bz + uz * disp,
      mx: bx,
      my: lobeY,
      mz: bz,
      lx: bx,
      ly: lobeY,
      lz: bz,
      groove: 1.0 - h,
      lat: 1.0
    };
  }

  function buildCubeSphere(seg, evalFn, partId, hemiSign, outPos, outNorm, outLoc, outMeta, outIdx) {
    const faces = [
      [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
      [[-1, 0, 0], [0, 1, 0], [0, 0, -1]],
      [[0, 1, 0], [0, 0, -1], [1, 0, 0]],
      [[0, -1, 0], [0, 0, 1], [1, 0, 0]],
      [[0, 0, 1], [1, 0, 0], [0, 1, 0]],
      [[0, 0, -1], [-1, 0, 0], [0, 1, 0]]
    ];
    const spherify = (x, y, z) => {
      const x2 = x * x, y2 = y * y, z2 = z * z;
      const sx = x * Math.sqrt(Math.max(0, 1 - y2 * 0.5 - z2 * 0.5 + (y2 * z2) / 3));
      const sy = y * Math.sqrt(Math.max(0, 1 - z2 * 0.5 - x2 * 0.5 + (z2 * x2) / 3));
      const sz = z * Math.sqrt(Math.max(0, 1 - x2 * 0.5 - y2 * 0.5 + (x2 * y2) / 3));
      const l = Math.hypot(sx, sy, sz) || 1;
      return [sx / l, sy / l, sz / l];
    };
    const stride = seg + 1;
    const eps = 0.0075;
    for (let f = 0; f < 6; f++) {
      const [nA, uA, vA] = faces[f];
      const base = outPos.length / 3;
      const dirs = [];
      for (let j = 0; j <= seg; j++) {
        const fv = (j / seg) * 2 - 1;
        for (let i = 0; i <= seg; i++) {
          const fu = (i / seg) * 2 - 1;
          const [ux, uy, uz] = spherify(
            nA[0] + uA[0] * fu + vA[0] * fv,
            nA[1] + uA[1] * fu + vA[1] * fv,
            nA[2] + uA[2] * fu + vA[2] * fv
          );
          dirs.push(ux, uy, uz);
          const p0 = evalFn(ux, uy, uz);
          let tx = Math.abs(uy) < 0.9 ? uz : 1;
          let ty = 0;
          let tz = Math.abs(uy) < 0.9 ? -ux : 0;
          const tl = Math.hypot(tx, ty, tz) || 1;
          tx /= tl; ty /= tl; tz /= tl;
          const bx = uy * tz - uz * ty, by = uz * tx - ux * tz, bz = ux * ty - uy * tx;

          const u1l = Math.hypot(ux + tx * eps, uy + ty * eps, uz + tz * eps);
          const p1 = evalFn((ux + tx * eps) / u1l, (uy + ty * eps) / u1l, (uz + tz * eps) / u1l);
          const u2l = Math.hypot(ux + bx * eps, uy + by * eps, uz + bz * eps);
          const p2 = evalFn((ux + bx * eps) / u2l, (uy + by * eps) / u2l, (uz + bz * eps) / u2l);

          const p0x = p0.mx ?? p0.x, p0y = p0.my ?? p0.y, p0z = p0.mz ?? p0.z;
          const d1x = (p1.mx ?? p1.x) - p0x, d1y = (p1.my ?? p1.y) - p0y, d1z = (p1.mz ?? p1.z) - p0z;
          const d2x = (p2.mx ?? p2.x) - p0x, d2y = (p2.my ?? p2.y) - p0y, d2z = (p2.mz ?? p2.z) - p0z;
          let nx = d1y * d2z - d1z * d2y;
          let ny = d1z * d2x - d1x * d2z;
          let nz = d1x * d2y - d1y * d2x;
          const refX = ux * (hemiSign === 0 ? 1 : hemiSign);
          if (nx * refX + ny * uy + nz * uz < 0) { nx = -nx; ny = -ny; nz = -nz; }
          const nl = Math.hypot(nx, ny, nz) || 1;

          outPos.push(p0.x, p0.y, p0.z);
          outNorm.push(nx / nl, ny / nl, nz / nl);
          outLoc.push(p0.lx, p0.ly, p0.lz);
          outMeta.push(hemiSign, p0.groove, partId, p0.lat);
        }
      }
      const mid = (seg >> 1) * stride + (seg >> 1);
      const iA = base + mid, iB = iA + 1, iC = iA + stride;
      const ax = outPos[iA * 3], ay = outPos[iA * 3 + 1], az = outPos[iA * 3 + 2];
      const e1x = outPos[iB * 3] - ax, e1y = outPos[iB * 3 + 1] - ay, e1z = outPos[iB * 3 + 2] - az;
      const e2x = outPos[iC * 3] - ax, e2y = outPos[iC * 3 + 1] - ay, e2z = outPos[iC * 3 + 2] - az;
      const cx = e1y * e2z - e1z * e2y, cy = e1z * e2x - e1x * e2z, cz = e1x * e2y - e1y * e2x;
      const outRefX = dirs[mid * 3] * (hemiSign === 0 ? 1 : hemiSign);
      const flip = cx * outRefX + cy * dirs[mid * 3 + 1] + cz * dirs[mid * 3 + 2] < 0;
      for (let j = 0; j < seg; j++) {
        for (let i = 0; i < seg; i++) {
          const p00 = base + j * stride + i, p10 = p00 + 1, p01 = p00 + stride, p11 = p01 + 1;
          if (flip) outIdx.push(p00, p01, p10, p10, p01, p11);
          else outIdx.push(p00, p10, p01, p10, p11, p01);
        }
      }
    }
  }

  function buildParamGrid(nu, nv, evalFn, partId, hemiSign, outPos, outNorm, outLoc, outMeta, outIdx) {
    const base = outPos.length / 3;
    const stride = nv + 1;
    const eps = 0.004;
    for (let iu = 0; iu <= nu; iu++) {
      const u = iu / nu;
      for (let iv = 0; iv <= nv; iv++) {
        const v = iv / nv;
        const p0 = evalFn(u, v);
        const puA = evalFn(Math.max(0, u - eps), v), puB = evalFn(Math.min(1, u + eps), v);
        const pvA = evalFn(u, (v - eps + 1) % 1), pvB = evalFn(u, (v + eps) % 1);
        const dux = puB.x - puA.x, duy = puB.y - puA.y, duz = puB.z - puA.z;
        const dvx = pvB.x - pvA.x, dvy = pvB.y - pvA.y, dvz = pvB.z - pvA.z;
        let nx = duy * dvz - duz * dvy;
        let ny = duz * dvx - dux * dvz;
        let nz = dux * dvy - duy * dvx;
        if (p0.outX !== undefined && nx * p0.outX + ny * p0.outY + nz * p0.outZ < 0) {
          nx = -nx; ny = -ny; nz = -nz;
        }
        const nl = Math.hypot(nx, ny, nz) || 1;
        outPos.push(p0.x, p0.y, p0.z);
        outNorm.push(nx / nl, ny / nl, nz / nl);
        outLoc.push(p0.lx ?? p0.x, p0.ly ?? p0.y, p0.lz ?? p0.z);
        outMeta.push(hemiSign, p0.groove ?? 0.2, partId, p0.lat ?? 1.0);
      }
    }
    const mu = Math.max(1, nu >> 1), mv = Math.max(1, nv >> 1);
    const iA = base + mu * stride + mv, iB = iA + stride, iC = iA + 1;
    const ax = outPos[iA * 3], ay = outPos[iA * 3 + 1], az = outPos[iA * 3 + 2];
    const e1x = outPos[iB * 3] - ax, e1y = outPos[iB * 3 + 1] - ay, e1z = outPos[iB * 3 + 2] - az;
    const e2x = outPos[iC * 3] - ax, e2y = outPos[iC * 3 + 1] - ay, e2z = outPos[iC * 3 + 2] - az;
    const cx = e1y * e2z - e1z * e2y, cy = e1z * e2x - e1x * e2z, cz = e1x * e2y - e1y * e2x;
    const flip = cx * outNorm[iA * 3] + cy * outNorm[iA * 3 + 1] + cz * outNorm[iA * 3 + 2] < 0;
    for (let iu = 0; iu < nu; iu++) {
      for (let iv = 0; iv < nv; iv++) {
        const i00 = base + iu * stride + iv, i10 = i00 + stride, i01 = i00 + 1, i11 = i10 + 1;
        if (flip) outIdx.push(i00, i01, i10, i10, i01, i11);
        else outIdx.push(i00, i10, i01, i10, i11, i01);
      }
    }
  }

  // ---------------------------------------------------------------------------
  // 4. ГРАФ БЕЛОГО ВЕЩЕСТВА (DTI ТРАКТЫ В ПЛОСКОМ Float32Array) И O(1) ПУЛЫ ИМПУЛЬСОВ
  // ---------------------------------------------------------------------------
  const EDGE_DEFS = [
    // Продольные и ассоциативные пучки внутри каждого полушария
    ['pfc', 'pmc', 0.88, 'slf'], ['pmc', 'm1', 0.92, 'slf'], ['m1', 's1', 0.94, 'slf'],
    ['s1', 'ppc', 0.86, 'slf'], ['ppc', 'v1', 0.84, 'slf'], ['pfc', 'broca', 0.90, 'arcuate'],
    ['broca', 'wern', 0.95, 'arcuate'], ['wern', 'a1', 0.89, 'arcuate'], ['wern', 'ppc', 0.84, 'arcuate'],
    ['wern', 'v1', 0.78, 'ilf'], ['a1', 'limb', 0.76, 'ilf'], ['pfc', 'limb', 0.82, 'uncinate'],
    // Таламокортикальная лучистость (corona radiata) и мозжечковые петли
    ['thal', 'pfc', 0.94, 'deep'], ['thal', 'm1', 0.92, 'deep'], ['thal', 's1', 0.90, 'deep'],
    ['thal', 'ppc', 0.86, 'deep'], ['thal', 'v1', 0.88, 'deep'], ['thal', 'a1', 0.84, 'deep'],
    ['thal', 'limb', 0.89, 'deep'], ['thal', 'cbl', 0.86, 'deep'], ['cbl', 'm1', 0.80, 'deep']
  ];

  const CURVE_PTS = 32; // Плавные органические 3D-пучки белого вещества
  const STRANDS_PER_EDGE = 3;
  const EDGES = [];
  const OUT_ADJ = Array.from({ length: N_REG }, () => []);
  const IN_ADJ = Array.from({ length: N_REG }, () => []);
  const curveCoords = []; // Плоский массив [x, y, z, hemiSign]

  function addTractEdge(from, to, weight, archType) {
    const rf = REGIONS[from], rt = REGIONS[to];
    const edgeIdx = EDGES.length;
    const strandOffsets = [];

    for (let s = 0; s < STRANDS_PER_EDGE; s++) {
      const startFloat = curveCoords.length;
      strandOffsets.push(startFloat);
      const spread = (s - 1) * 0.032;
      const spreadY = ((s % 2) - 0.5) * 0.028;
      const phaseSeed = edgeIdx * 1.7 + s * 2.1;

      let mx = (rf.bx + rt.bx) * 0.5;
      let my = (rf.by + rt.by) * 0.5;
      let mz = (rf.bz + rt.bz) * 0.5;

      if (archType === 'callosum') {
        mx *= 0.10;
        my = Math.max(0.26, my * 0.48 + 0.24) + spreadY;
        mz = clamp(mz * 0.65, -0.56, 0.56) + spread;
      } else if (archType === 'arcuate') {
        mx = mx * 0.84 + rf.hemiSign * (-0.07 + spread * 0.5);
        my += 0.18 + spreadY;
        mz -= 0.05;
      } else if (archType === 'deep') {
        mx = mx * 0.75 + spread * 0.45;
        my += 0.07 + spreadY;
        mz += spread * 0.35;
      } else {
        mx = mx * 0.80 + spread * 0.45;
        my += 0.10 + spreadY;
      }

      for (let p = 0; p < CURVE_PTS; p++) {
        const t = p / (CURVE_PTS - 1);
        const it = 1 - t;
        const env = Math.sin(t * Math.PI);
        const waveX = Math.sin(t * 7.2 + phaseSeed) * 0.014 * env;
        const waveY = Math.cos(t * 6.4 + phaseSeed * 1.3) * 0.014 * env;
        const x = it * it * rf.bx + 2 * it * t * mx + t * t * rt.bx + waveX;
        const y = it * it * rf.by + 2 * it * t * my + t * t * rt.by + waveY;
        const z = it * it * rf.bz + 2 * it * t * mz + t * t * rt.bz;
        const hs = archType === 'callosum' ? (t < 0.5 ? rf.hemiSign : rt.hemiSign) : rf.hemiSign;
        curveCoords.push(x, y, z, hs);
      }
    }

    const edge = {
      idx: edgeIdx,
      from,
      to,
      weight,
      archType,
      strandOffsets,
      cooldown: 0,
      delaySteps: Math.max(2, Math.min(24, Math.round(Math.hypot(rf.bx - rt.bx, rf.by - rt.by, rf.bz - rt.bz) * 14)))
    };
    EDGES.push(edge);
    OUT_ADJ[from].push(edge);
    OUT_ADJ[to].push(edge);
    IN_ADJ[to].push({ from, weight, delaySteps: edge.delaySteps });
    IN_ADJ[from].push({ from: to, weight: weight * 0.85, delaySteps: edge.delaySteps });
  }

  for (const hemi of ['L', 'R']) {
    for (const [a, b, w, arch] of EDGE_DEFS) {
      addTractEdge(REG_MAP[`${a}_${hemi}`], REG_MAP[`${b}_${hemi}`], w, arch);
    }
  }
  // Комиссуральные волокна мозолистого тела между левым и правым полушариями
  for (const k of ['pfc', 'pmc', 'm1', 'ppc', 'v1', 'broca', 'wern', 'thal']) {
    addTractEdge(REG_MAP[`${k}_L`], REG_MAP[`${k}_R`], 0.86, 'callosum');
  }
  const CURVE_BUF = new Float32Array(curveCoords);

  // Быстрая выборка точки на 3D-кривой без единой аллокации (пишет в outVec3)
  const tmpVecA = new Float32Array(3);
  const tmpVecB = new Float32Array(3);
  function sampleCurveInto(baseOffset, rev, tNorm, splitOffset, out) {
    const n = CURVE_PTS - 1;
    const u = clamp(rev ? 1 - tNorm : tNorm, 0, 1) * n;
    const k = Math.min(n - 1, u | 0);
    const f = u - k;
    const i0 = baseOffset + k * 4;
    const i1 = i0 + 4;
    const hs = CURVE_BUF[i0 + 3] + (CURVE_BUF[i1 + 3] - CURVE_BUF[i0 + 3]) * f;
    out[0] = CURVE_BUF[i0] + (CURVE_BUF[i1] - CURVE_BUF[i0]) * f - hs * splitOffset;
    out[1] = CURVE_BUF[i0 + 1] + (CURVE_BUF[i1 + 1] - CURVE_BUF[i0 + 1]) * f;
    out[2] = CURVE_BUF[i0 + 2] + (CURVE_BUF[i1 + 2] - CURVE_BUF[i0 + 2]) * f;
  }

  // O(1) SoA пул потенциалов действия (MAX_PULSES = 180)
  const MAX_PULSES = 180;
  let pulseCount = 0;
  const pCurveOff = new Int32Array(MAX_PULSES);
  const pToReg = new Int32Array(MAX_PULSES);
  const pRev = new Uint8Array(MAX_PULSES);
  const pKind = new Uint8Array(MAX_PULSES);
  const pEvoked = new Uint8Array(MAX_PULSES);
  const pHop = new Uint8Array(MAX_PULSES);
  const pT = new Float32Array(MAX_PULSES);
  const pSpeed = new Float32Array(MAX_PULSES);
  const pTail = new Float32Array(MAX_PULSES);
  const pStrength = new Float32Array(MAX_PULSES);
  const pNodes = new Float32Array(MAX_PULSES);

  // O(1) SoA пул синаптической очереди
  const MAX_SYN = 160;
  let synCount = 0;
  const synTo = new Int32Array(MAX_SYN);
  const synKind = new Uint8Array(MAX_SYN);
  const synEvoked = new Uint8Array(MAX_SYN);
  const synHop = new Uint8Array(MAX_SYN);
  const synAmp = new Float32Array(MAX_SYN);
  const synDelay = new Float32Array(MAX_SYN);

  // O(1) SoA пул колец стимуляции
  const MAX_RIPPLES = 16;
  let rippleCount = 0;
  const ripReg = new Int32Array(MAX_RIPPLES);
  const ripKind = new Uint8Array(MAX_RIPPLES);
  const ripAge = new Float32Array(MAX_RIPPLES);

  const HIST_LEN = 32;
  const eHistory = new Float32Array(HIST_LEN * N_REG);
  let histHead = 0;

  let recentSpawns = 0;
  function spawnPulse(edge, fromIdx, strength, evoked, initT, hop, kindId) {
    let slot = pulseCount;
    if (slot >= MAX_PULSES) {
      slot = (rng() * MAX_PULSES) | 0; // Перезапись случайного слота за O(1) без shift()
    } else {
      pulseCount++;
    }
    const strand = (rng() * STRANDS_PER_EDGE) | 0;
    const rev = edge.from === fromIdx ? 0 : 1;
    const toIdx = rev ? edge.from : edge.to;
    pCurveOff[slot] = edge.strandOffsets[strand];
    pToReg[slot] = toIdx;
    pRev[slot] = rev;
    pKind[slot] = kindId;
    pEvoked[slot] = evoked ? 1 : 0;
    pHop[slot] = hop;
    pT[slot] = initT;
    pSpeed[slot] = (edge.archType === 'callosum' ? 0.56 : 0.66) * (0.86 + rng() * 0.30);
    pTail[slot] = clamp(0.22 + (evoked ? 0.08 : 0.03) + rng() * 0.05, 0.20, 0.38);
    pStrength[slot] = clamp(strength, 0.35, 1.45);
    pNodes[slot] = 6 + ((rng() * 4) | 0);
    recentSpawns++;
  }

  function dispatchVolley(fromIdx, strength, evoked, hop) {
    const outs = OUT_ADJ[fromIdx];
    const len = outs.length;
    if (!len) return;
    const fan = evoked ? (hop === 0 ? 4 : 2) : (aiBusy ? 3 : 2);
    const baseKind = REGIONS[fromIdx].kind;
    let sent = 0;
    const offset = (rng() * len) | 0;
    // Линейный проход O(deg) без аллокации массивов и без .sort()
    for (let k = 0; k < len && sent < fan; k++) {
      const e = outs[(offset + k) % len];
      if (!evoked && e.cooldown > 0) continue;
      if (!evoked && rng() > e.weight * 0.85) continue;
      let kind = baseKind;
      const r = rng();
      if (e.archType === 'arcuate' || e.archType === 'callosum') kind = r < 0.48 ? 1 : 0;
      else if (r < 0.14) kind = 2;
      else if (r < 0.36) kind = 1;
      spawnPulse(e, fromIdx, strength * (0.82 + rng() * 0.30), evoked, 0, hop, kind);
      e.cooldown = evoked ? 0.12 : (aiBusy ? 0.22 : 0.38);
      sent++;
    }
  }

  // ---------------------------------------------------------------------------
  // 5. ТРЕКИНГ ВСЕХ РЕСУРСОВ WEBGL2 ДЛЯ ЧИСТОГО DISPOSE()
  // ---------------------------------------------------------------------------
  const glBuffers = [];
  const glVaos = [];
  const glPrograms = [];
  const glTextures = [];
  const glFbos = [];
  const glRbos = [];
  const timers = new Set();

  function trackBuf(data, target = gl.ARRAY_BUFFER, usage = gl.STATIC_DRAW) {
    const b = gl.createBuffer();
    glBuffers.push(b);
    gl.bindBuffer(target, b);
    gl.bufferData(target, data, usage);
    return b;
  }

  function compileProgram(vsSrc, fsSrc) {
    const mk = (type, src) => {
      const s = gl.createShader(type);
      gl.shaderSource(s, src);
      gl.compileShader(s);
      if (!gl.getShaderParameter(s, gl.COMPILE_STATUS)) {
        const log = gl.getShaderInfoLog(s);
        gl.deleteShader(s);
        throw new Error('Ошибка компиляции GLSL: ' + log);
      }
      return s;
    };
    const vs = mk(gl.VERTEX_SHADER, vsSrc);
    const fs = mk(gl.FRAGMENT_SHADER, fsSrc);
    const p = gl.createProgram();
    gl.attachShader(p, vs);
    gl.attachShader(p, fs);
    gl.linkProgram(p);
    gl.deleteShader(vs);
    gl.deleteShader(fs);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
      const log = gl.getProgramInfoLog(p);
      gl.deleteProgram(p);
      throw new Error('Ошибка линковки GLSL: ' + log);
    }
    glPrograms.push(p);
    return p;
  }

  function createMeshVAO(pos, norm, loc, meta, idx) {
    const vao = gl.createVertexArray();
    glVaos.push(vao);
    gl.bindVertexArray(vao);

    trackBuf(new Float32Array(pos));
    gl.enableVertexAttribArray(0);
    gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 0, 0);

    trackBuf(new Float32Array(norm));
    gl.enableVertexAttribArray(1);
    gl.vertexAttribPointer(1, 3, gl.FLOAT, false, 0, 0);

    trackBuf(new Float32Array(loc));
    gl.enableVertexAttribArray(2);
    gl.vertexAttribPointer(2, 3, gl.FLOAT, false, 0, 0);

    trackBuf(new Float32Array(meta));
    gl.enableVertexAttribArray(3);
    gl.vertexAttribPointer(3, 4, gl.FLOAT, false, 0, 0);

    trackBuf(new Uint32Array(idx), gl.ELEMENT_ARRAY_BUFFER);
    gl.bindVertexArray(null);
    return { vao, count: idx.length, tris: (idx.length / 3) | 0 };
  }

  // Построение высокодетализированной геометрии (seg=44 для идеального силуэта извилин)
  const sPos = [], sNorm = [], sLoc = [], sMeta = [], sIdx = [];
  buildCubeSphere(44, (ux, uy, uz) => evalHemisphere(ux, uy, uz,  1), 0,  1, sPos, sNorm, sLoc, sMeta, sIdx);
  buildCubeSphere(44, (ux, uy, uz) => evalHemisphere(ux, uy, uz, -1), 0, -1, sPos, sNorm, sLoc, sMeta, sIdx);
  buildCubeSphere(22, (ux, uy, uz) => evalCerebellum(ux, uy, uz,  1), 1,  1, sPos, sNorm, sLoc, sMeta, sIdx);
  buildCubeSphere(22, (ux, uy, uz) => evalCerebellum(ux, uy, uz, -1), 1, -1, sPos, sNorm, sLoc, sMeta, sIdx);
  // Ствол мозга: ножки среднего мозга -> рельефный Варолиев мост -> продолговатый мозг
  buildParamGrid(40, 36, (u, v) => {
    const ph = v * Math.PI * 2;
    const y = -0.05 - u * 0.90;
    const cp = Math.cos(ph), sp = Math.sin(ph);
    const pons = Math.exp(-Math.pow((u - 0.30) / 0.16, 2));
    const midFlare = Math.exp(-Math.pow(u / 0.16, 2));
    const olive = Math.exp(-Math.pow((u - 0.62) / 0.11, 2)) * Math.max(0, Math.cos(ph * 2 - 0.8)) * 0.018;
    const rx = 0.155 - u * 0.068 + pons * 0.106 + midFlare * 0.055 + olive;
    const rz = 0.145 - u * 0.062 + pons * 0.120 + midFlare * 0.036;
    const zShift = -0.18 - u * 0.14 + pons * 0.074;
    const bulge = sp > 0 ? pons * 0.064 * sp : 0;
    return { x: cp * rx, y, z: zShift + bulge + sp * rz, outX: cp, outY: 0, outZ: sp, groove: 0.24 + 0.24 * Math.sin(u * 28), lat: 1 };
  }, 2, 0, sPos, sNorm, sLoc, sMeta, sIdx);
  const shellMesh = createMeshVAO(sPos, sNorm, sLoc, sMeta, sIdx);

  // Внутренняя анатомия: мозолистое тело, парный таламус, свод/гиппокамп и хвостатое ядро
  const iPos = [], iNorm = [], iLoc = [], iMeta = [], iIdx = [];
  buildParamGrid(46, 26, (u, v) => {
    const t = u * 2 - 1;
    const ph = v * Math.PI * 2;
    const archY = 0.298 - t * t * 0.215 - (t > 0.72 ? Math.pow((t - 0.72) / 0.28, 2) * 0.082 : 0);
    const archZ = t * 0.60;
    const thick = 0.048 + 0.035 * Math.pow(Math.abs(t), 2.1);
    const width = 0.20 - 0.04 * Math.abs(t);
    const cp = Math.cos(ph), sp = Math.sin(ph);
    return { x: cp * width, y: archY + sp * thick, z: archZ + sp * thick * 0.35 * t, outX: cp, outY: sp, outZ: 0, groove: 0.15, lat: 1 };
  }, 3, 0, iPos, iNorm, iLoc, iMeta, iIdx);

  for (const hs of [1, -1]) {
    // Таламус
    buildParamGrid(24, 24, (u, v) => {
      const th = u * Math.PI, ph = v * Math.PI * 2;
      const sx = Math.sin(th) * Math.cos(ph), sy = Math.cos(th), sz = Math.sin(th) * Math.sin(ph);
      return { x: (-0.175 + sx * 0.135) * hs, y: 0.02 + sy * 0.126, z: -0.09 + sz * 0.252, outX: sx * hs, outY: sy, outZ: sz, groove: 0.18, lat: 1 };
    }, 4, hs, iPos, iNorm, iLoc, iMeta, iIdx);
    // Свод и гиппокамп (C-дуга)
    buildParamGrid(32, 18, (u, v) => {
      const ang = -0.62 + u * 3.12, ph = v * Math.PI * 2;
      const rad = u < 0.24 ? 0.094 : 0.052 * (1 - 0.32 * u);
      const cx0 = (-0.33 + 0.13 * Math.sin(u * Math.PI)) * hs;
      const cy0 = -0.04 - Math.sin(ang) * 0.232;
      const cz0 = -0.09 + Math.cos(ang) * 0.302;
      const cp = Math.cos(ph), sp = Math.sin(ph);
      const ox = cp * hs, oy = sp * Math.cos(ang), oz = sp * Math.sin(ang);
      return { x: cx0 + ox * rad, y: cy0 + oy * rad, z: cz0 + oz * rad, outX: ox, outY: oy, outZ: oz, groove: 0.20, lat: 1 };
    }, 4, hs, iPos, iNorm, iLoc, iMeta, iIdx);
  }
  const innerMesh = createMeshVAO(iPos, iNorm, iLoc, iMeta, iIdx);

  // 420 микронейронов (пирамидные и клетки Пуркинье) в плоских типизированных массивах
  const N_NEURONS = 420;
  const nrX = new Float32Array(N_NEURONS);
  const nrY = new Float32Array(N_NEURONS);
  const nrZ = new Float32Array(N_NEURONS);
  const nrHemi = new Float32Array(N_NEURONS);
  const nrPhase = new Float32Array(N_NEURONS);
  const nrSpeed = new Float32Array(N_NEURONS);
  const nrAmp = new Float32Array(N_NEURONS);
  const nrSize = new Float32Array(N_NEURONS);
  const nrReg0 = new Uint8Array(N_NEURONS);
  const nrKind = new Uint8Array(N_NEURONS);
  const nrDend = new Float32Array(N_NEURONS * 6); // 2 дендритных отростка на сому

  for (let i = 0; i < N_NEURONS; i++) {
    const hs = i & 1 ? 1 : -1;
    const th = Math.acos(2 * rng() - 1), ph = rng() * Math.PI * 2;
    const ux = Math.sin(th) * Math.cos(ph), uy = Math.cos(th), uz = Math.sin(th) * Math.sin(ph);
    const isCortex = i < 364;
    const surf = isCortex ? evalHemisphereMacro(ux, uy, uz, hs) : evalCerebellum(ux, uy, uz, hs);
    const depth = isCortex ? 0.60 + rng() * 0.27 : 0.54 + rng() * 0.28;
    const cxRef = -0.34 * hs, cyRef = isCortex ? 0.08 : -0.44, czRef = isCortex ? -0.04 : -0.66;
    const sx = surf.px !== undefined ? surf.px : surf.x;
    const sy = surf.py !== undefined ? surf.py : surf.y;
    const sz = surf.pz !== undefined ? surf.pz : surf.z;
    nrX[i] = cxRef + (sx - cxRef) * depth;
    nrY[i] = cyRef + (sy - cyRef) * depth;
    nrZ[i] = czRef + (sz - czRef) * depth;
    nrHemi[i] = hs;
    nrPhase[i] = rng() * Math.PI * 2;
    nrSpeed[i] = 0.55 + rng() * 0.85;
    nrAmp[i] = 0.007 + rng() * 0.010;
    nrSize[i] = 2.0 + rng() * 2.8;
    nrKind[i] = rng() < 0.26 ? 1 : rng() < 0.44 ? 2 : 0;

    // Привязка к ближайшей анатомической зоне этого полушария
    let bestR = hs > 0 ? 0 : 12, bestD = 1e9;
    const startR = hs > 0 ? 0 : 12;
    for (let r = startR; r < startR + 12; r++) {
      const dx = nrX[i] - REGIONS[r].bx, dy = nrY[i] - REGIONS[r].by, dz = nrZ[i] - REGIONS[r].bz;
      const d2 = dx * dx + dy * dy + dz * dz;
      if (d2 < bestD) { bestD = d2; bestR = r; }
    }
    nrReg0[i] = bestR;

    for (let d = 0; d < 2; d++) {
      const dth = rng() * Math.PI * 2, dph = (rng() - 0.5) * Math.PI;
      const len = 0.038 + rng() * 0.052;
      const o = i * 6 + d * 3;
      nrDend[o] = Math.cos(dth) * Math.cos(dph) * len;
      nrDend[o + 1] = Math.sin(dph) * len;
      nrDend[o + 2] = Math.sin(dth) * Math.cos(dph) * len;
    }
  }

  // ---------------------------------------------------------------------------
  // 6. ШЕЙДЕРЫ PBR SMOKED-GLASS + SCREEN-SPACE REFRACTION FBO + WET CLEARCOAT
  // ---------------------------------------------------------------------------
  const emptyVao = gl.createVertexArray();
  glVaos.push(emptyVao);

  // Фон студийного обсидиана
  const bgProg = compileProgram(
    `#version 300 es
    out vec2 vUv;
    void main() {
      vec2 p = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);
      vUv = p * 0.5 + 0.5;
      gl_Position = vec4(p, 0.999, 1.0);
    }`,
    `#version 300 es
    precision highp float;
    in vec2 vUv;
    uniform float uAspect;
    uniform float uBusy;
    uniform float uTissue;
    out vec4 fragColor;
    void main() {
      vec2 d = (vUv - vec2(0.5, 0.505)) * vec2(uAspect, 1.0);
      float r = length(d);
      vec3 baseCol = mix(vec3(0.016, 0.025, 0.044), vec3(0.022, 0.018, 0.018), uTissue * 0.65);
      vec3 col = mix(baseCol, vec3(0.001, 0.002, 0.005), smoothstep(0.0, 0.66, r));
      col = mix(col, vec3(0.0), smoothstep(0.56, 1.02, r));
      float halo = exp(-r * r * 6.5) * (0.042 + uBusy * 0.036);
      col += mix(vec3(0.20, 0.54, 0.90), vec3(0.75, 0.54, 0.42), uTissue) * halo;
      fragColor = vec4(col, 1.0);
    }`
  );

  // Внутреннее биолюминесцентное ядро таламуса (точно по референсу GLASS_SRC.png: глубокий бирюзово-сапфировый свет без засветки)
  const orbProg = compileProgram(
    `#version 300 es
    uniform vec2 uCenter;
    uniform vec2 uSize;
    out vec2 vUv;
    void main() {
      int id = gl_VertexID;
      vec2 q = vec2((id == 1 || id == 3 || id == 4) ? 1.0 : -1.0, (id == 2 || id == 4 || id == 5) ? 1.0 : -1.0);
      vUv = q;
      gl_Position = vec4(uCenter + q * uSize, 0.0, 1.0);
    }`,
    `#version 300 es
    precision highp float;
    in vec2 vUv;
    uniform float uEnergy;
    uniform float uTime;
    uniform float uAlphaScale;
    out vec4 fragColor;
    void main() {
      float r = length(vUv);
      if (r >= 1.0) discard;
      float falloff = 1.0 - smoothstep(0.10, 1.0, r);
      float breath = 0.92 + 0.08 * sin(uTime * 1.85);
      float c1 = exp(-r * r * 7.2);
      vec2 d2 = vUv - vec2(0.16, -0.08);
      vec2 d3 = vUv + vec2(0.18, 0.14);
      float c2 = exp(-dot(d2, d2) * 9.5);
      float c3 = exp(-dot(d3, d3) * 11.5);
      vec3 col = vec3(0.08, 0.62, 0.76) * c1 * 0.34
               + vec3(0.24, 0.22, 0.82) * c2 * 0.30
               + vec3(0.86, 0.58, 0.22) * c3 * 0.15;
      col *= (0.72 + uEnergy * 0.48) * breath * falloff * uAlphaScale;
      fragColor = vec4(col, 0.0);
    }`
  );

  // Главный PBR шейдер мозга:
  // ВНИМАНИЕ (/perf): 24-зонный гауссов расчёт кальция и макро-борозд вынесен в ВЕРШИННЫЙ шейдер (vAct, vActTint, vMaj),
  // а на передней оболочке (uPass == 3) работает попиксельный аналитический градиент извилин + экранное преломление FBO!
  const brainProg = compileProgram(
    `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 aPos;
    layout(location = 1) in vec3 aNorm;
    layout(location = 2) in vec3 aLocal;
    layout(location = 3) in vec4 aMeta; // x=hemiSign, y=groove, z=partId, w=latMask

    uniform mat4 uProj;
    uniform vec2 uYawCS;
    uniform vec2 uPitchCS;
    uniform float uSplit;
    uniform vec3 uRegPos[24];
    uniform float uRegSig[24];

    out vec3 vCamPos;
    out vec3 vCamNorm;
    out vec3 vLocal;
    out vec4 vMeta;
    out float vAct;
    out vec3 vActTint;
    out float vMajSulcus;

    vec3 rotCam(vec3 p) {
      float rx = p.x * uYawCS.x + p.z * uYawCS.y;
      float rz0 = -p.x * uYawCS.y + p.z * uYawCS.x;
      float ry = p.y * uPitchCS.x - rz0 * uPitchCS.y;
      float rz = p.y * uPitchCS.y + rz0 * uPitchCS.x;
      return vec3(rx, ry, rz);
    }

    float majorSulciVert(vec3 p, float lat, float med) {
      float z = p.z, y = p.y;
      float sylvY = -0.13 + 0.34 * (-z + 0.14) - 0.14 * (z + 0.06) * (z + 0.06);
      float sylvT = clamp((z + 0.58) / 1.30, 0.0, 1.0);
      float sylvSpan = (z > -0.58 && z < 0.72) ? pow(sin(sylvT * 3.14159265), 0.58) : 0.0;
      float sylvW = 0.054 + 0.022 * smoothstep(0.2, 0.62, z);
      float sylv = exp(-pow((y - sylvY) / sylvW, 2.0)) * sylvSpan * lat;

      float ramiZ = 0.44 + (y + 0.08) * 0.42;
      float ramiSpan = smoothstep(-0.14, 0.0, y) * (1.0 - smoothstep(0.18, 0.34, y));
      float rami = exp(-pow((z - ramiZ) / 0.035, 2.0)) * ramiSpan * lat * 0.60;

      float centZ = -0.14 + (0.78 - y) * 0.44 + 0.042 * sin(y * 10.5 + 0.6);
      float centSpan = smoothstep(0.06, 0.22, y) * (1.0 - smoothstep(0.82, 0.94, y));
      float cent = exp(-pow((z - centZ) / 0.040, 2.0)) * centSpan * (0.35 + 0.65 * lat) * 0.82;

      float stsY = sylvY - 0.185 - 0.024 * sin(z * 6.4);
      float stsT = clamp((z + 0.68) / 1.18, 0.0, 1.0);
      float stsSpan = (z > -0.68 && z < 0.50) ? pow(sin(stsT * 3.14159265), 0.7) : 0.0;
      float sts = exp(-pow((y - stsY) / 0.040, 2.0)) * stsSpan * lat * 0.74;

      float sfsY = 0.51 + 0.08 * cos(z * 2.5) - 0.16 * max(0.0, z - 0.35);
      float sfsSpan = smoothstep(-0.14, 0.18, z) * (1.0 - smoothstep(0.88, 1.15, z));
      float sfs = exp(-pow((y - sfsY) / 0.040, 2.0)) * sfsSpan * lat * 0.52;

      float poZ = -0.82 + (0.64 - y) * 0.42 + 0.025 * sin(y * 9.0);
      float po = exp(-pow((z - poZ) / 0.042, 2.0)) * smoothstep(0.08, 0.26, y) * (0.45 + 0.55 * lat) * 0.68;

      float cgR = length(vec2(z * 0.74, (y - 0.06) * 1.18));
      float cg = exp(-pow((cgR - 0.56) / 0.044, 2.0)) * smoothstep(-0.08, 0.16, y) * med * 0.64;

      return clamp(max(max(sylv, max(cent, sts) * 0.96), max(max(rami, sfs), max(po, cg))) + 0.18 * (cent * sfs + sylv * sts), 0.0, 1.0);
    }

    void main() {
      vec3 worldPos = vec3(aPos.x - aMeta.x * uSplit, aPos.y, aPos.z);
      vec3 cp = rotCam(worldPos);
      vCamPos = cp;
      vCamNorm = normalize(rotCam(aNorm));
      vLocal = aLocal;
      vMeta = aMeta;
      vMajSulcus = (aMeta.z < 0.5) ? majorSulciVert(aLocal, aMeta.w, 1.0 - aMeta.w) : 0.0;

      float act = 0.0;
      float actWarm = 0.0;
      float actInh = 0.0;
      for (int i = 0; i < 24; i++) {
        float s0 = uRegSig[i];
        if (s0 < 0.04) continue;
        vec3 dp = aLocal - uRegPos[i];
        float d2 = dot(dp, dp);
        if (d2 > 1.2) continue;
        float w = exp(-d2 * 6.2) * s0;
        act += w;
        int bi = i % 12;
        if (bi == 0 || bi == 5 || bi == 9 || bi == 10) actWarm += w;
        if (bi == 11) actInh += w;
      }
      vAct = clamp(act, 0.0, 1.4);
      vec3 tint = mix(vec3(0.20, 0.84, 1.00), vec3(1.00, 0.78, 0.36), clamp(actWarm / (vAct + 0.06), 0.0, 0.88));
      vActTint = mix(tint, vec3(0.62, 0.48, 1.00), clamp(actInh / (vAct + 0.06), 0.0, 0.78));

      gl_Position = uProj * vec4(cp, 1.0);
    }`,
    `#version 300 es
    precision highp float;
    in vec3 vCamPos;
    in vec3 vCamNorm;
    in vec3 vLocal;
    in vec4 vMeta;
    in float vAct;
    in vec3 vActTint;
    in float vMajSulcus;

    uniform vec2 uYawCS;
    uniform vec2 uPitchCS;
    uniform float uFov;
    uniform int uPass; // 0=depthPrepass, 1=backWall, 2=innerDeep, 3=frontRefractiveShell
    uniform float uTime;
    uniform float uBusy;
    uniform float uTissue; // 0 = Smoked Crystal Glass, 1 = Wet Living Cortical Tissue
    uniform float uTractsOnly; // 1 = Ghost glass for DTI mode
    uniform vec2 uInvRes;
    uniform sampler2D uSceneTex;

    out vec4 fragColor;

    float gyroid(vec3 p) { return dot(sin(p), cos(p.yzx)); }

    // Попиксельное поле гладких выпуклых извилин (устраняет любую полигональность бликов!)
    float cortexGyroidField(vec3 p, float hs) {
      vec3 sp = vec3(p.x * 6.15 + hs * 1.41, p.y * 5.75 + 0.38, p.z * 6.35 - hs * 0.87);
      vec3 w1 = vec3(
        sin(sp.y * 1.32 + cos(sp.z * 1.18)),
        sin(sp.z * 1.28 + cos(sp.x * 1.38)),
        sin(sp.x * 1.22 + cos(sp.y * 1.30))
      );
      vec3 q = sp + 0.74 * w1;
      vec3 w2 = vec3(
        cos(q.z * 1.95 - sin(q.y * 1.82)),
        cos(q.x * 1.92 - sin(q.z * 1.88)),
        cos(q.y * 2.02 - sin(q.x * 1.78))
      );
      vec3 f = q + 0.27 * w2;
      float g1 = gyroid(f * 1.38) * 0.56;
      float g2 = gyroid(f * 2.38 + vec3(2.1, -1.7, 0.9)) * 0.10667;
      float d = abs(g1 + g2);
      float softV = sqrt(d * d + 0.0026) - 0.051;
      float u = 1.0 - clamp(softV * 1.6667, 0.0, 1.0);
      return 1.0 - u * u * sqrt(u);
    }

    float cblFoliaField(vec3 p) {
      float ph = p.y * 154.0 + sin(abs(p.x) * 6.5) * 3.3 - p.z * 26.5;
      float s = abs(sin(ph * 0.5));
      float folia = 1.0 - pow(1.0 - clamp((sqrt(s * s + 0.010) - 0.10) / 0.85, 0.0, 1.0), 2.05);
      float pf = exp(-pow((p.y - (-0.32 - p.z * 0.06)) / 0.018, 2.0));
      return folia * (1.0 - pf * 0.58);
    }

    float stemField(vec3 p) {
      float ponsMask = exp(-pow((p.y + 0.31) / 0.13, 2.0));
      float trans = 0.5 + 0.5 * sin(p.y * 112.0 + abs(p.x) * 9.0);
      float longit = 0.5 + 0.5 * cos(atan(p.x, p.z + 0.24) * 10.0);
      return clamp(0.68 + mix(longit * 0.14, trans * 0.26, ponsMask), 0.0, 1.0);
    }

    vec3 rotCamVec(vec3 p) {
      float rx = p.x * uYawCS.x + p.z * uYawCS.y;
      float rz0 = -p.x * uYawCS.y + p.z * uYawCS.x;
      float ry = p.y * uPitchCS.x - rz0 * uPitchCS.y;
      float rz = p.y * uPitchCS.y + rz0 * uPitchCS.x;
      return vec3(rx, ry, rz);
    }

    // Студийная HDRI карта отражений (точных 5 источников студийного софтбокса под референс GLASS_SRC)
    vec3 sampleStudioHDRI(vec3 R) {
      vec3 env = vec3(0.008, 0.013, 0.024);
      float topSoft = smoothstep(0.34, 0.88, R.y) * smoothstep(-0.68, 0.40, R.z);
      float topCore = pow(max(0.0, dot(R, normalize(vec3(-0.20, 0.88, 0.44)))), 13.0);
      env += vec3(0.76, 0.87, 1.00) * (topSoft * 0.58 + topCore * 1.50);
      float rimR = pow(max(0.0, dot(R, normalize(vec3(0.85, 0.40, -0.20)))), 7.5);
      env += vec3(0.68, 0.85, 1.00) * rimR * 1.22;
      float rimL = pow(max(0.0, dot(R, normalize(vec3(-0.88, 0.25, 0.22)))), 8.0);
      env += vec3(0.54, 0.80, 1.00) * rimL * 1.08;
      float frontCatch = pow(max(0.0, dot(R, normalize(vec3(0.16, 0.50, 0.85)))), 28.0);
      env += vec3(0.98, 0.99, 1.00) * frontCatch * 1.60;
      float warmBounce = pow(max(0.0, dot(R, normalize(vec3(-0.42, -0.76, 0.36)))), 3.2);
      env += vec3(0.28, 0.21, 0.16) * warmBounce * 0.46;
      return env;
    }

    float dGGX(float ndh, float rough) {
      float a = rough * rough;
      float a2 = a * a;
      float d = ndh * ndh * (a2 - 1.0) + 1.0;
      return a2 / max(0.0003, 3.14159265 * d * d);
    }

    vec3 acesFilmic(vec3 x) {
      return clamp((x * (2.51 * x + 0.03)) / (x * (2.43 * x + 0.59) + 0.14), 0.0, 1.0);
    }

    void main() {
      if (uPass == 0) {
        fragColor = vec4(0.0);
        return;
      }

      float hs = vMeta.x;
      float part = vMeta.z;
      float lat = vMeta.w;
      float hVal = clamp(1.0 - vMeta.y, 0.0, 1.0);

      vec3 N = normalize(vCamNorm);
      if (!gl_FrontFacing) N = -N;
      vec3 V = normalize(vec3(0.0, 0.0, uFov) - vCamPos);

      // Идеально гладкие попиксельные нормали извилин на передней стеклянной оболочке (0 полигональных граней!)
      if (uPass == 3) {
        const vec2 k = vec2(1.0, -1.0);
        vec3 objGrad = vec3(0.0);
        float bumpAmt = 0.0;
        if (part < 0.5) {
          float e = 0.0070;
          float h0 = cortexGyroidField(vLocal + k.xyy * e, hs);
          float h1 = cortexGyroidField(vLocal + k.yyx * e, hs);
          float h2 = cortexGyroidField(vLocal + k.yxy * e, hs);
          float h3 = cortexGyroidField(vLocal + k.xxx * e, hs);
          float mScale = 1.0 - vMajSulcus * 0.94;
          hVal = clamp((h0 + h1 + h2 + h3) * 0.25 * mScale, 0.0, 1.0);
          objGrad = (k.xyy * h0 + k.yyx * h1 + k.yxy * h2 + k.xxx * h3) * (mScale / (4.0 * e));
          bumpAmt = mix(0.065, 0.165, lat);
        } else if (part < 1.5) {
          float e = 0.0038;
          float h0 = cblFoliaField(vLocal + k.xyy * e);
          float h1 = cblFoliaField(vLocal + k.yyx * e);
          float h2 = cblFoliaField(vLocal + k.yxy * e);
          float h3 = cblFoliaField(vLocal + k.xxx * e);
          hVal = (h0 + h1 + h2 + h3) * 0.25;
          objGrad = (k.xyy * h0 + k.yyx * h1 + k.yxy * h2 + k.xxx * h3) / (4.0 * e);
          bumpAmt = 0.052;
        } else if (part < 2.5) {
          float e = 0.0050;
          float h0 = stemField(vLocal + k.xyy * e);
          float h1 = stemField(vLocal + k.yyx * e);
          float h2 = stemField(vLocal + k.yxy * e);
          float h3 = stemField(vLocal + k.xxx * e);
          hVal = (h0 + h1 + h2 + h3) * 0.25;
          objGrad = (k.xyy * h0 + k.yyx * h1 + k.yxy * h2 + k.xxx * h3) / (4.0 * e);
          bumpAmt = 0.016;
        }
        if (bumpAmt > 0.0) {
          vec3 camGrad = rotCamVec(objGrad);
          vec3 surfGrad = camGrad - N * dot(camGrad, N);
          N = normalize(N - surfGrad * bumpAmt);
        }
      }

      float groove = 1.0 - hVal;
      float ndv = clamp(dot(N, V), 0.0, 1.0);
      float fresSharp = pow(1.0 - ndv, 3.9);
      float fresSoft = pow(1.0 - ndv, 2.25);

      vec3 R = reflect(-V, N);
      vec3 env = sampleStudioHDRI(R);

      vec3 L1 = normalize(vec3(-0.30, 0.84, 0.45));
      vec3 L2 = normalize(vec3(0.78, 0.35, 0.34));
      float diff1 = max(0.0, dot(N, L1));
      float diff2 = max(0.0, dot(N, L2));
      float wrap1 = clamp((dot(N, L1) + 0.38) / 1.38, 0.0, 1.0);

      vec3 H1 = normalize(L1 + V);
      vec3 H2 = normalize(L2 + V);
      float clearcoat = dGGX(max(0.0, dot(N, H1)), 0.078) * 0.26 + dGGX(max(0.0, dot(N, H2)), 0.105) * 0.14;
      float satinSpec = dGGX(max(0.0, dot(N, H1)), 0.24) * 0.11;
      float ao = mix(0.018, 1.0, pow(hVal, 1.12));

      if (uPass == 1) {
        vec3 backTint = mix(vec3(0.003, 0.005, 0.009), vec3(0.026, 0.036, 0.052), ao * (0.26 + 0.74 * wrap1));
        vec3 col = backTint + env * fresSharp * 0.16 + vActTint * vAct * 0.06;
        float alpha = mix(clamp(0.48 + groove * 0.18 + fresSoft * 0.12, 0.44, 0.78), 0.10, uTractsOnly);
        col = pow(acesFilmic(col * 1.10), vec3(1.0 / 2.2));
        fragColor = vec4(col, alpha);
        return;
      }

      if (uPass == 2) {
        vec3 col;
        float alpha;
        if (part < 3.5) {
          float stria = 0.88 + 0.12 * sin(vLocal.z * 70.0);
          vec3 ccBase = vec3(0.14, 0.17, 0.23) * stria;
          col = ccBase * (0.30 + 0.60 * wrap1 + 0.22 * diff2)
              + vec3(0.70, 0.82, 0.96) * fresSoft * 0.56
              + vActTint * vAct * 0.12;
          alpha = clamp(0.46 + fresSoft * 0.38, 0.44, 0.86);
        } else {
          vec3 dCore = vLocal - vec3(0.0, -0.02, -0.08);
          float coreGlow = exp(-dot(dCore, dCore) * 5.4);
          vec3 bio = mix(vec3(0.10, 0.76, 0.86), vec3(0.42, 0.32, 0.94), smoothstep(-0.18, 0.20, vLocal.y - vLocal.z * 0.45));
          col = vec3(0.05, 0.08, 0.13) * (0.26 + 0.52 * wrap1)
              + bio * coreGlow * (0.58 + uBusy * 0.30 + vAct * 0.38)
              + vec3(0.68, 0.86, 0.98) * fresSoft * 0.34
              + vec3(0.90, 0.96, 1.00) * clearcoat * 0.32;
          alpha = clamp(0.58 + fresSoft * 0.28, 0.55, 0.88);
        }
        col = pow(acesFilmic(col * 1.10), vec3(1.0 / 2.2));
        fragColor = vec4(col, alpha);
        return;
      }

      // =======================================================================
      // uPass == 3: ПЕРЕДНЯЯ ОБОЛОЧКА ДЫМЧАТОГО СТЕКЛА С ПРЕЛОМЛЕНИЕМ (GLASS_SRC ЭТАЛОН)
      // =======================================================================
      vec2 screenUv = gl_FragCoord.xy * uInvRes;

      // Истинное экранное преломление Снеллиуса (IOR = 1.515) через выпуклые извилины + дисперсия RGB
      vec3 refrVec = refract(-V, N, 1.0 / 1.515);
      float refrStrength = (0.024 + groove * 0.020) * (1.0 - uTissue * 0.75) * (1.0 - uTractsOnly * 0.65);
      vec2 refrOff = refrVec.xy * refrStrength;

      vec3 sceneRefr;
      sceneRefr.r = texture(uSceneTex, clamp(screenUv + refrOff * 0.94, vec2(0.001), vec2(0.999))).r;
      sceneRefr.g = texture(uSceneTex, clamp(screenUv + refrOff * 1.00, vec2(0.001), vec2(0.999))).g;
      sceneRefr.b = texture(uSceneTex, clamp(screenUv + refrOff * 1.06, vec2(0.001), vec2(0.999))).b;
      vec3 interiorLin = pow(max(sceneRefr, vec3(0.0)), vec3(2.2));

      // Центральное прозрачное окно (как в GLASS_SRC) + закон Бугера-Ламберта для тёмного обсидианового стекла
      float winR = length(vec2(vCamPos.x * 0.94, (vCamPos.y - 0.02) * 1.20));
      float centerWindow = exp(-winR * winR * 2.1) * (1.0 - fresSoft) * smoothstep(0.08, 0.55, hVal);
      float thickness = clamp(0.55 + groove * 0.72 + fresSoft * 0.70 - centerWindow * 0.42, 0.14, 1.80);
      if (part > 0.5) thickness = clamp(0.95 + groove * 0.45 + fresSoft * 0.45, 0.70, 1.85);

      vec3 sigmaGlass = vec3(1.68, 1.48, 1.24);
      vec3 transmittance = exp(-sigmaGlass * thickness);
      if (uTractsOnly > 0.01) {
        transmittance = mix(transmittance, vec3(0.93, 0.96, 0.99), uTractsOnly * 0.88);
      }

      // Благородный тёмный обсидиановый корпус стекла (без молочной серости!)
      vec3 glassAlbedo = mix(vec3(0.001, 0.002, 0.004), vec3(0.024, 0.032, 0.044), smoothstep(0.08, 0.94, hVal));
      if (part > 0.5) {
        glassAlbedo = mix(vec3(0.004, 0.006, 0.010), vec3(0.052, 0.064, 0.082), smoothstep(0.06, 0.92, hVal));
      }
      vec3 glassBody = glassAlbedo * (0.18 + 0.88 * diff1 + 0.30 * diff2) * ao;

      // Режим живой влажной коры (PHOTO_SRC эстетика)
      vec3 tissueCrown = vec3(0.54, 0.40, 0.35);
      vec3 tissueSulcus = vec3(0.12, 0.05, 0.05);
      float vessel = smoothstep(0.70, 0.97, groove);
      vec3 tissueAlbedo = mix(tissueSulcus, tissueCrown, smoothstep(0.08, 0.90, hVal));
      vec3 tissueSSS = vec3(0.74, 0.32, 0.24) * pow(clamp(dot(N, L1) * 0.5 + 0.5, 0.0, 1.0), 2.0) * 0.15;
      vec3 tissueBody = (tissueAlbedo * (0.22 + 0.86 * wrap1 + 0.26 * diff2) + tissueSSS) * mix(0.18, 1.0, ao);

      // Кристальные студийные блики на гребнях извилин и серебристый кант Френеля (как на референсе GLASS_SRC)
      float crownMask = smoothstep(0.10, 0.56, hVal);
      vec3 refl = env * (0.048 + fresSharp * 1.65 + fresSoft * 0.34) * (0.06 + 0.94 * ao);
      vec3 spec = vec3(0.96, 0.98, 1.00) * (clearcoat * 1.48 + satinSpec * 0.72) * crownMask * ao;
      vec3 silverRim = vec3(0.72, 0.84, 0.98) * pow(1.0 - ndv, 2.9) * (0.14 + 0.86 * ao) * 0.82;

      float pulseWave = 0.82 + 0.18 * sin(uTime * 2.9 + vLocal.z * 5.4 + vLocal.y * 4.2);
      vec3 neuralSSS = vActTint * pow(vAct, 1.25) * (0.048 * ao + vessel * 0.20 * pulseWave);

      vec3 glassTotal = interiorLin * transmittance + glassBody + refl + spec + silverRim + neuralSSS;
      if (uTractsOnly > 0.01) {
        vec3 ghost = interiorLin * 0.96 + (refl + silverRim) * 0.36 + neuralSSS * 0.5;
        glassTotal = mix(glassTotal, ghost, uTractsOnly);
      }

      vec3 tissueTotal = tissueBody + interiorLin * 0.06 + refl * 0.28 + spec * 0.78 + neuralSSS * 0.75;
      vec3 finalLin = mix(glassTotal, tissueTotal, uTissue);

      if (part > 1.5 && part < 2.5) {
        float tipFade = smoothstep(-0.95, -0.76, vLocal.y);
        finalLin = mix(interiorLin, finalLin, tipFade);
      }

      vec3 mapped = pow(acesFilmic(finalLin * 1.14), vec3(1.0 / 2.2));
      fragColor = vec4(mapped, 1.0);
    }`
  );

  // Батчинг всех 3D аксонов, дендритов и шлейфов импульсов в 1 вызов gl.LINES
  const lineProg = compileProgram(
    `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 aPos;
    layout(location = 1) in vec4 aCol;
    uniform mat4 uProj;
    uniform vec2 uYawCS;
    uniform vec2 uPitchCS;
    out vec4 vCol;
    void main() {
      float rx = aPos.x * uYawCS.x + aPos.z * uYawCS.y;
      float rz0 = -aPos.x * uYawCS.y + aPos.z * uYawCS.x;
      float ry = aPos.y * uPitchCS.x - rz0 * uPitchCS.y;
      float rz = aPos.y * uPitchCS.y + rz0 * uPitchCS.x;
      float depthFade = clamp((rz + 1.65) / 2.55, 0.26, 1.0);
      vCol = vec4(aCol.rgb, aCol.a * depthFade);
      gl_Position = uProj * vec4(rx, ry, rz, 1.0);
    }`,
    `#version 300 es
    precision highp float;
    in vec4 vCol;
    out vec4 fragColor;
    void main() {
      fragColor = vec4(vCol.rgb * vCol.a, vCol.a);
    }`
  );

  // Батчинг всех 3D нейронов, перехватов Ранвье и головок импульсов в 1 вызов gl.POINTS
  const pointProg = compileProgram(
    `#version 300 es
    precision highp float;
    layout(location = 0) in vec3 aPos;
    layout(location = 1) in vec4 aCol;
    layout(location = 2) in float aSize;
    uniform mat4 uProj;
    uniform vec2 uYawCS;
    uniform vec2 uPitchCS;
    uniform float uFov;
    uniform float uDpr;
    uniform float uScaleRef;
    out vec4 vCol;
    void main() {
      float rx = aPos.x * uYawCS.x + aPos.z * uYawCS.y;
      float rz0 = -aPos.x * uYawCS.y + aPos.z * uYawCS.x;
      float ry = aPos.y * uPitchCS.x - rz0 * uPitchCS.y;
      float rz = aPos.y * uPitchCS.y + rz0 * uPitchCS.x;
      float persp = uFov / max(0.8, uFov - rz);
      float depthFade = clamp((rz + 1.65) / 2.45, 0.25, 1.0);
      vCol = vec4(aCol.rgb, aCol.a * depthFade);
      gl_PointSize = clamp(aSize * persp * uScaleRef * uDpr, 1.5, 96.0);
      gl_Position = uProj * vec4(rx, ry, rz, 1.0);
    }`,
    `#version 300 es
    precision highp float;
    in vec4 vCol;
    out vec4 fragColor;
    void main() {
      vec2 q = gl_PointCoord * 2.0 - 1.0;
      float r2 = dot(q, q);
      if (r2 > 1.0) discard;
      float core = exp(-r2 * 15.0);
      float mid = exp(-r2 * 4.5);
      float halo = pow(1.0 - r2, 2.3) * 0.34;
      vec3 c = mix(vCol.rgb, vec3(1.0), core * 0.86) * (core * 1.28 + mid * 0.72 + halo);
      float a = clamp((core + mid * 0.65 + halo) * vCol.a, 0.0, 1.0);
      fragColor = vec4(c * vCol.a, a);
    }`
  );

  // Динамические буферы линий и точек (преаллоцированы один раз)
  const MAX_LINE_VERTS = 22000;
  const lineData = new Float32Array(MAX_LINE_VERTS * 7);
  const lineVao = gl.createVertexArray();
  glVaos.push(lineVao);
  gl.bindVertexArray(lineVao);
  const lineVbo = trackBuf(lineData.byteLength, gl.ARRAY_BUFFER, gl.DYNAMIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 28, 0);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 28, 12);
  gl.bindVertexArray(null);

  const MAX_POINTS = 1400;
  const ptData = new Float32Array(MAX_POINTS * 8);
  const ptVao = gl.createVertexArray();
  glVaos.push(ptVao);
  gl.bindVertexArray(ptVao);
  const ptVbo = trackBuf(ptData.byteLength, gl.ARRAY_BUFFER, gl.DYNAMIC_DRAW);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 3, gl.FLOAT, false, 32, 0);
  gl.enableVertexAttribArray(1);
  gl.vertexAttribPointer(1, 4, gl.FLOAT, false, 32, 12);
  gl.enableVertexAttribArray(2);
  gl.vertexAttribPointer(2, 1, gl.FLOAT, false, 32, 28);
  gl.bindVertexArray(null);

  // Закадровый буфер преломления (Refraction FBO) с адаптивным resize
  let fbo = null, fboTex = null, fboDepth = null, fboW = 0, fboH = 0;
  function ensureRefractionFBO(pw, ph) {
    if (fbo && fboW === pw && fboH === ph) return;
    if (fbo) {
      gl.deleteFramebuffer(fbo);
      gl.deleteTexture(fboTex);
      gl.deleteRenderbuffer(fboDepth);
      glFbos.pop(); glTextures.pop(); glRbos.pop();
    }
    fboW = pw;
    fboH = ph;
    fboTex = gl.createTexture();
    glTextures.push(fboTex);
    gl.bindTexture(gl.TEXTURE_2D, fboTex);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA8, pw, ph, 0, gl.RGBA, gl.UNSIGNED_BYTE, null);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, gl.CLAMP_TO_EDGE);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, gl.CLAMP_TO_EDGE);

    fboDepth = gl.createRenderbuffer();
    glRbos.push(fboDepth);
    gl.bindRenderbuffer(gl.RENDERBUFFER, fboDepth);
    gl.renderbufferStorage(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, pw, ph);

    fbo = gl.createFramebuffer();
    glFbos.push(fbo);
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.framebufferTexture2D(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.TEXTURE_2D, fboTex, 0);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, fboDepth);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);
  }

  // Uniform-ссылки (кэшируются один раз при инициализации)
  const U = {
    bgAspect: gl.getUniformLocation(bgProg, 'uAspect'),
    bgBusy: gl.getUniformLocation(bgProg, 'uBusy'),
    bgTissue: gl.getUniformLocation(bgProg, 'uTissue'),
    orbCenter: gl.getUniformLocation(orbProg, 'uCenter'),
    orbSize: gl.getUniformLocation(orbProg, 'uSize'),
    orbEnergy: gl.getUniformLocation(orbProg, 'uEnergy'),
    orbTime: gl.getUniformLocation(orbProg, 'uTime'),
    orbAlpha: gl.getUniformLocation(orbProg, 'uAlphaScale'),
    brProj: gl.getUniformLocation(brainProg, 'uProj'),
    brYaw: gl.getUniformLocation(brainProg, 'uYawCS'),
    brPitch: gl.getUniformLocation(brainProg, 'uPitchCS'),
    brSplit: gl.getUniformLocation(brainProg, 'uSplit'),
    brFov: gl.getUniformLocation(brainProg, 'uFov'),
    brPass: gl.getUniformLocation(brainProg, 'uPass'),
    brTime: gl.getUniformLocation(brainProg, 'uTime'),
    brBusy: gl.getUniformLocation(brainProg, 'uBusy'),
    brTissue: gl.getUniformLocation(brainProg, 'uTissue'),
    brTracts: gl.getUniformLocation(brainProg, 'uTractsOnly'),
    brInvRes: gl.getUniformLocation(brainProg, 'uInvRes'),
    brSceneTex: gl.getUniformLocation(brainProg, 'uSceneTex'),
    brRegPos: gl.getUniformLocation(brainProg, 'uRegPos'),
    brRegSig: gl.getUniformLocation(brainProg, 'uRegSig'),
    lnProj: gl.getUniformLocation(lineProg, 'uProj'),
    lnYaw: gl.getUniformLocation(lineProg, 'uYawCS'),
    lnPitch: gl.getUniformLocation(lineProg, 'uPitchCS'),
    ptProj: gl.getUniformLocation(pointProg, 'uProj'),
    ptYaw: gl.getUniformLocation(pointProg, 'uYawCS'),
    ptPitch: gl.getUniformLocation(pointProg, 'uPitchCS'),
    ptFov: gl.getUniformLocation(pointProg, 'uFov'),
    ptDpr: gl.getUniformLocation(pointProg, 'uDpr'),
    ptScaleRef: gl.getUniformLocation(pointProg, 'uScaleRef')
  };

  // ---------------------------------------------------------------------------
  // 7. КАМЕРА С ЭКСПОНЕНЦИАЛЬНЫМ DAMPING И ZERO-REFLOW RESIZE OBSERVER
  // ---------------------------------------------------------------------------
  const DEFAULT_YAW = -1.32; // Классический латеральный 3/4 ракурс референса GLASS_SRC
  const DEFAULT_PITCH = 0.06;
  const cam = {
    yaw: DEFAULT_YAW,
    pitch: DEFAULT_PITCH,
    zoom: 1.0,
    tYaw: DEFAULT_YAW,
    tPitch: DEFAULT_PITCH,
    tZoom: 1.0,
    velYaw: 0,
    dragging: false,
    moved: 0,
    lastX: 0,
    lastY: 0,
    pointerId: -1
  };

  let mode = 'glass'; // 'glass' | 'tissue' | 'tracts' | 'split'
  let tissueBlend = 0;
  let tractsBlend = 0;
  let splitBlend = 0;
  let aiBusy = false;
  let busyBlend = 0;
  let paused = false;
  let autoSpin = true;
  let simSpeed = 1.0;
  let simTime = 0;
  let globalPhase = 0;
  let hoveredIdx = -1;
  let activeFocusIdx = REG_MAP.pfc_L;

  // Кэшированные размеры холста (обновляются только через ResizeObserver — 0 layout thrashing!)
  let cssW = Math.max(1, canvas.clientWidth || 960);
  let cssH = Math.max(1, canvas.clientHeight || 640);
  let quality = opts.quality || 'auto', autoDpr = 1.4, avgMs = 16.7, windowFrames = 0;
  let dpr = 1;
  let pixW = 0, pixH = 0;

  function applyViewportSize(w, h) {
    cssW = Math.max(1, Math.round(w));
    cssH = Math.max(1, Math.round(h));
    const limit = ({low:.8,medium:1.2,high:2})[quality] || autoDpr;
    dpr = Math.min(window.devicePixelRatio || 1, limit, 2, Math.sqrt(4000000/(cssW*cssH)));
    const nw = Math.max(1, Math.round(cssW * dpr));
    const nh = Math.max(1, Math.round(cssH * dpr));
    if (nw !== pixW || nh !== pixH) {
      pixW = nw;
      pixH = nh;
      canvas.width = nw;
      canvas.height = nh;
      ensureRefractionFBO(nw, nh);
    }
  }
  applyViewportSize(cssW, cssH);

  const resizeObs = new ResizeObserver((entries) => {
    const cr = entries[0]?.contentRect;
    if (cr && cr.width > 0 && cr.height > 0) {
      applyViewportSize(cr.width, cr.height);
    }
  });
  resizeObs.observe(canvas);

  // Преаллоцированная матрица проекции (0 аллокаций в кадре!)
  const projMat = new Float32Array(16);

  // ---------------------------------------------------------------------------
  // 8. СИМУЛЯЦИЯ НЕЙРОДИНАМИКИ (O(1) HOT PATH)
  // ---------------------------------------------------------------------------
  const DRIVE_IDLE = [0.18, 0.11, 0.10, 0.10, 0.17, 0.12, 0.13, 0.10, 0.21, 0.15, 0.26, 0.10];
  const DRIVE_BUSY = [0.40, 0.22, 0.19, 0.16, 0.30, 0.36, 0.35, 0.20, 0.24, 0.26, 0.36, 0.18];

  function sigmoid(x, gain, theta) {
    const z = -gain * (x - theta);
    return z > 24 ? 0 : z < -24 ? 1 : 1 / (1 + Math.exp(z));
  }

  let displayedRate = 18;
  let displayedHz = 10.6;
  let rateTimer = 0;

  function stepSimulation(rawDt) {
    const dt = rawDt * simSpeed;
    const paceHz = aiBusy ? 22.4 : 10.4;
    const coupling = aiBusy ? 1.20 : 0.95;
    simTime += dt;
    globalPhase += Math.PI * 2 * paceHz * dt;
    const subDt = Math.min(0.010, dt);
    const dmnZ = Math.sin(simTime * (aiBusy ? 0.95 : 0.46)) * 0.95;

    // 1. Доставка синаптических событий со swap-and-pop за O(1)
    for (let i = synCount - 1; i >= 0; i--) {
      synDelay[i] -= dt;
      if (synDelay[i] <= 0) {
        const tIdx = synTo[i];
        const amp = synAmp[i];
        const kind = synKind[i];
        if (kind === 2) {
          regVMem[tIdx] = Math.max(0, regVMem[tIdx] - amp * 0.44);
          regI[tIdx] = Math.min(0.95, regI[tIdx] + amp * 0.22);
        } else {
          regVMem[tIdx] += amp * (regRefrac[tIdx] > 0 ? 0.16 : 0.72);
          regCa[tIdx] = Math.min(1.25, regCa[tIdx] + amp * 0.38);
          if (regVMem[tIdx] >= 1.0 && regRefrac[tIdx] <= 0) {
            regVMem[tIdx] = 0.04;
            regRefrac[tIdx] = (aiBusy ? 0.20 : 0.36) + rng() * 0.20;
            regCa[tIdx] = Math.min(1.30, regCa[tIdx] + 0.46);
            if (synHop[i] < 3) {
              dispatchVolley(tIdx, amp * 0.85, synEvoked[i] === 1 && synHop[i] < 2, synHop[i] + 1);
            }
          }
        }
        // O(1) swap-and-pop
        const last = --synCount;
        if (i !== last) {
          synTo[i] = synTo[last];
          synKind[i] = synKind[last];
          synEvoked[i] = synEvoked[last];
          synHop[i] = synHop[last];
          synAmp[i] = synAmp[last];
          synDelay[i] = synDelay[last];
        }
      }
    }

    // 2. Обновление cooldown рёбер
    for (let i = 0; i < EDGES.length; i++) {
      if (EDGES[i].cooldown > 0) EDGES[i].cooldown -= dt;
    }

    // 3. Популяционная динамика 24 зон
    const drives = aiBusy ? DRIVE_BUSY : DRIVE_IDLE;
    for (let i = 0; i < N_REG; i++) {
      const r = REGIONS[i];
      const inc = IN_ADJ[i];
      let netSum = 0, wSum = 0;
      for (let k = 0; k < inc.length; k++) {
        const edgeIn = inc[k];
        const hSlot = ((histHead - edgeIn.delaySteps + HIST_LEN) % HIST_LEN) * N_REG + edgeIn.from;
        netSum += edgeIn.weight * eHistory[hSlot];
        wSum += edgeIn.weight;
      }
      const netIn = wSum > 0 ? netSum / wSum : 0;
      const dmnBoost = Math.exp(-Math.pow((r.bz - dmnZ) / 0.72, 2)) * (aiBusy ? 0.12 : 0.20);
      const bDrive = drives[r.baseIdx] + dmnBoost + (aiBusy && r.hemi === 'L' && (r.baseIdx === 5 || r.baseIdx === 6) ? 0.15 : 0);

      regOsc[i] += Math.PI * 2 * (paceHz * (0.93 + 0.14 * ((i * 7) % 11) / 10)) * dt;
      const osc = 0.58 * Math.sin(globalPhase + r.bz * 0.45) + 0.42 * Math.sin(regOsc[i]);
      const noise = (rng() + rng() - 1) * (aiBusy ? 0.30 : 0.21);
      const pE = 1.54 + bDrive * 2.38 + regExt[i] * 2.6 + osc * (aiBusy ? 0.33 : 0.44) + noise;
      const sE = sigmoid(4.5 * regE[i] - 6.7 * regI[i] + 1.55 * coupling * netIn + pE, aiBusy ? 1.36 : 1.28, 2.38);
      const sI = sigmoid(5.3 * regE[i] - 1.6 * regI[i] + 1.05, 1.28, 2.58);

      regNextE[i] = clamp(regE[i] + ((sE - regE[i]) / 0.016) * subDt, 0.03, 0.95);
      regNextI[i] = clamp(regI[i] + ((sI - regI[i]) / 0.024) * subDt, 0.03, 0.95);
      regExt[i] *= Math.exp(-dt * 3.0);

      if (regRefrac[i] > 0) {
        regRefrac[i] = Math.max(0, regRefrac[i] - dt);
        regVMem[i] *= Math.exp(-dt * 4.5);
      } else {
        const driveRate = (0.35 + bDrive * 2.15 + regNextE[i] * 0.72 + regExt[i] * 3.1) * (aiBusy ? 1.48 : 0.94);
        regVMem[i] = Math.max(0, regVMem[i] + (-1.05 * regVMem[i] + driveRate + (rng() - 0.45) * 0.52) * dt);
        if (regVMem[i] >= 1.0) {
          regVMem[i] = 0;
          regRefrac[i] = (aiBusy ? 0.24 : 0.46) + rng() * 0.32;
          regCa[i] = Math.min(1.25, regCa[i] + 0.50 + regNextE[i] * 0.32);
          dispatchVolley(i, 0.60 + regNextE[i] * 0.60, regExt[i] > 0.35, 0);
        }
      }
      regCa[i] *= Math.exp(-dt / (aiBusy ? 0.58 : 0.80));
    }

    histHead = (histHead + 1) % HIST_LEN;
    let meanCa = 0;
    for (let i = 0; i < N_REG; i++) {
      regE[i] = regNextE[i];
      regI[i] = regNextI[i];
      eHistory[histHead * N_REG + i] = regNextE[i];
      regSig[i] = clamp(regCa[i] * 0.85 + Math.max(0, regNextE[i] - 0.16) * 0.36, 0, 1.15);
      meanCa += regSig[i];
    }
    meanCa /= N_REG;

    // 4. Сальтаторное продвижение импульсов по перехватам Ранвье со swap-and-pop за O(1)
    for (let i = pulseCount - 1; i >= 0; i--) {
      const saltatory = 0.80 + 0.42 * Math.pow(Math.abs(Math.sin(pT[i] * pNodes[i] * Math.PI)), 2.4);
      pT[i] += dt * pSpeed[i] * saltatory * (aiBusy ? 1.24 : 0.94);
      if (pT[i] >= 1.0) {
        if (synCount < MAX_SYN) {
          const s = synCount++;
          synTo[s] = pToReg[i];
          synKind[s] = pKind[i];
          synEvoked[s] = pEvoked[i];
          synHop[s] = pHop[i];
          synAmp[s] = pStrength[i] * (pEvoked[i] ? 0.75 : 0.56);
          synDelay[s] = 0.032 + rng() * 0.042;
        }
        const last = --pulseCount;
        if (i !== last) {
          pCurveOff[i] = pCurveOff[last];
          pToReg[i] = pToReg[last];
          pRev[i] = pRev[last];
          pKind[i] = pKind[last];
          pEvoked[i] = pEvoked[last];
          pHop[i] = pHop[last];
          pT[i] = pT[last];
          pSpeed[i] = pSpeed[last];
          pTail[i] = pTail[last];
          pStrength[i] = pStrength[last];
          pNodes[i] = pNodes[last];
        }
      }
    }

    if (pulseCount < (aiBusy ? 36 : 16) && rng() < dt * (aiBusy ? 14 : 6.5)) {
      const seedIdx = rng() < 0.34 ? REG_MAP.thal_L : ((rng() * N_REG) | 0);
      regCa[seedIdx] = Math.min(1.15, regCa[seedIdx] + 0.42);
      dispatchVolley(seedIdx, aiBusy ? 0.95 : 0.72, false, 0);
    }

    for (let i = rippleCount - 1; i >= 0; i--) {
      ripAge[i] += rawDt;
      if (ripAge[i] >= 0.95) {
        const last = --rippleCount;
        if (i !== last) {
          ripReg[i] = ripReg[last];
          ripKind[i] = ripKind[last];
          ripAge[i] = ripAge[last];
        }
      }
    }

    rateTimer += rawDt;
    if (rateTimer >= 0.40) {
      const inst = Math.round(recentSpawns / Math.max(0.1, rateTimer));
      displayedRate = Math.max(aiBusy ? 16 : 6, Math.round(displayedRate * 0.60 + inst * 0.40));
      const targetHz = aiBusy ? 18.0 + meanCa * 19.0 : 8.2 + meanCa * 8.6;
      displayedHz = +(displayedHz * 0.68 + targetHz * 0.32).toFixed(1);
      recentSpawns = 0;
      rateTimer = 0;
    }
  }

  // Предпрогрев симуляции, чтобы с первого кадра мозг жил органичными импульсами
  for (let i = 0; i < 36; i++) stepSimulation(0.025);

  function stimulateRegion(idx, power = 1.35, withRipple = true) {
    if (idx < 0 || idx >= N_REG) return;
    regExt[idx] = Math.min(2.3, regExt[idx] + power);
    regVMem[idx] = 0;
    regRefrac[idx] = 0.20;
    regCa[idx] = Math.min(1.30, regCa[idx] + 0.82);
    activeFocusIdx = idx;
    if (withRipple && rippleCount < MAX_RIPPLES) {
      const s = rippleCount++;
      ripReg[s] = idx;
      ripKind[s] = REGIONS[idx].kind;
      ripAge[s] = 0;
    }
    dispatchVolley(idx, 0.90 + power * 0.28, true, 0);
  }

  // ---------------------------------------------------------------------------
  // 9. ГЛАВНЫЙ РЕНДЕР КАДРА (7 БАТЧИНГОВЫХ DRAW CALLS + ПРОФАЙЛЕР)
  // ---------------------------------------------------------------------------
  let rafId = 0;
  let lastTs = 0;
  let disposed = false;
  let fpsCounter = 0;
  let fpsTimer = performance.now();
  let firstTeleSent = false;
  let currentFps = 60;
  let cpuMsAvg = 0;

  function renderFrame(now) {
    rafId = 0;
    if (disposed || paused || document.hidden) { lastTs = 0; return; }
    rafId = requestAnimationFrame(renderFrame);
    const gap = now - lastTs;
    if (lastTs && gap < 15.4) return;
    if (quality === 'auto' && lastTs && gap < 80) {
      avgMs += (gap - avgMs) * .08;
      if (++windowFrames >= 100) {
        windowFrames = 0;
        const next = clamp(autoDpr + (avgMs > 21 ? -.2 : avgMs < 17.45 ? .1 : 0), .7, 2);
        if (next !== autoDpr) { autoDpr = next; applyViewportSize(cssW, cssH); }
      }
    }

    const t0 = performance.now();
    const dt = lastTs ? clamp((now - lastTs) / 1000, 0.002, 0.045) : 0.0166;
    lastTs = now;

    if (!paused) stepSimulation(dt);

    // Плавная интерполяция режимов и камеры (экспоненциальный damping без скачков при любом FPS)
    const mDamp = 1.0 - Math.exp(-dt * 6.5);
    tissueBlend += ((mode === 'tissue' ? 1 : 0) - tissueBlend) * mDamp;
    tractsBlend += ((mode === 'tracts' ? 1 : 0) - tractsBlend) * mDamp;
    splitBlend += ((mode === 'split' ? 0.38 : 0) - splitBlend) * mDamp;
    busyBlend += ((aiBusy ? 1 : 0) - busyBlend) * (1.0 - Math.exp(-dt * 3.0));

    if (!cam.dragging) {
      if (Math.abs(cam.velYaw) > 0.001) {
        cam.tYaw += cam.velYaw * dt;
        cam.velYaw *= Math.exp(-dt * 3.4);
      } else {
        cam.velYaw = 0;
      }
      if (!paused && autoSpin) {
        cam.tYaw += dt * (0.20 + busyBlend * 0.14) * simSpeed;
      }
    }
    cam.tPitch = clamp(cam.tPitch, -0.58, 0.62);
    const cDamp = 1.0 - Math.exp(-dt * 8.2);
    cam.yaw += (cam.tYaw - cam.yaw) * cDamp;
    cam.pitch += (cam.tPitch - cam.pitch) * cDamp;
    cam.zoom += (cam.tZoom - cam.zoom) * cDamp;

    const cy = Math.cos(cam.yaw), sy = Math.sin(cam.yaw);
    const cp = Math.cos(cam.pitch), sp = Math.sin(cam.pitch);
    const fov = 4.65;
    const baseScale = Math.min(cssW * 0.42, cssH * 0.48) * 0.78 * cam.zoom * (1.0 - splitBlend * 0.22);
    const sxProj = (fov * baseScale) / (cssW * 0.5);
    const syProj = (fov * baseScale) / (cssH * 0.5);
    const yOffNdc = 0.012;
    const near = 0.4, far = 12.0;
    const aZ = -(far + near) / (far - near);
    const bZ = -(2 * far * near) / (far - near);

    projMat[0] = sxProj; projMat[1] = 0;      projMat[2] = 0;               projMat[3] = 0;
    projMat[4] = 0;      projMat[5] = syProj; projMat[6] = 0;               projMat[7] = 0;
    projMat[8] = 0;      projMat[9] = -yOffNdc; projMat[10] = aZ;           projMat[11] = -1;
    projMat[12] = 0;     projMat[13] = yOffNdc * fov; projMat[14] = -aZ * fov + bZ; projMat[15] = fov;

    // Проекция 24 регионов для интерактивного наведения и клика
    const cxScr = cssW * 0.5, cyScr = cssH * (0.5 - yOffNdc * 0.5);
    let avgEnergy = 0;
    const sigAlpha = 1.0 - Math.exp(-dt * 5.6);
    for (let i = 0; i < N_REG; i++) {
      const r = REGIONS[i];
      const wx = r.bx - r.hemiSign * splitBlend;
      const rx = wx * cy + r.bz * sy, rz0 = -wx * sy + r.bz * cy;
      const ry = r.by * cp - rz0 * sp, rz = r.by * sp + rz0 * cp;
      const persp = fov / (fov - rz);
      regScreenX[i] = cxScr + rx * persp * baseScale;
      regScreenY[i] = cyScr - ry * persp * baseScale;
      regScreenZ[i] = rz;
      regScreenScale[i] = persp;
      regSigSmooth[i] += (regSig[i] - regSigSmooth[i]) * sigAlpha;
      avgEnergy += regSig[i];
    }
    avgEnergy /= N_REG;

    // Заполнение плоских VBO линий (DTI тракты + дендриты + шлейфы импульсов) и точек
    let lv = 0, pv = 0;
    const pushSeg = (x0, y0, z0, r0, g0, b0, a0, x1, y1, z1, r1, g1, b1, a1) => {
      if (lv + 2 > MAX_LINE_VERTS) return;
      let o = lv * 7;
      lineData[o] = x0; lineData[o + 1] = y0; lineData[o + 2] = z0;
      lineData[o + 3] = r0; lineData[o + 4] = g0; lineData[o + 5] = b0; lineData[o + 6] = a0;
      o += 7;
      lineData[o] = x1; lineData[o + 1] = y1; lineData[o + 2] = z1;
      lineData[o + 3] = r1; lineData[o + 4] = g1; lineData[o + 5] = b1; lineData[o + 6] = a1;
      lv += 2;
    };
    const pushPt = (x, y, z, r, g, b, a, size) => {
      if (pv + 1 > MAX_POINTS) return;
      const o = pv * 8;
      ptData[o] = x; ptData[o + 1] = y; ptData[o + 2] = z;
      ptData[o + 3] = r; ptData[o + 4] = g; ptData[o + 5] = b; ptData[o + 6] = a;
      ptData[o + 7] = size;
      pv++;
    };

    // Нити белого вещества (тонкая конфокальная эстетика)
    const tractVis = 1.0 - tissueBlend * 0.78;
    for (let i = 0; i < EDGES.length; i++) {
      const e = EDGES[i];
      const act = Math.max(regSigSmooth[e.from], regSigSmooth[e.to]);
      const touch = e.from === hoveredIdx || e.to === hoveredIdx;
      const a = Math.min(0.62, (0.048 + act * 0.20 + (touch ? 0.34 : 0) + tractsBlend * 0.22) * tractVis);
      let cr = 0.28, cg = 0.82, cb = 0.96;
      if (e.archType === 'callosum') { cr = 0.98; cg = 0.78; cb = 0.44; }
      else if (e.archType === 'deep') { cr = 0.36; cg = 0.68; cb = 1.00; }
      else if (e.archType === 'arcuate') { cr = 0.68; cg = 0.56; cb = 1.00; }

      for (let s = 0; s < STRANDS_PER_EDGE; s++) {
        const base = e.strandOffsets[s];
        for (let p = 0; p < CURVE_PTS - 1; p++) {
          const i0 = base + p * 4, i1 = i0 + 4;
          pushSeg(
            CURVE_BUF[i0] - CURVE_BUF[i0 + 3] * splitBlend, CURVE_BUF[i0 + 1], CURVE_BUF[i0 + 2], cr, cg, cb, a,
            CURVE_BUF[i1] - CURVE_BUF[i1 + 3] * splitBlend, CURVE_BUF[i1 + 1], CURVE_BUF[i1 + 2], cr, cg, cb, a
          );
        }
      }
    }

    // 420 живых микронейронов и их дендриты
    for (let i = 0; i < N_NEURONS; i++) {
      const ph = simTime * nrSpeed[i] + nrPhase[i];
      const drift = Math.sin(ph) * nrAmp[i];
      const nx = nrX[i] - nrHemi[i] * splitBlend + drift;
      const ny = nrY[i] + Math.cos(ph * 0.8) * nrAmp[i] * 0.7;
      const nz = nrZ[i] - drift * 0.6;
      const sig = regSigSmooth[nrReg0[i]];
      const fire = Math.pow(0.5 + 0.5 * Math.sin(simTime * 1.7 + nrPhase[i] * 1.35), 3.2);
      const lum = Math.min(1.0, (0.22 + sig * 0.68 + fire * (0.34 + sig * 0.50)) * tractVis);
      const pal = KIND_PAL[sig > 0.64 ? 1 : nrKind[i]];
      const mr = pal.mid[0], mg = pal.mid[1], mb = pal.mid[2];

      pushPt(nx, ny, nz, mr, mg, mb, 0.44 + lum * 0.54, nrSize[i] * 1.85 + lum * 5.6);
      if (lum > 0.34) {
        const da = (lum - 0.22) * 0.46;
        const doff = i * 6;
        pushSeg(nx, ny, nz, mr, mg, mb, da, nx + nrDend[doff], ny + nrDend[doff + 1], nz + nrDend[doff + 2], mr, mg, mb, 0.02);
        pushSeg(nx, ny, nz, mr, mg, mb, da, nx + nrDend[doff + 3], ny + nrDend[doff + 4], nz + nrDend[doff + 5], mr, mg, mb, 0.02);
      }
    }

    // Сальтаторные потенциалы действия со вспышками в перехватах Ранвье (0 аллокаций — sampleCurveInto!)
    for (let i = 0; i < pulseCount; i++) {
      const tHead = pT[i];
      const endFade = smooth(0.0, 0.12, tHead) * smooth(1.0, 0.85, tHead);
      const pal = KIND_PAL[pKind[i]];
      const mr = pal.mid[0], mg = pal.mid[1], mb = pal.mid[2];
      const tr = pal.tail[0], tg = pal.tail[1], tb = pal.tail[2];
      const baseOff = pCurveOff[i];
      const rev = pRev[i] === 1;

      sampleCurveInto(baseOff, rev, tHead, splitBlend, tmpVecA);
      pushPt(tmpVecA[0], tmpVecA[1], tmpVecA[2], mr, mg, mb, endFade * 0.98, 13.5 + pStrength[i] * 5.5);

      // Вспышка перехвата Ранвье
      const nodes = pNodes[i];
      const nearest = Math.round(tHead * nodes) / nodes;
      const distN = Math.abs(tHead - nearest);
      if (distN < 0.035) {
        const nf = 1.0 - distN / 0.035;
        sampleCurveInto(baseOff, rev, nearest, splitBlend, tmpVecB);
        pushPt(tmpVecB[0], tmpVecB[1], tmpVecB[2], 1.0, 0.99, 0.96, nf * endFade * 0.85, 10.0 + nf * 9.0);
      }

      const steps = 14;
      const tail = pTail[i];
      for (let s = 1; s <= steps; s++) {
        const frac = s / steps;
        const tt = tHead - tail * frac;
        if (tt < 0) break;
        sampleCurveInto(baseOff, rev, tt, splitBlend, tmpVecB);
        const fPrev = (s - 1) / steps;
        const a0 = Math.pow(1 - fPrev, 1.5) * endFade * 0.95;
        const a1 = Math.pow(1 - frac, 1.5) * endFade * 0.95;
        pushSeg(
          tmpVecA[0], tmpVecA[1], tmpVecA[2], mr + (tr - mr) * fPrev, mg + (tg - mg) * fPrev, mb + (tb - mb) * fPrev, a0,
          tmpVecB[0], tmpVecB[1], tmpVecB[2], mr + (tr - mr) * frac,  mg + (tg - mg) * frac,  mb + (tb - mb) * frac,  a1
        );
        tmpVecA[0] = tmpVecB[0]; tmpVecA[1] = tmpVecB[1]; tmpVecA[2] = tmpVecB[2];
      }
    }

    // Региональные облака кальция при активации / наведении
    for (let i = 0; i < N_REG; i++) {
      const sig = regSigSmooth[i];
      const isHov = i === hoveredIdx;
      if (sig < 0.14 && !isHov) continue;
      const r = REGIONS[i];
      const pal = KIND_PAL[r.kind];
      pushPt(
        r.bx - r.hemiSign * splitBlend, r.by, r.bz,
        pal.mid[0], pal.mid[1], pal.mid[2],
        Math.min(0.92, (0.24 + sig * 0.54 + (isHov ? 0.36 : 0)) * tractVis),
        22 + sig * 28 + (isHov ? 18 : 0)
      );
    }

    // =========================================================================
    // ЭТАП A: РЕНДЕР ВНУТРЕННЕГО ОБЪЁМА В REFRACTION FBO (Draws 1..6)
    // =========================================================================
    gl.bindFramebuffer(gl.FRAMEBUFFER, fbo);
    gl.viewport(0, 0, pixW, pixH);
    gl.clearDepth(1.0);
    gl.clearColor(0, 0, 0, 1);
    gl.clear(gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT);

    // Draw 1: Фон студийного обсидиана
    gl.disable(gl.DEPTH_TEST);
    gl.depthMask(false);
    gl.disable(gl.CULL_FACE);
    gl.disable(gl.BLEND);
    gl.useProgram(bgProg);
    gl.uniform1f(U.bgAspect, cssW / cssH);
    gl.uniform1f(U.bgBusy, busyBlend);
    gl.uniform1f(U.bgTissue, tissueBlend);
    gl.bindVertexArray(emptyVao);
    gl.drawArrays(gl.TRIANGLES, 0, 3);

    // Draw 2: Задняя стенка дымчатого стекла
    gl.useProgram(brainProg);
    gl.uniformMatrix4fv(U.brProj, false, projMat);
    gl.uniform2f(U.brYaw, cy, sy);
    gl.uniform2f(U.brPitch, cp, sp);
    gl.uniform1f(U.brSplit, splitBlend);
    gl.uniform1f(U.brFov, fov);
    gl.uniform1f(U.brTime, simTime);
    gl.uniform1f(U.brBusy, busyBlend);
    gl.uniform1f(U.brTissue, tissueBlend);
    gl.uniform1f(U.brTracts, tractsBlend);
    gl.uniform3fv(U.brRegPos, regPosUniform);
    gl.uniform1fv(U.brRegSig, regSigSmooth);

    gl.enable(gl.DEPTH_TEST);
    gl.depthFunc(gl.LESS);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.FRONT);
    gl.enable(gl.BLEND);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.depthMask(false);
    gl.uniform1i(U.brPass, 1);
    gl.bindVertexArray(shellMesh.vao);
    gl.drawElements(gl.TRIANGLES, shellMesh.count, gl.UNSIGNED_INT, 0);

    // Draw 3: Внутреннее биолюминесцентное ядро таламуса
    gl.disable(gl.DEPTH_TEST);
    gl.disable(gl.CULL_FACE);
    gl.blendFunc(gl.ONE, gl.ONE);
    gl.useProgram(orbProg);
    const orx = -0.08 * sy, orz0 = -0.08 * cy;
    const ory = -0.02 * cp - orz0 * sp, orz = -0.02 * sp + orz0 * cp;
    const osc = fov / (fov - orz);
    gl.uniform2f(U.orbCenter, (orx * osc * baseScale) / (cssW * 0.5), (ory * osc * baseScale) / (cssH * 0.5) + yOffNdc);
    const radPx = baseScale * 0.72 * osc;
    gl.uniform2f(U.orbSize, radPx / (cssW * 0.5), radPx / (cssH * 0.5));
    gl.uniform1f(U.orbEnergy, avgEnergy + 0.16 + busyBlend * 0.25);
    gl.uniform1f(U.orbTime, simTime);
    gl.uniform1f(U.orbAlpha, 1.0 - tissueBlend * 0.65);
    gl.bindVertexArray(emptyVao);
    gl.drawArrays(gl.TRIANGLES, 0, 6);

    // Draw 4: Внутренние органы (мозолистое тело, таламус, свод/гиппокамп)
    gl.enable(gl.DEPTH_TEST);
    gl.depthMask(true);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.BACK);
    gl.blendFunc(gl.SRC_ALPHA, gl.ONE_MINUS_SRC_ALPHA);
    gl.useProgram(brainProg);
    gl.uniform1i(U.brPass, 2);
    gl.bindVertexArray(innerMesh.vao);
    gl.drawElements(gl.TRIANGLES, innerMesh.count, gl.UNSIGNED_INT, 0);

    // Draw 5 & 6: Батчинг всех 3D трактов, импульсов и нейронов
    gl.depthMask(false);
    gl.disable(gl.CULL_FACE);
    gl.blendFunc(gl.ONE, gl.ONE);
    if (lv > 0) {
      gl.useProgram(lineProg);
      gl.uniformMatrix4fv(U.lnProj, false, projMat);
      gl.uniform2f(U.lnYaw, cy, sy);
      gl.uniform2f(U.lnPitch, cp, sp);
      gl.bindVertexArray(lineVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, lineVbo);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, lineData, 0, lv * 7);
      gl.drawArrays(gl.LINES, 0, lv);
    }
    if (pv > 0) {
      gl.useProgram(pointProg);
      gl.uniformMatrix4fv(U.ptProj, false, projMat);
      gl.uniform2f(U.ptYaw, cy, sy);
      gl.uniform2f(U.ptPitch, cp, sp);
      gl.uniform1f(U.ptFov, fov);
      gl.uniform1f(U.ptDpr, dpr);
      gl.uniform1f(U.ptScaleRef, clamp(baseScale / 290, 0.65, 1.50));
      gl.bindVertexArray(ptVao);
      gl.bindBuffer(gl.ARRAY_BUFFER, ptVbo);
      gl.bufferSubData(gl.ARRAY_BUFFER, 0, ptData, 0, pv * 8);
      gl.drawArrays(gl.POINTS, 0, pv);
    }

    // =========================================================================
    // ЭТАП B: ФИНАЛЬНЫЙ КОМПОЗИТ НА ЭКРАН С ФИЗИЧЕСКИМ ПРЕЛОМЛЕНИЕМ КОРЫ
    // =========================================================================
    // Блитуем готовый внутренний буфер на экран как фон за пределами силуэта мозга
    gl.bindFramebuffer(gl.READ_FRAMEBUFFER, fbo);
    gl.bindFramebuffer(gl.DRAW_FRAMEBUFFER, null);
    gl.blitFramebuffer(0, 0, pixW, pixH, 0, 0, pixW, pixH, gl.COLOR_BUFFER_BIT, gl.NEAREST);
    gl.bindFramebuffer(gl.FRAMEBUFFER, null);

    gl.viewport(0, 0, pixW, pixH);
    gl.clear(gl.DEPTH_BUFFER_BIT);
    gl.enable(gl.DEPTH_TEST);
    gl.enable(gl.CULL_FACE);
    gl.cullFace(gl.BACK);

    // Depth prepass передней оболочки исключает артефакты самоперекрытия глубоких извилин!
    gl.depthMask(true);
    gl.colorMask(false, false, false, false);
    gl.disable(gl.BLEND);
    gl.useProgram(brainProg);
    gl.uniform1i(U.brPass, 0);
    gl.bindVertexArray(shellMesh.vao);
    gl.drawElements(gl.TRIANGLES, shellMesh.count, gl.UNSIGNED_INT, 0);

    // Draw 7: Передняя PBR преломляющая оболочка дымчатого стекла + влажный clearcoat
    gl.colorMask(true, true, true, true);
    gl.depthMask(false);
    gl.depthFunc(gl.LEQUAL);
    gl.activeTexture(gl.TEXTURE0);
    gl.bindTexture(gl.TEXTURE_2D, fboTex);
    gl.uniform1i(U.brSceneTex, 0);
    gl.uniform2f(U.brInvRes, 1.0 / pixW, 1.0 / pixH);
    gl.uniform1i(U.brPass, 3);
    gl.drawElements(gl.TRIANGLES, shellMesh.count, gl.UNSIGNED_INT, 0);

    gl.bindVertexArray(null);
    gl.depthMask(true);
    gl.depthFunc(gl.LESS);

    // Метрики профайлера 60 FPS
    const frameCpu = performance.now() - t0;
    cpuMsAvg = cpuMsAvg * 0.90 + frameCpu * 0.10;
    fpsCounter++;
    if (!firstTeleSent || t0 - fpsTimer >= 500) {
      if (firstTeleSent) {
        currentFps = Math.min(120, Math.round((fpsCounter * 1000) / (t0 - fpsTimer)));
      }
      firstTeleSent = true;
      fpsCounter = 0;
      fpsTimer = t0;
      if (typeof opts.onTelemetry === 'function') {
        const focusReg = hoveredIdx >= 0 ? REGIONS[hoveredIdx] : REGIONS[activeFocusIdx];
        opts.onTelemetry({
          fps: currentFps,
          cpuMs: cpuMsAvg,
          dpr,
          drawCalls: 8,
          triangles: shellMesh.tris + innerMesh.tris,
          activePulses: pulseCount,
          hz: displayedHz,
          rate: paused ? 0 : displayedRate,
          band: displayedHz < 8 ? 'θ' : displayedHz < 13.5 ? 'α' : displayedHz < 28 ? 'β' : 'γ',
          region: focusReg,
          hovered: hoveredIdx >= 0 ? REGIONS[hoveredIdx] : null,
          hoverX: hoveredIdx >= 0 ? regScreenX[hoveredIdx] : 0,
          hoverY: hoveredIdx >= 0 ? regScreenY[hoveredIdx] : 0,
          hoverAct: hoveredIdx >= 0 ? Math.round(clamp(regSigSmooth[hoveredIdx], 0.04, 0.99) * 100) : 0
        });
      }
    }
  }

  // ---------------------------------------------------------------------------
  // 10. ОБРАБОТЧИКИ УПРАВЛЕНИЯ (БЕЗ LAYOUT THRASHING — e.offsetX / e.offsetY)
  // ---------------------------------------------------------------------------
  function pickRegionAt(mx, my) {
    let best = -1, bestDist = 42;
    for (let i = 0; i < N_REG; i++) {
      const d = Math.hypot(mx - regScreenX[i], my - regScreenY[i]);
      if (d < bestDist) {
        bestDist = d;
        best = i;
      }
    }
    return best;
  }

  function onPointerDown(e) {
    cam.dragging = true;
    cam.moved = 0;
    cam.velYaw = 0;
    cam.lastX = e.clientX;
    cam.lastY = e.clientY;
    cam.pointerId = e.pointerId;
    canvas.style.cursor = 'grabbing';
    try { canvas.setPointerCapture(e.pointerId); } catch {}
  }

  function onPointerMove(e) {
    if (cam.dragging) {
      const dx = e.clientX - cam.lastX;
      const dy = e.clientY - cam.lastY;
      cam.lastX = e.clientX;
      cam.lastY = e.clientY;
      cam.moved += Math.hypot(dx, dy);
      const dyaw = dx * 0.0065;
      cam.tYaw += dyaw;
      cam.velYaw = clamp(cam.velYaw * 0.45 + dyaw * 15, -2.5, 2.5);
      cam.tPitch = clamp(cam.tPitch + dy * 0.0042, -0.58, 0.62);
      hoveredIdx = -1;
    } else {
      const hit = pickRegionAt(e.offsetX, e.offsetY);
      if (hit !== hoveredIdx) {
        hoveredIdx = hit;
        canvas.style.cursor = hit >= 0 ? 'pointer' : 'grab';
        if (typeof opts.onHover === 'function') {
          opts.onHover(
            hit >= 0
              ? {
                  region: REGIONS[hit],
                  x: regScreenX[hit],
                  y: regScreenY[hit],
                  pct: Math.round(clamp(regSigSmooth[hit], 0.05, 0.99) * 100),
                  color: KIND_PAL[REGIONS[hit].kind].css
                }
              : null
          );
        }
      }
    }
  }

  function onPointerUp(e) {
    if (!cam.dragging) return;
    cam.dragging = false;
    try { canvas.releasePointerCapture(cam.pointerId); } catch {}
    canvas.style.cursor = hoveredIdx >= 0 ? 'pointer' : 'grab';
    if (cam.moved < 6 && e) {
      const hit = pickRegionAt(e.offsetX, e.offsetY);
      stimulateRegion(hit >= 0 ? hit : REG_MAP.thal_L, 1.45, true);
    }
  }

  function onPointerLeave() {
    hoveredIdx = -1;
    if (typeof opts.onHover === 'function') opts.onHover(null);
  }

  function onWheel(e) {
    e.preventDefault();
    const factor = Math.exp(-e.deltaY * 0.0011);
    cam.tZoom = clamp(cam.tZoom * factor, 0.62, 2.15);
  }

  function onDblClick() {
    resetCamera();
    triggerGlobalVolley();
  }

  canvas.style.cursor = 'grab';
  canvas.addEventListener('pointerdown', onPointerDown);
  canvas.addEventListener('pointermove', onPointerMove, { passive: true });
  canvas.addEventListener('pointerup', onPointerUp);
  canvas.addEventListener('pointercancel', onPointerUp);
  canvas.addEventListener('pointerleave', onPointerLeave);
  canvas.addEventListener('wheel', onWheel, { passive: false });
  canvas.addEventListener('dblclick', onDblClick);

  function triggerGlobalVolley() {
    if (paused || disposed || document.hidden) return;
    stimulateRegion(REG_MAP.thal_L, 1.48, true);
    const t1 = setTimeout(() => { timers.delete(t1); if (!disposed) stimulateRegion(REG_MAP.pfc_L, 1.32, true); }, 95);
    const t2 = setTimeout(() => { timers.delete(t2); if (!disposed) stimulateRegion(REG_MAP.wern_R, 1.28, true); }, 190);
    timers.add(t1);
    timers.add(t2);
  }

  function resetCamera() {
    cam.tYaw = DEFAULT_YAW;
    cam.tPitch = DEFAULT_PITCH;
    cam.tZoom = 1.0;
    cam.velYaw = 0;
  }

  function dispose() {
    if (disposed) return;
    disposed = true;
    cancelAnimationFrame(rafId);
    resizeObs.disconnect();
    for (const tid of timers) clearTimeout(tid);
    timers.clear();

    canvas.removeEventListener('pointerdown', onPointerDown);
    canvas.removeEventListener('pointermove', onPointerMove);
    canvas.removeEventListener('pointerup', onPointerUp);
    canvas.removeEventListener('pointercancel', onPointerUp);
    canvas.removeEventListener('pointerleave', onPointerLeave);
    canvas.removeEventListener('wheel', onWheel);
    canvas.removeEventListener('dblclick', onDblClick);

    for (const v of glVaos) gl.deleteVertexArray(v);
    for (const b of glBuffers) gl.deleteBuffer(b);
    for (const t of glTextures) gl.deleteTexture(t);
    for (const f of glFbos) gl.deleteFramebuffer(f);
    for (const r of glRbos) gl.deleteRenderbuffer(r);
    for (const p of glPrograms) gl.deleteProgram(p);
  }

  rafId = requestAnimationFrame(renderFrame);

  return {
    regions: REGIONS,
    setMode(nextMode) {
      mode = nextMode;
      stimulateRegion(REG_MAP.thal_L, 1.15, false);
    },
    setBusy(flag) {
      aiBusy = Boolean(flag);
      if (aiBusy) triggerGlobalVolley();
    },
    setPaused(flag) {
      paused = Boolean(flag);
      if (paused || document.hidden) {
        cancelAnimationFrame(rafId); rafId = lastTs = 0;
      } else if (!rafId && !disposed) rafId = requestAnimationFrame(renderFrame);
      return paused;
    },
    setQuality(next) {
      if (quality === next) return;
      quality = next;
      applyViewportSize(cssW,cssH);
    },
    setAutoSpin(flag) {
      autoSpin = Boolean(flag);
      return autoSpin;
    },
    setSpeed(mult) {
      simSpeed = clamp(Number.isFinite(mult) ? mult : 1, 0, 2.5);
      return simSpeed;
    },
    stimulateRegion,
    triggerGlobalVolley,
    resetCamera,
    dispose
  };
}

  window.createPrismBrain3D = createPrismBrain3D;
})();
