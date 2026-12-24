#!/usr/bin/env node
'use strict';
const assert = require('assert');
const fs = require('fs');
const path = require('path');

const ROOT = path.resolve(__dirname, '../..');
const HistoryStore = require(path.join(ROOT, 'dist/scripts/history-store.js'));

// 1. Static regression checks for core.js (wasCancelled hoisted, try/finally, no silent paid retry)
const coreJs = fs.readFileSync(path.join(ROOT, 'dist/scripts/core.js'), 'utf8');
assert(coreJs.includes('let wasCancelled = false;\n    let completionStatus = \'completed\';'), 'wasCancelled must be declared in runReply top scope');
assert(!coreJs.includes('let succeeded = false;\n      let wasCancelled = false;'), 'duplicate shadowed wasCancelled inside block must be removed');
assert(coreJs.includes('flushPendingCloudSnapshot'), 'runReply finalizer must flush deferred cloud snapshot');
assert(coreJs.includes('MODEL_NOT_AVAILABLE_FOR_CONNECTION'), 'structured model unavailable error card must exist');
assert(coreJs.includes('scrollToBottomBtn'), 'floating scroll-to-bottom button must exist');
assert(coreJs.includes('reconcileStaleActionsOnLoad'), 'stale running actions must reconcile cleanly on load');

// 2. 125 chats x 215 messages + 2 accounts + Work/Personal + concurrent merge (UUID + revision, NOT text length)
(function testLosslessConcurrentHistory() {
  const localConvs = [];
  const remoteConvs = [];
  for (let c = 0; c < 125; c++) {
    const msgs = [];
    for (let m = 0; m < 215; m++) {
      msgs.push({
        id: `uuid-${c}-${m}`,
        role: m % 2 === 0 ? 'user' : 'assistant',
        text: `chat ${c} msg ${m}`,
        revision: 1,
        updatedMs: 1000 + m
      });
    }
    localConvs.push({ id: `conv-${c}`, title: `Chat ${c}`, space: c % 2 === 0 ? 'personal' : 'work', revision: 1, updatedMs: 2000 + c, msgs });
    remoteConvs.push({
      id: `conv-${c}`,
      title: `Chat ${c}`,
      space: c % 2 === 0 ? 'personal' : 'work',
      revision: 2,
      updatedMs: 3000 + c,
      msgs: [
        ...msgs.slice(0, 214),
        // Shorter edited message with HIGHER revision MUST win over longer older revision
        { id: `uuid-${c}-214`, role: 'user', text: 'short v2', revision: 2, updatedMs: 5000 },
        // Concurrent branch message added remotely
        { id: `uuid-${c}-remote-new`, role: 'assistant', parentTurnId: `uuid-${c}-214`, text: 'remote reply', revision: 1, updatedMs: 5001 }
      ]
    });
  }
  const merged = HistoryStore.mergeConversations(localConvs, remoteConvs, []);
  assert.strictEqual(merged.length, 125, 'All 125 chats preserved');
  const sample = merged.find(x => x.id === 'conv-0');
  assert.strictEqual(sample.msgs.length, 216, 'All 215 + 1 concurrent branch preserved');
  const edited = sample.msgs.find(x => x.id === 'uuid-0-214');
  assert.strictEqual(edited.text, 'short v2', 'Higher revision must win even if text is shorter');

  // Tombstone test
  const afterDelete = HistoryStore.mergeConversations(merged, [], ['conv-10']);
  assert.strictEqual(afterDelete.length, 124, 'Deleted chat tombstone respected');

  // Secret scrubbing test
  const scrubbed = HistoryStore.stripSecretsDeep({ apiKey: 'sk-123456789012345678901234', text: 'key sk-proj-123456789012345678901234' });
  assert.strictEqual(scrubbed.apiKey, undefined, 'Secret key field stripped');
  assert(!scrubbed.text.includes('sk-proj-'), 'Inline secret value redacted');
})();

// 3. Rust contract checks (agy_session partial status, api.rs idle/total timeout + HTML 200 guard, bridge.rs no empty 200 sync)
const agyRs = fs.readFileSync(path.join(ROOT, 'src-tauri/src/agy_session.rs'), 'utf8');
assert(agyRs.includes('pub completion_status: String'), 'AgyTurnOutput must expose completion_status');
assert(agyRs.includes('"partial_eof"'), 'agy_session must distinguish unexpected EOF');
assert(agyRs.includes('"partial_error"'), 'agy_session must distinguish partial error');

const apiRs = fs.readFileSync(path.join(ROOT, 'src-tauri/src/api.rs'), 'utf8');
assert(apiRs.includes('is_html_payload'), 'api.rs must reject HTML 200 responses');
assert(apiRs.includes('resp.chunk()'), 'api.rs must read chunks with per-chunk idle timeout reset');

const bridgeRs = fs.readFileSync(path.join(ROOT, 'src-tauri/src/bridge.rs'), 'utf8');
assert(!bridgeRs.includes('"gpt-6.3-astra"'), 'bridge.rs must not hardcode nonexistent fallback model');
assert(bridgeRs.includes('"syncMode": "bridge_v2_full"') && bridgeRs.includes('bridge_sync_desktop_chats'), 'bridge /api/sync must perform full 2-way chat sync');
assert(bridgeRs.includes('MODEL_NOT_AVAILABLE_FOR_CONNECTION'), 'bridge.rs must reject incompatible model/provider');

