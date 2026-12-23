'use strict';
const fs = require('node:fs');
const path = require('node:path');
const vm = require('node:vm');
const assert = require('node:assert/strict');

const root = path.resolve(__dirname, '../..');
const v7Src = fs.readFileSync(path.join(root, 'dist/scripts/prism-v7.js'), 'utf8');
const toolsSrc = fs.readFileSync(path.join(root, 'dist/scripts/tools-studio.js'), 'utf8');
const pluginsSrc = fs.readFileSync(path.join(root, 'dist/scripts/plugins.js'), 'utf8');
const htmlSrc = fs.readFileSync(path.join(root, 'dist/index.html'), 'utf8');
const cssSrc = fs.readFileSync(path.join(root, 'dist/styles/prism-v7.css'), 'utf8');
const coreSrc = fs.readFileSync(path.join(root, 'dist/scripts/core.js'), 'utf8');

// 1. Verify prism-v7.js & tools-studio.js load cleanly and expose expected API
function makeMockDom() {
  const elements = new Map();
  function mkEl(id, tag = 'div') {
    const el = {
      id,
      tagName: tag.toUpperCase(),
      hidden: false,
      innerHTML: '',
      textContent: '',
      title: '',
      value: '',
      checked: false,
      style: {},
      dataset: {},
      _classes: new Set(),
      _listeners: {},
      classList: {
        add(c) { el._classes.add(c); },
        remove(c) { el._classes.delete(c); },
        toggle(c, f) { if (f) el._classes.add(c); else el._classes.delete(c); },
        contains(c) { return el._classes.has(c); }
      },
      setAttribute(k, v) { el[k] = v; },
      getAttribute(k) { return el[k] || null; },
      addEventListener(ev, fn) { (el._listeners[ev] ||= []).push(fn); },
      querySelector(sel) {
        if (sel === '.pp-seg') return elements.get('ppSegMock') || null;
        return null;
      },
      querySelectorAll() { return []; },
      appendChild(child) { if (child.id) elements.set(child.id, child); return child; },
      contains() { return false; }
    };
    if (id) elements.set(id, el);
    return el;
  }
  const body = mkEl('body', 'body');
  mkEl('googleChipBtn', 'button');
  mkEl('googleChipAvatar', 'div');
  mkEl('googleChipName', 'span');
  mkEl('googleChipSub', 'span');
  mkEl('googleChipRight', 'span');
  mkEl('personalProviderBar', 'div');
  mkEl('ppSegMock', 'div');
  mkEl('personalReasonBtn', 'button');
  mkEl('personalAutoModelLbl', 'span');
  mkEl('personalVerifyBtn', 'button');

  const doc = {
    readyState: 'complete',
    body,
    getElementById(id) { return elements.get(id) || null; },
    createElement(tag) { return mkEl('', tag); },
    addEventListener() {}
  };
  return { doc, elements };
}

const { doc, elements } = makeMockDom();
const store = new Map();
const nativeCalls = [];
const sandbox = {
  window: null,
  document: doc,
  localStorage: {
    getItem: k => store.has(k) ? store.get(k) : null,
    setItem: (k, v) => store.set(k, String(v)),
    removeItem: k => store.delete(k)
  },
  IS_TAURI: true,
  nativeCall: async (cmd, payload) => {
    nativeCalls.push({ cmd, payload });
    if (cmd === 'accountsList') {
      return {
        accounts: [
          { id: 'acc_o1', provider: 'openai', auth_mode: 'api_key', display_name: 'ChatGPT Primary', enabled: true, connection_status: 'connected', is_global_active: true, is_provider_active: true, subscription_tier: 'Plus', usage_limits: { five_hour_remaining_pct: 82, reset_text: '2ч' } },
          { id: 'acc_c1', provider: 'anthropic', auth_mode: 'api_key', display_name: 'Claude Broken', enabled: true, connection_status: 'needs_auth', is_global_active: false, is_provider_active: false },
          { id: 'acc_g1', provider: 'gemini', auth_mode: 'api_key', display_name: 'Gemini Live', enabled: true, connection_status: 'connected', is_global_active: false, is_provider_active: true }
        ],
        active_by_provider: { openai: 'acc_o1', gemini: 'acc_g1' },
        global_active_account_id: 'acc_o1',
        routing: { auto_failover: true, cross_provider_fallback: true, provider_fallback_order: ['openai', 'anthropic', 'gemini'] }
      };
    }
    if (cmd === 'servicesCatalog') return { services: [] };
    if (cmd === 'servicesListAccounts') return { accounts: [] };
    if (cmd === 'memoryGetState') return { config: { enabled: true }, items: [{ id: 'm1', content: 'Prefer Russian', scope: 'personal', category: 'style' }] };
    if (cmd === 'continuityList') return { tasks: [] };
    return { ok: true };
  },
  toast: () => {},
  setTimeout: () => 1,
  clearTimeout: () => {},
  Event: function (t) { this.type = t; }
};
sandbox.window = sandbox;

