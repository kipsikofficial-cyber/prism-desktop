// Minimal, zero-dependency, 100% offline ISO/IEC 18004 QR Code encoder (Byte mode, EC Level L, Versions 1..10)
(function (root) {
  'use strict';

  // GF(256) with primitive polynomial 0x11d
  const EXP = new Uint8Array(512);
  const LOG = new Uint8Array(256);
  for (let i = 0, x = 1; i < 255; i++) {
    EXP[i] = x;
    LOG[x] = i;
    x <<= 1;
    if (x & 0x100) x ^= 0x11d;
  }
  for (let i = 255; i < 512; i++) EXP[i] = EXP[i - 255];

  function gfMul(a, b) {
    return (a === 0 || b === 0) ? 0 : EXP[LOG[a] + LOG[b]];
  }
  function rsPoly(deg) {
    let p = [1];
    for (let i = 0; i < deg; i++) {
      const next = new Array(p.length + 1).fill(0);
      const factor = EXP[i];
      for (let j = 0; j < p.length; j++) {
        next[j] ^= p[j];
        next[j + 1] ^= gfMul(p[j], factor);
      }
      p = next;
    }
    return p;
  }
  function rsEncode(data, ecCount) {
    const gen = rsPoly(ecCount);
    const out = new Uint8Array(ecCount);
    for (let i = 0; i < data.length; i++) {
      const factor = data[i] ^ out[0];
      out.copyWithin(0, 1);
      out[ecCount - 1] = 0;
      if (factor !== 0) {
        for (let j = 0; j < ecCount; j++) {
          out[j] ^= gfMul(gen[j + 1], factor);
        }
      }
    }
    return out;
  }

  // Version specs for EC Level L: [totalCodewords, ecPerBlock, numBlocksGroup1, dataPerBlockG1, numBlocksGroup2, dataPerBlockG2, alignmentCenters]
  const VERSIONS = [
    null,
    [26, 7, 1, 19, 0, 0, []],
    [44, 10, 1, 34, 0, 0, [6, 18]],
    [70, 15, 1, 55, 0, 0, [6, 22]],
    [100, 20, 1, 80, 0, 0, [6, 26]],
    [134, 26, 1, 108, 0, 0, [6, 30]],
    [172, 18, 2, 68, 0, 0, [6, 34]],
    [196, 20, 2, 78, 0, 0, [6, 22, 38]],
    [242, 24, 2, 97, 0, 0, [6, 24, 42]],
    [292, 30, 2, 116, 0, 0, [6, 26, 46]],
    [346, 18, 2, 68, 2, 69, [6, 28, 50]]
  ];

  function encodeMatrix(text) {
    const bytes = new TextEncoder().encode(String(text || ''));
    let ver = 1;
    for (; ver <= 10; ver++) {
      const sp = VERSIONS[ver];
      const dataCap = sp[2] * sp[3] + sp[4] * sp[5];
      const countBits = ver <= 9 ? 8 : 16;
      const neededBytes = Math.ceil((4 + countBits + bytes.length * 8) / 8);
      if (neededBytes <= dataCap) break;
    }
    if (ver > 10) throw new Error('QR payload too long');

    const sp = VERSIONS[ver];
    const dataCap = sp[2] * sp[3] + sp[4] * sp[5];
    const bits = [];
    const pushBits = (val, len) => { for (let i = len - 1; i >= 0; i--) bits.push((val >> i) & 1); };
    pushBits(0b0100, 4); // Byte mode
    pushBits(bytes.length, ver <= 9 ? 8 : 16);
    for (const b of bytes) pushBits(b, 8);
    const maxBits = dataCap * 8;
    for (let i = 0; i < 4 && bits.length < maxBits; i++) bits.push(0);
    while (bits.length % 8 !== 0) bits.push(0);
    const padBytes = [0xec, 0x11];
    let pi = 0;
    while (bits.length < maxBits) { pushBits(padBytes[pi++ & 1], 8); }

    const dataCw = new Uint8Array(dataCap);
    for (let i = 0; i < dataCap; i++) {
      let v = 0;
      for (let b = 0; b < 8; b++) v = (v << 1) | bits[i * 8 + b];
      dataCw[i] = v;
    }

    // Split into blocks & compute EC
    const ecPerBlock = sp[1];
    const blocks = [];
    const ecBlocks = [];
    let offset = 0;
    for (let i = 0; i < sp[2]; i++) {
      const blk = dataCw.slice(offset, offset + sp[3]);
      offset += sp[3];
      blocks.push(blk);
      ecBlocks.push(rsEncode(blk, ecPerBlock));
    }
    for (let i = 0; i < sp[4]; i++) {
      const blk = dataCw.slice(offset, offset + sp[5]);
      offset += sp[5];
      blocks.push(blk);
      ecBlocks.push(rsEncode(blk, ecPerBlock));
    }

    const interleaved = [];
    const maxDataLen = Math.max(sp[3], sp[5]);
    for (let i = 0; i < maxDataLen; i++) {
      for (const blk of blocks) if (i < blk.length) interleaved.push(blk[i]);
    }
    for (let i = 0; i < ecPerBlock; i++) {
      for (const ec of ecBlocks) interleaved.push(ec[i]);
    }

    const size = ver * 4 + 17;
    const grid = Array.from({ length: size }, () => new Uint8Array(size));
    const isFunc = Array.from({ length: size }, () => new Uint8Array(size));

    const setMod = (r, c, val, fn = 1) => {
      if (r < 0 || c < 0 || r >= size || c >= size) return;
      grid[r][c] = val ? 1 : 0;
      if (fn) isFunc[r][c] = 1;
    };

    // Finder patterns + separators
    const drawFinder = (r0, c0) => {
      for (let dr = -1; dr <= 7; dr++) {
        for (let dc = -1; dc <= 7; dc++) {
          const r = r0 + dr, c = c0 + dc;
          if (r < 0 || c < 0 || r >= size || c >= size) continue;
          const on = (dr >= 0 && dr <= 6 && dc >= 0 && dc <= 6) &&
            (dr === 0 || dr === 6 || dc === 0 || dc === 6 || (dr >= 2 && dr <= 4 && dc >= 2 && dc <= 4));
          setMod(r, c, on ? 1 : 0, 1);
        }
      }
    };
    drawFinder(0, 0);
    drawFinder(0, size - 7);
    drawFinder(size - 7, 0);

    // Alignment patterns
    const centers = sp[6];
    for (const r of centers) {
      for (const c of centers) {
        if (isFunc[r][c]) continue;
        for (let dr = -2; dr <= 2; dr++) {
          for (let dc = -2; dc <= 2; dc++) {
            const on = Math.max(Math.abs(dr), Math.abs(dc)) !== 1;
            setMod(r + dr, c + dc, on ? 1 : 0, 1);
          }
        }
      }
    }

    // Timing patterns
    for (let i = 8; i < size - 8; i++) {
      setMod(6, i, (i & 1) === 0 ? 1 : 0, 1);
      setMod(i, 6, (i & 1) === 0 ? 1 : 0, 1);
    }

    // Reserve format info + dark module
    for (let i = 0; i < 9; i++) { isFunc[8][i] = 1; isFunc[i][8] = 1; }
    for (let i = 0; i < 8; i++) { isFunc[8][size - 1 - i] = 1; isFunc[size - 1 - i][8] = 1; }
    setMod(size - 8, 8, 1, 1);

    // Version info for ver >= 7
    if (ver >= 7) {
      let rem = ver;
      for (let i = 0; i < 12; i++) rem = (rem << 1) ^ ((rem >> 11) * 0x1f25);
      const vbits = (ver << 12) | rem;
      for (let i = 0; i < 18; i++) {
        const bit = (vbits >> i) & 1;
        const a = size - 11 + (i % 3);
        const b = Math.floor(i / 3);
        setMod(a, b, bit, 1);
        setMod(b, a, bit, 1);
      }
    }

    // Place data bits in zigzag
    let bitIdx = 0;
    const totalBits = interleaved.length * 8;
    for (let right = size - 1; right >= 1; right -= 2) {
      if (right === 6) right = 5;
      const upward = ((right + 1) & 2) === 0;
      for (let step = 0; step < size; step++) {
        const r = upward ? (size - 1 - step) : step;
        for (let j = 0; j < 2; j++) {
          const c = right - j;
          if (!isFunc[r][c]) {
            let bit = 0;
            if (bitIdx < totalBits) {
              bit = (interleaved[bitIdx >> 3] >> (7 - (bitIdx & 7))) & 1;
              bitIdx++;
            }
            // Apply mask 0: (r + c) % 2 === 0
            if (((r + c) & 1) === 0) bit ^= 1;
            grid[r][c] = bit;
          }
        }
      }
    }

    // Write format info for EC Level L (01) + Mask 0 (000) -> data = 0b01000
    const fmtData = (0b01 << 3) | 0;
    let rem = fmtData;
    for (let i = 0; i < 10; i++) rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    const fmtBits = ((fmtData << 10) | rem) ^ 0x5412;
    for (let i = 0; i <= 5; i++) setMod(8, i, (fmtBits >> (14 - i)) & 1, 1);
    setMod(8, 7, (fmtBits >> 8) & 1, 1);
    setMod(8, 8, (fmtBits >> 7) & 1, 1);
    setMod(7, 8, (fmtBits >> 6) & 1, 1);
    for (let i = 9; i < 15; i++) setMod(14 - i, 8, (fmtBits >> (14 - i)) & 1, 1);
    for (let i = 0; i < 8; i++) setMod(8, size - 1 - i, (fmtBits >> i) & 1, 1);
    for (let i = 0; i < 7; i++) setMod(size - 1 - i, 8, (fmtBits >> (14 - i)) & 1, 1);

    return { size, grid };
  }

  function toSvg(text, px = 220) {
    const { size, grid } = encodeMatrix(text);
    const quiet = 4;
    const total = size + quiet * 2;
    let d = '';
    for (let r = 0; r < size; r++) {
      for (let c = 0; c < size; c++) {
        if (grid[r][c]) d += `M${c + quiet},${r + quiet}h1v1h-1z`;
      }
    }
    return `<svg xmlns="http://www.w3.org/2000/svg" width="${px}" height="${px}" viewBox="0 0 ${total} ${total}" shape-rendering="crispEdges" role="img" aria-label="QR-код подключения Prism"><rect width="${total}" height="${total}" fill="#ffffff"/><path d="${d}" fill="#09090b"/></svg>`;
  }

  root.PrismQrCode = Object.freeze({ encodeMatrix, toSvg });
})(typeof window === 'undefined' ? globalThis : window);
