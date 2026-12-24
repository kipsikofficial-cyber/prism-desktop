#!/usr/bin/env node
// Prism Black RU 7.6.6 — Ultra-Low-Token Gaming Co-Op + Live Stream Telegram Mini App (Roblox & Minecraft)
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import http from 'node:http';
import os from 'node:os';
import path from 'node:path';

const args = process.argv.slice(2);
const cmd = args[0] || 'help';

function getFlag(name, def = '') {
  const idx = args.indexOf(`--${name}`);
  if (idx === -1) return def;
  const val = args[idx + 1];
  return (val && !val.startsWith('--')) ? val : 'true';
}
function hasFlag(name) {
  return args.includes(`--${name}`);
}

// Shared live state for Telegram Mini App & Bot
const liveState = {
  game: cmd === 'mc-join' ? 'Minecraft' : 'Roblox',
  status: 'Запуск…',
  currentTask: 'Ожидание команды',
  llmCalls: 0,
  localHits: 0,
  chatLog: [],
  lastFramePath: path.join(os.tmpdir(), 'prism_roblox_frame.png'),
  lastFrameAt: 0,
  taskQueue: [],
  mcBotChild: null,
  autoBuy: hasFlag('autobuy'),
  rarities: getFlag('rarities', 'Secret,Brainrot God,Mythic').split(',').map(s => s.trim().toLowerCase()).filter(Boolean),
  paused: false
};

function pushLog(sender, text) {
  const entry = {
    t: new Date().toLocaleTimeString('ru-RU', { hour: '2-digit', minute: '2-digit', second: '2-digit' }),
    sender: String(sender || 'Prism'),
    text: String(text || '').slice(0, 260)
  };
  liveState.chatLog.push(entry);
  if (liveState.chatLog.length > 40) liveState.chatLog.shift();
  console.log(`[${entry.t}] ${entry.sender}: ${entry.text}`);
}

function openNativeUrl(url) {
  if (process.platform === 'darwin') spawnSync('open', [url], { stdio: 'ignore' });
  else if (process.platform === 'win32') spawnSync('cmd', ['/c', 'start', '', url], { stdio: 'ignore' });
  else spawnSync('xdg-open', [url], { stdio: 'ignore' });
}

function parseRobloxTarget(input) {
  const raw = String(input || '').trim();
  if (!raw) return null;
  if (/^\d{5,15}$/.test(raw)) return `roblox://experiences/start?placeId=${raw}`;
  if (raw.startsWith('roblox://') || raw.startsWith('https://') || raw.startsWith('http://')) return raw;
  return null;
}

// ===== ULTRA-LOW-TOKEN HYBRID BRAIN (Layer 1: 0 tokens local; Layer 2: tiny micro-LLM only when needed) =====
export function parseLocalGameIntent(rawText) {
  const t = String(rawText || '').trim().toLowerCase();
  if (!t) return null;
  if (/(стой|стоп|остановись|пауза|замри|stop|pause|wait)/i.test(t)) return { action: 'stop', reply: 'Остановился, жду.' };
  if (/(за мной|иди ко мне|следуй|ко мне|пошли|follow|come)/i.test(t)) return { action: 'follow', reply: 'Иду за тобой!' };
  if (/(купи|покупай|бери|хватай|buy|grab)/i.test(t)) return { action: 'buy', reply: 'Зажимаю E для покупки!' };
  if (/(закрой базу|запри|базу|lock|base)/i.test(t)) return { action: 'guard', reply: 'Проверяю защиту базы.' };
  if (/(прыг|jump)/i.test(t)) return { action: 'jump', reply: 'Прыгаю!' };
  if (/(где ты|координат|позиц|pos|where)/i.test(t)) return { action: 'pos', reply: 'Отправляю координаты.' };
  if (/(скрин|экран|покажи|screen|photo)/i.test(t)) return { action: 'screen', reply: 'Делаю свежий скриншот.' };
  if (/(копай|добывай|дерево|руби|mine|dig|wood)/i.test(t)) return { action: 'mine', reply: 'Начинаю добычу рядом.' };
  if (/(продолжай|работай|фарм|resume|farm)/i.test(t)) return { action: 'resume', reply: 'Продолжаю наблюдение и фарм.' };
  if (/^(скажи|напиши в чат|чат|say)\s+(.+)/i.test(t)) {
    const m = rawText.trim().match(/^(?:скажи|напиши в чат|чат|say)\s+(.+)/i);
    return { action: 'say', text: (m?.[1] || '').slice(0, 120), reply: 'Написал в игровой чат.' };
  }
  return null;
}