console.log('[PASS] Prism 9.3.17 stability & contract regression tests passed.');

// 4. Deep audit 9.3.17 checks
assert(coreJs.includes("cancelActiveAction: 'cancel_model_request'"), 'cancelActiveAction must map to cancel_model_request');
assert(coreJs.includes("attachments: attachmentsList.length ? attachmentsList : undefined"), 'dispatchMessage must attach pendingAttachments');
assert(coreJs.includes("key === 'deepseek'"), 'DeepSeek must have its own icon, not OpenAI logo');
assert(apiRs.includes('async fn call_rest_sse_for_account'), 'Real SSE streaming for API keys must exist');
assert(apiRs.includes('pub image_base64: Option<String>'), 'AccountCallOptions must carry image_base64');
const themeCss = fs.readFileSync(path.join(ROOT, 'dist/styles/prism-themes-v9.css'), 'utf8');
assert(!themeCss.includes('repeating-linear-gradient(0deg, rgba(0, 0, 0, 0.15)'), 'Harsh CRT scanlines must be removed from Terminal theme');
assert(!themeCss.includes('data-prism-style='), 'No stale data-prism-style selectors allowed');
console.log('[PASS] Prism 9.3.17 deep audit checks passed.');

// 5. v9.3.17 scroll, step-badge, anti-jump plugins, settings & QR checks
assert(!coreJs.includes('Шаг ${step} / ${maxSteps}'), 'Must not display x/20 step denominator');
assert(coreJs.includes('window.__prismChatPinnedBottom'), 'Sticky bottom scroll pin must be present');
assert(!coreJs.includes('Smooth scroll-to-bottom glide helper'), 'Competing MutationObserver scroll must be removed');
const pluginsJs = fs.readFileSync(path.join(ROOT, 'dist/scripts/plugins.js'), 'utf8');
assert(pluginsJs.includes('_lastStripSig'), 'Plugin strip must memoize DOM to prevent jumping while typing');
const bridgeJs = fs.readFileSync(path.join(ROOT, 'dist/scripts/bridge.js'), 'utf8');
assert(bridgeJs.includes('PrismQrCode?.toSvg'), 'Bridge modal must render live QR code');
assert(themeCss.includes('.sv4-qr-frame'), 'Settings redesign & QR styling must exist');
console.log('[PASS] Prism 9.3.17 scroll, steps, plugins, settings & QR checks passed.');

// 6. v9.3.17 app alias close_app/open_app + readable v7 accounts modal checks
assert(bridgeRs.includes('fn expand_bridge_app_aliases'), 'bridge.rs must resolve Russian/English app aliases');
assert(bridgeRs.includes('"zoom.us"') && bridgeRs.includes('"зум"'), 'bridge.rs must map зум/zoom to zoom.us');
assert(bridgeRs.includes('is_proc_running'), 'bridge.rs close_app must verify actual running processes');
assert(themeCss.includes('.v7-hub-tab.active') && themeCss.includes('.v7-badge.ok'), 'v7 accounts hub active tab/badge contrast must be styled');
assert(fs.statSync(path.join(ROOT, 'README.md')).size > 200, 'macOS README.md must not be empty');
console.log('[PASS] Prism 9.3.17 close_app aliases & accounts contrast checks passed.');

// 7. v9.3.17 complete /api/pc/control toolset for AI agent
for (const act of ['"media"', '"brightness"', '"clipboard_get"', '"clipboard_set"', '"lock"', '"sleep"', '"shutdown"']) {
  assert(bridgeRs.includes(act), `bridge.rs must handle ${act} for AI PC agent`);
}
console.log('[PASS] Prism 9.3.17 complete AI PC bridge checks passed.');

// 8. v9.3.17 full 2-way bridge chat sync + alive Settings Studio checks
assert(bridgeRs.includes('fn merge_bridge_sync_payload'), 'bridge.rs must implement lossless chat merge');
assert(coreJs.includes('bridgeSyncDesktopChats:') && coreJs.includes('window.syncBridgeChatsNow'), 'core.js must wire real-time bridge chat sync');
assert(coreJs.includes('sv4-studio-grid') && coreJs.includes('sv4ExportBackupBtn'), 'Settings Studio visual theme cards and JSON backup must exist');
assert(themeCss.includes('@keyframes sv4TabReveal') && themeCss.includes('.sv4-mini-preview'), 'Alive Settings Studio CSS must exist');
console.log('[PASS] Prism 9.3.17 full chat sync & alive Settings Studio checks passed.');

// 9. v9.3.17 dual-mode welcome gate (3 AI Giants OR Prism ID)
const idxHtml = fs.readFileSync(path.join(ROOT, 'dist/index.html'), 'utf8');
assert(!idxHtml.includes('3 ИИ-гиганта'), 'Must not contain 3 ИИ-гиганта label');
assert(idxHtml.includes('id="wgPrismIdRow"') && idxHtml.includes('id="wgPrismIdPane"'), 'Welcome gate must have centered Prism ID colored panel');
assert(coreJs.includes("row.setAttribute('data-prov', prov)"), 'Provider cards must carry data-prov for colored styling');
assert(themeCss.includes('#welcomeGate .wg-card[data-prov="gemini"]'), 'Colored welcome panels CSS must exist');
console.log('[PASS] Prism 9.3.17 dual-mode welcome gate checks passed.');
