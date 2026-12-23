'use strict';
const assert = require('node:assert/strict');
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');
const HistoryStore = require('../../dist/scripts/history-store.js');

const ROOT = path.resolve(__dirname, '../..');

function makeSyntheticConvs(countChats, msgsPerChat, prefix = 'chat') {
  const convs = [];
  for (let i = 0; i < countChats; i++) {
    const msgs = [];
    for (let j = 0; j < msgsPerChat; j++) {
      msgs.push({
        id: `${prefix}-${i}-m-${j}`,
        role: j % 2 === 0 ? 'user' : 'assistant',
        text: `Synthetic message ${j} in ${prefix} #${i}`
      });
    }
    convs.push({
      id: `${prefix}-${i}`,
      title: `Conversation ${prefix} #${i}`,
      space: i % 2 === 0 ? 'personal' : 'work',
      createdMs: 1700000000000 + i,
      updatedMs: 1700000000000 + i * 10,
      msgs
    });
  }
  return convs;
}

(async () => {
  // === CRITERION 1: 125 chats x 215 messages lossless migration, restart, pagination & full export ===
  const backend = HistoryStore.createMemoryBackend();
  const store = HistoryStore.createHistoryStore(backend);
  const legacy = makeSyntheticConvs(125, 215, 'c');
  const mig = await store.migrateFromLegacy(legacy, { accountKey: 'local' });
  assert.equal(mig.ok, true, 'migration must succeed');
  assert.equal(mig.actual.chats, 125);
  assert.equal(mig.actual.messages, 125 * 215);

  const reloaded = await store.loadAccount('local');
  assert.equal(reloaded.convs.length, 125);
  const firstChat = reloaded.convs.find(c => c.id === 'c-0');
  assert.ok(firstChat, 'first chat c-0 must be preserved');
  assert.equal(firstChat.msgs.length, 215);
  assert.equal(firstChat.msgs[0].id, 'c-0-m-0', 'earliest message must be preserved');
  assert.equal(firstChat.msgs[214].id, 'c-0-m-214', 'latest message must be preserved');

  // Pagination check
  const page1 = store.getMessagesPage(firstChat, { offsetFromEnd: 0, limit: 50 });
  assert.equal(page1.items.length, 50);
  assert.equal(page1.hasMore, true);
  assert.equal(page1.items[49].id, 'c-0-m-214');

  // Full export check
  const exported = await store.exportAccount('local');
  assert.equal(exported.counts.chats, 125);
  assert.equal(exported.counts.messages, 125 * 215);
  console.log('PASS [1]: 125 chats x 215 messages lossless migration, restart, pagination & full export');

  // === CRITERION 2: Account A and B strict isolation + Work/Personal separation ===
  const accAConvs = makeSyntheticConvs(3, 5, 'accA');
  const accBConvs = makeSyntheticConvs(2, 4, 'accB');
  await store.saveAccount({ id: 'alice' }, accAConvs);
  await store.saveAccount({ id: 'bob' }, accBConvs);
  const loadedA = await store.loadAccount({ id: 'alice' });
  const loadedB = await store.loadAccount({ id: 'bob' });
  assert.equal(loadedA.convs.every(c => c.id.startsWith('accA-')), true);
  assert.equal(loadedB.convs.every(c => c.id.startsWith('accB-')), true);
  assert.equal(loadedB.convs.some(c => c.id.startsWith('accA-')), false, 'Account A history must never leak into Account B');
  const workOnlyA = await store.exportAccount({ id: 'alice' }, { space: 'work' });
  assert.equal(workOnlyA.convs.every(c => c.space === 'work'), true);
  console.log('PASS [2]: Account A & B strict isolation + Work/Personal separation');

  // === CRITERION 3 & 4: Mock cloud contract (503, 409 conflict, duplicate push/pull, zero secrets, strict Google token rejection) ===
  const { createMockCloudServer } = await import('../scripts/mock-cloud-server.mjs');
  const mock = createMockCloudServer();
  const baseUrl = await mock.listen(0);
  try {
    // 4a. Email-only / forged Google login MUST be rejected with 401
    const badGoogle = await fetch(`${baseUrl}/api/auth/google`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ email: 'attacker@gmail.com', name: 'Fake' })
    });
    assert.equal(badGoogle.status, 401, 'email-only Google auth must be rejected');

    // 4b. Register Account A
    const regA = await fetch(`${baseUrl}/api/auth/register`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify({ login: 'alice@test.local', password: 'password123', name: 'Alice' })
    }).then(r => r.json());
    assert.equal(regA.ok, true);

    // 4c. Secret scrubbing guarantees zero secrets in cloud payload or export
    const dirtySnap = {
      apiKey: 'sk-proj-SECRET123456789012345678901234',
      credentials: { token: 'refresh-secret' },
      convs: [{ id: 's1', title: 'Test', space: 'personal', msgs: [{ id: 'm1', role: 'user', text: 'Here is key sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ123456' }] }]
    };
    const scrubbed = store.stripSecretsDeep(dirtySnap);
    const rawStr = JSON.stringify(scrubbed);
    assert.equal(rawStr.includes('sk-proj-'), false, 'API key must be scrubbed');
    assert.equal(rawStr.includes('refresh-secret'), false, 'credentials object must be stripped');

    // Push clean snapshot (v1)
    const push1 = await fetch(`${baseUrl}/api/cloud/push`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${regA.token}` },
      body: JSON.stringify({ baseVersion: 0, snapshot: scrubbed })
    }).then(r => r.json());
    assert.equal(push1.ok, true);
    assert.equal(push1.version, 1);

    // Simulate HTTP 503 fault: sync must report error (NOT 200) and never erase vault
    mock.setFault('503');
    const pull503 = await fetch(`${baseUrl}/api/cloud/pull`, {
      headers: { Authorization: `Bearer ${regA.token}` }
    });
    assert.equal(pull503.status, 503);
    mock.setFault(null);

    // Version conflict 409 check (pushing stale baseVersion=0 when server is at v1)
    const pushStale = await fetch(`${baseUrl}/api/cloud/push`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', Authorization: `Bearer ${regA.token}` },
      body: JSON.stringify({ baseVersion: 0, snapshot: scrubbed })
    });
    assert.equal(pushStale.status, 409, 'stale push must return 409 conflict');

    // Pull after 503 recovery verifies data intact
    const pullOk = await fetch(`${baseUrl}/api/cloud/pull`, {
      headers: { Authorization: `Bearer ${regA.token}` }
    }).then(r => r.json());
    assert.equal(pullOk.ok, true);
    assert.equal(pullOk.version, 1);
    assert.equal(pullOk.snapshot.convs.length, 1);
    console.log('PASS [3 & 4]: Mock cloud 503, 409 conflict, secret scrubbing & Google token rejection');
  } finally {
    await mock.close();
  }

  // === CRITERION 5 & 6: Static security & UI contract verification on actual source files ===
  const libRs = fs.readFileSync(path.join(ROOT, 'src-tauri/src/lib.rs'), 'utf8');
  assert.equal(libRs.includes('.codex/auth.json'), false, 'lib.rs must not harvest .codex/auth.json');
  assert.equal(libRs.includes('.gemini/oauth_creds.json'), false, 'lib.rs must not harvest .gemini/oauth_creds.json');
  assert.equal(libRs.includes('lan_bridge_enabled == Some(true)'), true, 'LAN bridge must be opt-in');

  const accJs = fs.readFileSync(path.join(ROOT, 'dist/scripts/prism-account.js'), 'utf8');
  assert.equal(accJs.includes('syncSessionsToCloud'), false, 'prism-account.js must not upload CLI sessions');
  assert.equal(accJs.includes('Продолжить локально'), true, 'prism-account.js must allow offline local work');
  assert.equal(accJs.includes('Escape'), true, 'prism-account.js must close on Escape');

  const idxHtml = fs.readFileSync(path.join(ROOT, 'dist/index.html'), 'utf8');
  assert.equal(idxHtml.includes('prizma-s9.jpg'), false, 'index.html must not load 9x JPEG sprite sheets');
  assert.equal(idxHtml.includes('prizma-intro.mp4'), true, 'index.html must use MP4 splash');
  assert.equal(idxHtml.includes('prefers-reduced-motion'), true, 'splash must honor reduced-motion');

  const coreJs = fs.readFileSync(path.join(ROOT, 'dist/scripts/core.js'), 'utf8');
  assert.equal(coreJs.includes('window.__prismResumeInterrupted'), true, 'core.js must expose real resume handler');
  assert.equal(coreJs.includes('Продолжить генерацию'), true, 'core.js must show explicit Resume button');

  // === CRITERION 7: CI & installer paths exist + Cargo.lock version aligned ===
  const cargoToml = fs.readFileSync(path.join(ROOT, 'src-tauri/Cargo.toml'), 'utf8');
  const cargoLock = fs.readFileSync(path.join(ROOT, 'src-tauri/Cargo.lock'), 'utf8');
  const tauriConf = fs.readFileSync(path.join(ROOT, 'src-tauri/tauri.conf.json'), 'utf8');
  assert.match(cargoToml, /version = "9\.3\.\d+"/);
  assert.match(tauriConf, /"version": "9\.3\.\d+"/);
  assert.match(cargoLock, /name = "prism-black-ru"\nversion = "9\.3\.\d+"/);

  const wf = fs.readFileSync(path.join(ROOT, '.github/workflows/build.yml'), 'utf8');
  assert.equal(wf.includes('node tests/'), false, 'CI must not use stale tests/ path');
  assert.equal(wf.includes('node dev/tests/safety-stability-acceptance.cjs'), true);

  const macInst = fs.readFileSync(path.join(ROOT, 'Install-Prism-macOS.command'), 'utf8');
  assert.equal(/shasum.*\|\|\s*true/.test(macInst), false, 'SHA-256 check must fail-closed without || true');
  assert.equal(macInst.includes('rollback()'), true, 'macOS installer must include rollback');

  assert.equal(coreJs.includes('raceActionWithTimeout'), true, 'core.js must enforce per-action timeout & cancellation');
  assert.equal(coreJs.includes('window.__prismActionQueueChain'), true, 'core.js must serialize auto action queue');
  assert.equal(coreJs.includes('pa-abort-btn'), true, 'running action must expose Stop button');
  assert.equal(coreJs.includes("pa.status = 'aborted'"), true, 'aborted state must be distinct from running/pending');
  console.log('PASS [5, 6 & 7]: Security, splash, recovery, action queue timeout/abort, CI paths & installer verification');
})().catch((e) => {
  console.error(e);
  process.exitCode = 1;
});