let lastLlmAt = 0;
async function askMicroBrain(game, message) {
  const local = parseLocalGameIntent(message);
  if (local) {
    liveState.localHits += 1;
    return local;
  }
  // Strict rate-limit (max 1 micro-LLM call per 6s) to keep quota usage near zero
  const now = Date.now();
  if (now - lastLlmAt < 6000) {
    return { action: 'note', reply: 'Записал задачу (экономный режим).' };
  }
  const apiKey = process.env.GEMINI_API_KEY || process.env.OPENAI_API_KEY || '';
  if (!apiKey) {
    return { action: 'note', reply: 'Принял задачу! (Для сложного ИИ-разбора укажи GEMINI_API_KEY/OPENAI_API_KEY, базовые команды работают бесплатно.)' };
  }
  lastLlmAt = now;
  liveState.llmCalls += 1;
  const sys = `You are a tiny ultra-fast ${game} co-op game controller. Return ONLY compact JSON: {"action":"follow|stop|buy|guard|jump|pos|mine|say|resume","text":"optional chat","reply":"short Russian reply <=60 chars"}.`;
  try {
    if (process.env.GEMINI_API_KEY) {
      const r = await fetch(`https://generativelanguage.googleapis.com/v1beta/models/gemini-2.5-flash-lite:generateContent?key=${encodeURIComponent(process.env.GEMINI_API_KEY)}`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({
          contents: [{ role: 'user', parts: [{ text: `${sys}\nTask: ${String(message).slice(0, 180)}` }] }],
          generationConfig: { maxOutputTokens: 85, temperature: 0.2 }
        })
      });
      const j = await r.json();
      const raw = j?.candidates?.[0]?.content?.parts?.[0]?.text || '';
      const m = raw.match(/\{[\s\S]*\}/);
      if (m) return JSON.parse(m[0]);
    } else if (process.env.OPENAI_API_KEY) {
      const r = await fetch('https://api.openai.com/v1/chat/completions', {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'Authorization': `Bearer ${process.env.OPENAI_API_KEY}` },
        body: JSON.stringify({
          model: 'gpt-4o-mini',
          max_tokens: 85,
          temperature: 0.2,
          messages: [{ role: 'system', content: sys }, { role: 'user', content: String(message).slice(0, 180) }]
        })
      });
      const j = await r.json();
      const raw = j?.choices?.[0]?.message?.content || '';
      const m = raw.match(/\{[\s\S]*\}/);
      if (m) return JSON.parse(m[0]);
    }
  } catch {}
  return { action: 'note', reply: 'Принял задачу в работу.' };
}

// ===== CROSS-PLATFORM (macOS + Windows) SCREENSHOT + VISION OCR + INPUT =====
function captureScreen(outPath) {
  if (process.platform === 'darwin') {
    const cap = spawnSync('screencapture', ['-x', '-t', 'jpg', outPath], { stdio: 'ignore', timeout: 4000 });
    if (cap.status === 0 && fs.existsSync(outPath)) { liveState.lastFrameAt = Date.now(); return true; }
  } else if (process.platform === 'win32') {
    const safePath = outPath.replace(/'/g, "''");
    const ps = `Add-Type -AssemblyName System.Windows.Forms,System.Drawing; $b=[System.Windows.Forms.Screen]::PrimaryScreen.Bounds; $bmp=New-Object System.Drawing.Bitmap $b.Width,$b.Height; $g=[System.Drawing.Graphics]::FromImage($bmp); $g.CopyFromScreen($b.Location,[System.Drawing.Point]::Empty,$b.Size); $bmp.Save('${safePath}',[System.Drawing.Imaging.ImageFormat]::Jpeg); $g.Dispose(); $bmp.Dispose()`;
    const cap = spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { stdio: 'ignore', timeout: 5000 });
    if (cap.status === 0 && fs.existsSync(outPath)) { liveState.lastFrameAt = Date.now(); return true; }
  }
  return false;
}