vm.runInNewContext(toolsSrc, sandbox, { filename: 'tools-studio.js' });
vm.runInNewContext(v7Src, sandbox, { filename: 'prism-v7.js' });
assert.ok(sandbox.PrismV7, 'window.PrismV7 must be defined');
assert.ok(sandbox.PrismToolsStudio, 'window.PrismToolsStudio must be defined');

// 2. Test Honest Economical Model Selection in Personal Mode
const modelsWith62 = [
  { id: 'gpt-5', name: 'GPT-5', provider: 'openai' },
  { id: 'gpt-6.2-instant', name: 'GPT-6.2 Instant', provider: 'openai' },
  { id: 'gpt-4.1-mini', name: 'GPT-4.1 Mini', provider: 'openai' }
];
const pick1 = sandbox.PrismV7.pickPersonalEconomicalModel('openai', modelsWith62);
assert.equal(pick1.id, 'gpt-6.2-instant', 'Must prioritize GPT-6.2 Instant when genuinely available');

const modelsWithout62 = [
  { id: 'gpt-5', name: 'GPT-5', provider: 'openai' },
  { id: 'gpt-4.1-mini', name: 'GPT-4.1 Mini', provider: 'openai' },
  { id: 'claude-haiku-4-5', name: 'Claude Haiku 4.5', provider: 'anthropic' },
  { id: 'gemini-2.5-flash-lite', name: 'Gemini 2.5 Flash Lite', provider: 'gemini' }
];
const pick2 = sandbox.PrismV7.pickPersonalEconomicalModel('openai', modelsWithout62);
assert.equal(pick2.id, 'gpt-4.1-mini', 'Must select closest genuine economical model when GPT-6.2 Instant is unavailable');
assert.notEqual(pick2.name, 'GPT-6.2 Instant', 'Must NEVER mislabel another model as GPT-6.2 Instant');

assert.equal(sandbox.PrismV7.pickPersonalEconomicalModel('anthropic', modelsWithout62).id, 'claude-haiku-4-5');
assert.equal(sandbox.PrismV7.pickPersonalEconomicalModel('gemini', modelsWithout62).id, 'gemini-2.5-flash-lite');

// 3. Test Built-in Tools Studio math utilities
assert.ok(sandbox.PrismToolsStudio.contrastRatio('#ffffff', '#000000') > 20, 'Contrast ratio black/white must be ~21:1');
assert.ok(sandbox.PrismToolsStudio.estimateTokens('Привет мир, это тест Prism') > 5, 'Token estimator must work');