function macOcrImage(imgPath) {
  if (process.platform === 'darwin') {
    const swiftCode = `
import Foundation
import Vision
import AppKit
let url = URL(fileURLWithPath: CommandLine.arguments[1])
guard let img = NSImage(contentsOf: url),
      let cg = img.cgImage(forProposedRect: nil, context: nil, hints: nil) else { exit(0) }
let req = VNRecognizeTextRequest()
req.recognitionLevel = .fast
req.usesLanguageCorrection = false
let handler = VNImageRequestHandler(cgImage: cg, options: [:])
try? handler.perform([req])
if let obs = req.results {
  for o in obs {
    if let top = o.topCandidates(1).first { print(top.string) }
  }
}
`;
    const tmpSwift = path.join(os.tmpdir(), 'prism_vision_ocr.swift');
    try {
      if (!fs.existsSync(tmpSwift)) fs.writeFileSync(tmpSwift, swiftCode, 'utf8');
      return execFileSync('swift', [tmpSwift, imgPath], { timeout: 7000, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }) || '';
    } catch { return ''; }
  } else if (process.platform === 'win32') {
    const safePath = imgPath.replace(/'/g, "''");
    const ps = `Add-Type -AssemblyName System.Runtime.WindowsRuntime; $null=[Windows.Storage.StorageFile,Windows.Storage,ContentType=WindowsRuntime]; $null=[Windows.Media.Ocr.OcrEngine,Windows.Foundation,ContentType=WindowsRuntime]; $null=[Windows.Graphics.Imaging.BitmapDecoder,Windows.Foundation,ContentType=WindowsRuntime]; $f=[Windows.Storage.StorageFile]::GetFileFromPathAsync('${safePath}').GetAwaiter().GetResult(); $s=$f.OpenAsync([Windows.Storage.FileAccessMode]::Read).GetAwaiter().GetResult(); $d=[Windows.Graphics.Imaging.BitmapDecoder]::CreateAsync($s).GetAwaiter().GetResult(); $b=$d.GetSoftwareBitmapAsync().GetAwaiter().GetResult(); $e=[Windows.Media.Ocr.OcrEngine]::TryCreateFromUserProfileLanguages(); if($e){ ($e.RecognizeAsync($b).GetAwaiter().GetResult()).Text }`;
    try {
      return execFileSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { timeout: 7000, encoding: 'utf8', stdio: ['ignore', 'pipe', 'ignore'] }) || '';
    } catch { return ''; }
  }
  return '';
}

function macPressKey(keyChar, holdMs = 0) {
  if (process.platform === 'darwin') {
    try {
      if (holdMs > 0) {
        const sec = (holdMs / 1000).toFixed(2);
        const script = `tell application "System Events" to key down "${keyChar}"\ndelay ${sec}\ntell application "System Events" to key up "${keyChar}"`;
        spawnSync('osascript', ['-e', script], { stdio: 'ignore', timeout: 5000 });
      } else {
        const script = keyChar === 'space'
          ? 'tell application "System Events" to key code 49'
          : `tell application "System Events" to keystroke "${keyChar}"`;
        spawnSync('osascript', ['-e', script], { stdio: 'ignore', timeout: 3000 });
      }
    } catch {}
  } else if (process.platform === 'win32') {
    const k = keyChar === 'space' ? ' ' : String(keyChar);
    const repeats = holdMs > 0 ? Math.max(1, Math.round(holdMs / 250)) : 1;
    const ps = `$ws=New-Object -ComObject WScript.Shell; 1..${repeats} | ForEach-Object { $ws.SendKeys('${k}'); Start-Sleep -Milliseconds 220 }`;
    try { spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { stdio: 'ignore', timeout: 5000 }); } catch {}
  }
}