// 4. Test ChatGPT-style User Profile & Working-Only AI Switcher
(async () => {
  await sandbox.PrismV7.refreshAll();

  // Lower-left corner must show User Profile (not ChatGPT account name)
  assert.equal(elements.get('googleChipName').textContent, 'Профиль');
  assert.ok(elements.get('googleChipSub').textContent.length > 0, 'Footer chip subtitle must display active AI status');

  sandbox.PrismV7.saveUserProfile({ displayName: 'Максим', handle: 'Дизайнер' });
  assert.equal(elements.get('googleChipName').textContent, 'Максим');

  // Working-only providers: anthropic is needs_auth so it MUST be excluded!
  const working = sandbox.PrismV7.getWorkingProviders();
  assert.deepEqual(Array.from(working), ['openai', 'gemini'], 'Disconnected/needs_auth providers must be excluded from switcher');

  // Personal provider bar renders real SVG logos for working providers only
  const segHtml = elements.get('ppSegMock').innerHTML;
  assert.ok(segHtml.includes('<svg'), 'Provider bar must render vector SVG brand logos');
  assert.ok(segHtml.includes('ChatGPT') && segHtml.includes('Gemini'), 'Working providers must appear');
  assert.ok(!segHtml.includes('Claude'), 'Disconnected Claude must NOT appear in switcher');

  // Failover banner
  sandbox.PrismV7.showAccountSwitchBanner({
    from_account_name: 'ChatGPT Primary',
    to_account_name: 'Gemini Live',
    to_provider: 'gemini',
    reason: 'RATE_LIMIT'
  });
  const toastEl = elements.get('accountSwitchToast');
  assert.ok(toastEl && !toastEl.hidden, 'Account switch banner must appear on failover');
  assert.ok(toastEl.innerHTML.includes('Gemini Live'));
  assert.ok(toastEl.innerHTML.includes('Контекст задачи'));

  // 5. Verify HTML/CSS/Plugins/Settings consistency
  assert.ok(htmlSrc.includes('id="personalProviderBar"'), 'Personal provider bar must exist in index.html');
  assert.ok(htmlSrc.includes('id="personalVerifyBtn"'), 'API verify button must exist in index.html');
  assert.ok(htmlSrc.includes('id="navToolsStudioBtn"'), 'Built-in Tools button must exist in sidebar');
  assert.ok(htmlSrc.includes('scripts/tools-studio.js'), 'tools-studio.js must be loaded');
  assert.ok(!htmlSrc.includes('v4.10.0'), 'No stale v4.10.0 in index.html');
  assert.ok(pluginsSrc.includes('"modeling": "Моделирование и 3D"'), 'Modeling plugin category must exist');
  assert.ok(pluginsSrc.includes('"optimization": "Оптимизация"'), 'Optimization plugin category must exist');
  assert.ok(pluginsSrc.includes("id: 'blender-glb-pipeline'"), 'Modeling plugins must be registered');
  assert.ok(pluginsSrc.includes("id: 'web-vitals-booster'"), 'Optimization plugins must be registered');
  assert.ok(cssSrc.includes('body[data-space="personal"] #modelBtn'), 'Personal mode must hide raw coding model picker');
  assert.ok(!coreSrc.includes('typeof parsePcActions'), 'Dot parsePcActions typo bug must stay fixed');
  assert.ok(coreSrc.includes('accountsList: \'accounts_list\''), 'TAURI_CMD_MAP must expose Prism 7.0 commands');

  // 6. Verify Installer & Build Script Reliability Hardening
  const buildRs = fs.readFileSync(path.join(root, 'src-tauri/build.rs'), 'utf8');
  assert.ok(buildRs.includes('emit_rerun_recursive'), 'build.rs must recursively track dist/ assets');
  const macUpd = fs.readFileSync(path.join(root, 'Install-Prism-macOS.command'), 'utf8');
  assert.ok(macUpd.includes('--locked'), 'macOS updater must build with --locked');
  const winUpd = fs.readFileSync(path.join(root, 'dev/scripts/build-windows.bat'), 'utf8');
  assert.ok(winUpd.includes('--bundles nsis -- --locked'), 'Windows installer must build NSIS with --locked');

  console.log('OK: Prism 7.0 Profile, Working-Only Auto-Switcher, Real Logos, Built-in Tools Studio, Plugins Pack, and Settings Polish');
})().catch(err => {
  console.error(err);
  process.exit(1);
});