function macTypeRobloxChat(text) {
  if (!text) return;
  const safe = String(text).replace(/["\\'{}%+^~()]/g, '').slice(0, 120);
  if (process.platform === 'darwin') {
    try {
      const script = `tell application "System Events"
  keystroke "/"
  delay 0.25
  keystroke "${safe}"
  delay 0.15
  key code 36
end tell`;
      spawnSync('osascript', ['-e', script], { stdio: 'ignore', timeout: 4000 });
    } catch {}
  } else if (process.platform === 'win32') {
    const ps = `$ws=New-Object -ComObject WScript.Shell; $ws.SendKeys('/'); Start-Sleep -Milliseconds 250; $ws.SendKeys('${safe}'); Start-Sleep -Milliseconds 150; $ws.SendKeys('{ENTER}')`;
    try { spawnSync('powershell.exe', ['-NoProfile', '-NonInteractive', '-Command', ps], { stdio: 'ignore', timeout: 4000 }); } catch {}
  }
}

// ===== TELEGRAM BOT API + LONG POLLING =====
async function sendTelegramMessage(token, chatId, text, miniAppUrl = '') {
  if (!token || !chatId) return false;
  const body = { chat_id: String(chatId), text };
  if (miniAppUrl && miniAppUrl.startsWith('https://')) {
    body.reply_markup = {
      inline_keyboard: [[{ text: '📺 Открыть трансляцию (Mini App)', web_app: { url: miniAppUrl } }]]
    };
  }
  try {
    const r = await fetch(`https://api.telegram.org/bot${token}/sendMessage`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json' },
      body: JSON.stringify(body)
    });
    return r.ok;
  } catch { return false; }
}

async function sendTelegramPhoto(token, chatId, caption, photoPath) {
  if (!token || !chatId || !photoPath || !fs.existsSync(photoPath)) return false;
  try {
    const form = new FormData();
    form.append('chat_id', String(chatId));
    form.append('caption', caption);
    form.append('photo', new Blob([fs.readFileSync(photoPath)], { type: 'image/jpeg' }), 'stream.jpg');
    const r = await fetch(`https://api.telegram.org/bot${token}/sendPhoto`, { method: 'POST', body: form });
    return r.ok;
  } catch { return false; }
}

function startTelegramPolling(token, allowedChatId, miniAppUrl, onTask) {
  if (!token) return;
  let offset = 0;
  const poll = async () => {
    while (true) {
      try {
        const r = await fetch(`https://api.telegram.org/bot${token}/getUpdates?timeout=25&offset=${offset}`);
        const j = await r.json();
        for (const u of (j?.result || [])) {
          offset = Math.max(offset, (u.update_id || 0) + 1);
          const msg = u.message;
          if (!msg || !msg.text) continue;
          const cid = String(msg.chat?.id || '');
          if (allowedChatId && cid !== String(allowedChatId)) continue;
          const txt = msg.text.trim();
          if (txt === '/start') {
            await sendTelegramMessage(token, cid, '🎮 Prism Game Co-Op активен!\nПиши сюда любую задачу (например: «купи», «иди за мной», «стой», «скрин») или открой живую трансляцию ниже.', miniAppUrl);
          } else if (txt === '/screen') {
            captureScreen(liveState.lastFramePath);
            await sendTelegramPhoto(token, cid, `📺 ${liveState.game} · ${liveState.status}`, liveState.lastFramePath);
          } else {
            const reply = await onTask(txt, 'Telegram');
            await sendTelegramMessage(token, cid, `✅ ${reply}`, miniAppUrl);
          }
        }
      } catch {
        await new Promise(r => setTimeout(r, 3000));
      }
    }
  };
  poll();
}

// ===== LIVE STREAM & TELEGRAM MINI APP HTTP SERVER =====
const MINI_APP_HTML = `<!doctype html>
<html lang="ru">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1,maximum-scale=1,user-scalable=no">
<title>Prism Game Stream</title>
<script src="https://telegram.org/js/telegram-web-app.js"></script>
<style>
  *{box-sizing:border-box;margin:0;padding:0}
  body{background:#050505;color:#f5f5f7;font-family:-apple-system,BlinkMacSystemFont,'SF Pro Display',sans-serif;padding:12px;display:flex;flex-direction:column;gap:10px;min-height:100vh}
  .top{display:flex;align-items:center;justify-content:space-between;padding:10px 12px;background:#0e0e0e;border:1px solid rgba(255,255,255,.1);border-radius:12px}
  .brand{font-weight:700;font-size:14px;display:flex;align-items:center;gap:8px}
  .dot{width:8px;height:8px;border-radius:50%;background:#fff;box-shadow:0 0 8px rgba(255,255,255,.6)}
  .pill{font-size:11px;color:rgba(255,255,255,.65);background:#171717;border:1px solid rgba(255,255,255,.12);padding:3px 8px;border-radius:999px}
  .video-box{position:relative;width:100%;aspect-ratio:16/10;background:#0b0b0b;border:1px solid rgba(255,255,255,.12);border-radius:14px;overflow:hidden;display:flex;align-items:center;justify-content:center}
  .video-box img{width:100%;height:100%;object-fit:contain;display:block}
  .live-badge{position:absolute;top:10px;left:10px;background:rgba(0,0,0,.72);border:1px solid rgba(255,255,255,.22);color:#fff;font-size:11px;font-weight:600;padding:4px 9px;border-radius:999px;backdrop-filter:blur(8px)}
  .quick{display:flex;gap:6px;flex-wrap:wrap}
  .qbtn{background:#121212;color:#f4f4f5;border:1px solid rgba(255,255,255,.14);border-radius:999px;padding:7px 12px;font-size:12px;font-weight:500;cursor:pointer;transition:transform .12s,background .15s}
  .qbtn:active{transform:scale(.95);background:#fff;color:#050505}
  .log{flex:1;min-height:110px;max-height:200px;overflow-y:auto;background:#0a0a0a;border:1px solid rgba(255,255,255,.09);border-radius:12px;padding:10px;display:flex;flex-direction:column;gap:5px;font-size:12px}
  .log-row{color:rgba(255,255,255,.82);line-height:1.35}.log-row b{color:#fff}.log-t{color:rgba(255,255,255,.38);font-size:10px;margin-right:6px}
  .bar{display:flex;gap:8px;position:sticky;bottom:0;background:#050505;padding-top:4px}
  .bar input{flex:1;background:#111;border:1px solid rgba(255,255,255,.16);color:#fff;border-radius:11px;padding:11px 12px;font-size:13px;outline:none}
  .bar input:focus{border-color:rgba(255,255,255,.45)}
  .bar button{background:#fff;color:#050505;border:0;border-radius:11px;padding:0 16px;font-weight:700;font-size:13px;cursor:pointer}
</style>
</head>
<body>
  <div class="top">
    <div class="brand"><span class="dot"></span><span id="gName">Prism Game</span></div>
    <span class="pill" id="ecoStat">0 лимитов · Эконом</span>
  </div>
  <div class="video-box">
    <span class="live-badge" id="gStatus">LIVE · загрузка</span>
    <img id="streamImg" alt="Игровая трансляция">
  </div>
  <div class="quick">
    <button class="qbtn" onclick="sendTask('купи')">Купить (E)</button>
    <button class="qbtn" onclick="sendTask('иди за мной')">За мной</button>
    <button class="qbtn" onclick="sendTask('стой')">Стоп</button>
    <button class="qbtn" onclick="sendTask('продолжай')">Продолжай</button>
    <button class="qbtn" onclick="sendTask('прыгни')">Прыжок</button>
  </div>
  <div class="log" id="chatLog"></div>
  <form class="bar" onsubmit="event.preventDefault();const i=document.getElementById('taskIn');sendTask(i.value);i.value='';">
    <input id="taskIn" placeholder="Напиши задачу ИИ (или: скажи Привет)…" autocomplete="off">
    <button type="submit">→</button>
  </form>
<script>
  try{window.Telegram?.WebApp?.ready();window.Telegram?.WebApp?.expand();}catch{}
  const img=document.getElementById('streamImg');
  function tickFrame(){img.src='/frame.jpg?t='+Date.now();}
  async function tickState(){
    try{
      const r=await fetch('/state'); const d=await r.json();
      document.getElementById('gName').textContent='Prism · '+d.game;
      document.getElementById('gStatus').textContent='LIVE · '+d.status;
      document.getElementById('ecoStat').textContent='ИИ-запросов: '+d.llmCalls+' · локально: '+d.localHits;
      const log=document.getElementById('chatLog');
      log.innerHTML=(d.chatLog||[]).slice(-18).map(x=>'<div class="log-row"><span class="log-t">'+x.t+'</span><b>'+x.sender+':</b> '+x.text.replace(/</g,'&lt;')+'</div>').join('');
      log.scrollTop=log.scrollHeight;
    }catch{}
  }
  async function sendTask(text){
    if(!text||!text.trim())return;
    await fetch('/task',{method:'POST',headers:{'Content-Type':'application/json'},body:JSON.stringify({text})});
    tickState();
  }
  tickFrame(); tickState();
  setInterval(tickFrame,1400);
  setInterval(tickState,1800);
</script>
</body>
</html>`;

function startStreamServer(port, onTask) {
  const srv = http.createServer((req, res) => {
    const u = new URL(req.url || '/', `http://127.0.0.1:${port}`);
    res.setHeader('Access-Control-Allow-Origin', '*');
    if (u.pathname === '/' || u.pathname === '/miniapp') {
      res.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' });
      res.end(MINI_APP_HTML);
      return;
    }
    if (u.pathname === '/state') {
      res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
      res.end(JSON.stringify({
        game: liveState.game,
        status: liveState.status,
        currentTask: liveState.currentTask,
        llmCalls: liveState.llmCalls,
        localHits: liveState.localHits,
        chatLog: liveState.chatLog
      }));
      return;
    }
    if (u.pathname === '/frame.jpg') {
      if (Date.now() - liveState.lastFrameAt > 1200) captureScreen(liveState.lastFramePath);
      if (fs.existsSync(liveState.lastFramePath)) {
        res.writeHead(200, { 'Content-Type': 'image/jpeg', 'Cache-Control': 'no-store' });
        fs.createReadStream(liveState.lastFramePath).pipe(res);
      } else {
        res.writeHead(404); res.end();
      }
      return;
    }
    if (u.pathname === '/task' && req.method === 'POST') {
      let body = '';
      req.on('data', c => { body += c; if (body.length > 8192) req.destroy(); });
      req.on('end', async () => {
        try {
          const parsed = JSON.parse(body || '{}');
          const reply = await onTask(String(parsed.text || ''), 'Mini App');
          res.writeHead(200, { 'Content-Type': 'application/json; charset=utf-8' });
          res.end(JSON.stringify({ ok: true, reply }));
        } catch {
          res.writeHead(400); res.end(JSON.stringify({ ok: false }));
        }
      });
      return;
    }
    res.writeHead(404); res.end('Not found');
  });
  srv.listen(port, '0.0.0.0', () => {
    pushLog('Stream', `Трансляция и Telegram Mini App доступны на http://127.0.0.1:${port}`);
  });
  return srv;
}

async function runRobloxWatch() {
  const intervalMs = Math.max(1500, Number(getFlag('interval', '2500')) || 2500);
  const port = Number(getFlag('port', '43910')) || 43910;
  const tgToken = getFlag('tg-token', process.env.TELEGRAM_BOT_TOKEN || '');
  const tgChat = getFlag('tg-chat', process.env.TELEGRAM_CHAT_ID || '');
  const miniAppUrl = getFlag('miniapp-url', '');
  const antiAfk = hasFlag('antiafk') || liveState.autoBuy;

  liveState.game = 'Roblox';
  liveState.status = 'Слежу за экраном и чатом';

  const handleTask = async (text, source) => {
    pushLog(source, text);
    liveState.currentTask = text;
    const dec = await askMicroBrain('Roblox (Steal a Brainrot)', text);
    if (dec.action === 'stop') { liveState.paused = true; liveState.status = 'На паузе'; }
    else if (dec.action === 'resume') { liveState.paused = false; liveState.status = 'Слежу за экраном'; }
    else if (dec.action === 'buy') { macPressKey('e', 1600); }
    else if (dec.action === 'jump') { macPressKey('space', 0); }
    else if (dec.action === 'say' && dec.text) { macTypeRobloxChat(dec.text); }
    else if (dec.action === 'screen' && tgToken && tgChat) {
      captureScreen(liveState.lastFramePath);
      await sendTelegramPhoto(tgToken, tgChat, `📺 Roblox · ${liveState.status}`, liveState.lastFramePath);
    }
    pushLog('Prism', dec.reply || 'Выполнено');
    return dec.reply || 'Выполнено';
  };

  startStreamServer(port, handleTask);
  startTelegramPolling(tgToken, tgChat, miniAppUrl, handleTask);
  if (tgToken && tgChat) {
    await sendTelegramMessage(tgToken, tgChat, `🎮 Roblox-режим запущен! Редкости: ${liveState.rarities.join(', ')}. Пиши задачи прямо сюда.`, miniAppUrl);
  }

  let lastAlertAt = 0;
  let lastAfkAt = Date.now();
  let lastOcrChatSig = '';

  while (true) {
    if (!liveState.paused && (process.platform === 'darwin' || process.platform === 'win32')) {
      if (captureScreen(liveState.lastFramePath)) {
        const text = macOcrImage(liveState.lastFramePath);
        const low = text.toLowerCase();
        // 1. Detect rare spawns (0 tokens)
        const hit = liveState.rarities.find(r => low.includes(r));
        if (hit) {
          const now = Date.now();
          pushLog('Vision', `Обнаружен редкий спавн: ${hit.toUpperCase()}!`);
          if (liveState.autoBuy) macPressKey('e', 1600);
          if (tgToken && tgChat && now - lastAlertAt > 20000) {
            lastAlertAt = now;
            await sendTelegramPhoto(tgToken, tgChat, `🎮 Roblox: редкий спавн (${hit.toUpperCase()})!`, liveState.lastFramePath);
          }
        }
        // 2. Detect in-game chat commands addressed to Prism/bot (0 tokens)
        const lines = text.split('\n').map(s => s.trim()).filter(Boolean);
        const chatLine = lines.find(l => /(prism|призм|бот|bot)[:,\s]+/i.test(l));
        if (chatLine && chatLine !== lastOcrChatSig) {
          lastOcrChatSig = chatLine;
          await handleTask(chatLine, 'Чат Roblox');
        }
      }
      if (antiAfk && Date.now() - lastAfkAt > 90_000) {
        lastAfkAt = Date.now();
        macPressKey('space', 0);
      }
    }
    await new Promise(r => setTimeout(r, intervalMs));
  }
}

async function runMinecraftJoin() {
  const host = getFlag('host', 'localhost');
  const port = Number(getFlag('port', '25565')) || 25565;
  const streamPort = Number(getFlag('stream-port', '43910')) || 43910;
  const username = getFlag('user', 'PrismBot');
  const version = getFlag('version', 'auto');
  const tgToken = getFlag('tg-token', process.env.TELEGRAM_BOT_TOKEN || '');
  const tgChat = getFlag('tg-chat', process.env.TELEGRAM_CHAT_ID || '');
  const miniAppUrl = getFlag('miniapp-url', '');
  const botDir = path.join(os.homedir(), '.prism-black', 'game-bot');
  fs.mkdirSync(botDir, { recursive: true });

  liveState.game = 'Minecraft';
  liveState.status = `Подключение к ${host}:${port}`;

  const mfPath = path.join(botDir, 'node_modules', 'mineflayer');
  if (!fs.existsSync(mfPath)) {
    pushLog('Prism', 'Устанавливаю Mineflayer в ~/.prism-black/game-bot (один раз)…');
    if (!fs.existsSync(path.join(botDir, 'package.json'))) {
      fs.writeFileSync(path.join(botDir, 'package.json'), JSON.stringify({ name: 'prism-mc-bot', private: true }, null, 2));
    }
    const inst = spawnSync('npm', ['install', '--no-audit', '--no-fund', 'mineflayer'], { cwd: botDir, stdio: 'inherit' });
    if (inst.status !== 0) process.exit(1);
  }

  const botScript = `
const mineflayer = require('mineflayer');
const readline = require('readline');
const opts = { host: ${JSON.stringify(host)}, port: ${port}, username: ${JSON.stringify(username)} };
if (${JSON.stringify(version)} && ${JSON.stringify(version)} !== 'auto') opts.version = ${JSON.stringify(version)};
const bot = mineflayer.createBot(opts);
let followTarget = null;
function nearestPlayer() {
  const names = Object.keys(bot.players).filter(n => n !== bot.username && bot.players[n]?.entity);
  return names[0] || null;
}
function execAction(action, user, text) {
  if (action === 'follow') { followTarget = user || nearestPlayer(); if (followTarget) bot.chat('Иду за тобой, ' + followTarget + '!'); }
  else if (action === 'stop') { followTarget = null; bot.clearControlStates(); bot.chat('Стою на месте.'); }
  else if (action === 'pos') { const p = bot.entity.position; bot.chat('Координаты: ' + Math.round(p.x) + ', ' + Math.round(p.y) + ', ' + Math.round(p.z)); }
  else if (action === 'jump') { bot.setControlState('jump', true); setTimeout(() => bot.setControlState('jump', false), 450); }
  else if (action === 'say' && text) { bot.chat(String(text).slice(0, 120)); }
}
bot.on('spawn', () => {
  console.log('EVENT_SPAWN');
  try { bot.chat('Prism на связи! Пиши в чат (за мной / стой / где ты / прыгни)'); } catch {}
});
bot.on('chat', (user, msg) => {
  if (user === bot.username) return;
  console.log('EVENT_CHAT ' + JSON.stringify({ user, msg }));
});
const rl = readline.createInterface({ input: process.stdin });
rl.on('line', line => {
  try { const d = JSON.parse(line); execAction(d.action, d.user, d.text); } catch {}
});
setInterval(() => {
  if (!followTarget || !bot.players[followTarget]?.entity) return;
  const targetPos = bot.players[followTarget].entity.position;
  const dist = bot.entity.position.distanceTo(targetPos);
  if (dist > 2.6) {
    bot.lookAt(targetPos.offset(0, 1.4, 0));
    bot.setControlState('forward', true);
    bot.setControlState('sprint', dist > 6);
    bot.setControlState('jump', dist > 3 && Math.random() < 0.25);
  } else { bot.clearControlStates(); }
}, 250);
bot.on('kicked', r => console.log('EVENT_ERR ' + String(r)));
bot.on('error', e => console.log('EVENT_ERR ' + (e.message || e)));
`;
  const runFile = path.join(botDir, 'run-bot.cjs');
  fs.writeFileSync(runFile, botScript, 'utf8');

  const child = spawn(process.execPath, [runFile], { cwd: botDir, stdio: ['pipe', 'pipe', 'inherit'] });
  liveState.mcBotChild = child;

  const handleTask = async (text, source, playerName = '') => {
    pushLog(source, text);
    liveState.currentTask = text;
    const dec = await askMicroBrain('Minecraft', text);
    try { child.stdin.write(JSON.stringify({ action: dec.action, user: playerName, text: dec.text || dec.reply }) + '\n'); } catch {}
    pushLog('Prism', dec.reply || 'Выполнено');
    return dec.reply || 'Выполнено';
  };

  startStreamServer(streamPort, handleTask);
  startTelegramPolling(tgToken, tgChat, miniAppUrl, handleTask);

  child.stdout.on('data', async chunk => {
    for (const line of String(chunk).split('\n').map(s => s.trim()).filter(Boolean)) {
      if (line === 'EVENT_SPAWN') {
        liveState.status = `В игре (${host}:${port})`;
        pushLog('Minecraft', `Бот ${username} вошёл в мир!`);
      } else if (line.startsWith('EVENT_CHAT ')) {
        try {
          const { user, msg } = JSON.parse(line.slice(11));
          await handleTask(msg, `MC · ${user}`, user);
        } catch {}
      } else if (line.startsWith('EVENT_ERR ')) {
        pushLog('Minecraft', line.slice(10));
      }
    }
  });
  child.on('exit', code => process.exit(code || 0));
}

if (cmd === 'roblox-join') {
  const url = parseRobloxTarget(args[1]);
  if (!url) { console.error('Укажи ссылку на игру/приватку Roblox или Place ID.'); process.exit(1); }
  openNativeUrl(url);
  console.log(`[Prism Game] Открыл Roblox: ${url}`);
} else if (cmd === 'roblox-watch') {
  await runRobloxWatch();
} else if (cmd === 'mc-join') {
  await runMinecraftJoin();
} else if (cmd === 'self-test') {
  const tests = [
    ['иди за мной', 'follow'],
    ['стой на месте', 'stop'],
    ['купи секретного', 'buy'],
    ['скажи Привет всем', 'say']
  ];
  for (const [q, exp] of tests) {
    const r = parseLocalGameIntent(q);
    if (!r || r.action !== exp) throw new Error(`Self-test failed for "${q}": ${JSON.stringify(r)}`);
  }
  console.log('OK: game-agent.mjs self-test passed (0-token local brain + Mini App ready)');
} else {
  console.log('Использование:\n  node scripts/game-agent.mjs roblox-join <url|placeId>\n  node scripts/game-agent.mjs roblox-watch [--rarities "..."] [--autobuy] [--port 43910] [--tg-token ...] [--tg-chat ...] [--miniapp-url https://...]\n  node scripts/game-agent.mjs mc-join --host localhost --port 25565 --user PrismBot [--stream-port 43910] [--tg-token ...] [--tg-chat ...]');
}
