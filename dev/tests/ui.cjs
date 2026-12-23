const fs = require('node:fs');
const vm = require('node:vm');
const assert = require('node:assert/strict');
const path = require('node:path');
const html = fs.readFileSync(__dirname + '/../../dist/index.html', 'utf8');
for (const script of html.matchAll(/<script[^>]*>([\s\S]*?)<\/script>/g)) {
  if (script[1].trim()) new vm.Script(script[1]);
}
const scriptsDir = path.join(__dirname, '..', '..', 'dist', 'scripts');
for (const fn of fs.readdirSync(scriptsDir).filter(f => f.endsWith('.js'))) {
  new vm.Script(fs.readFileSync(path.join(scriptsDir, fn), 'utf8'), { filename: fn });
}
const coreJs = fs.readFileSync(path.join(scriptsDir, 'core.js'), 'utf8');
function section(begin, end) {
  const i = coreJs.indexOf(begin);
  const j = coreJs.indexOf(end, i);
  assert(i >= 0 && j > i, `Missing section: ${begin}`);
  return coreJs.slice(i, j);
}
const source = section('  const DEFAULTS = {','  function localDateKey') +
  section('  let unreadableStore =','  function showStorageWarning') +
  section('  function sanitizeConvsForStorage','  // === Runtime dependency') +
  section('  function trackPointer','  const TAURI_INVOKE');
let raw, warnings = 0, writes = 0, quota = false;
const handlers = {}, frames = [];
const context = vm.createContext({
  STORE_KEY:'test', state:{s:{motion:'subtle'}}, reducedMotion:{matches:false},
  document:{getElementById:()=>null, addEventListener:(type,fn)=>handlers[type]=fn},
  requestAnimationFrame:fn=>frames.push(fn),
  localStorage:{getItem:()=>raw,setItem:(key,value)=>{
    writes++;
    if (quota) throw {name:'QuotaExceededError'};
    raw=value;
  }},
  showStorageWarning:()=>warnings++
});
vm.runInContext(source, context);
context.state.convs=[{id:'demo',status:'live',msgs:[{streaming:true,text:'частичный ответ',pcActions:[{status:'running'}]}]}];
assert(context.save());
const loaded=context.load();
assert(loaded);
assert.equal(loaded.convs[0].status,'idle');
assert.equal(loaded.convs[0].msgs[0].streaming,false);
assert.equal(loaded.convs[0].msgs[0].text,'частичный ответ');
assert.equal(loaded.convs[0].msgs[0].pcActions[0].status,'failed');
quota=true;
assert.equal(context.save(),false);
assert.equal(writes,5);
quota=false;
raw='{broken';
assert.equal(context.load(),null);
assert.equal(context.save(),false);
assert.equal(raw,'{broken');
assert.equal(warnings,2);
let x;
context.trackPointer(e=>x=e.clientX);
for(let i=0;i<100;i++) handlers.pointermove({clientX:i});
assert.equal(frames.length,1);
frames.shift()();
assert.equal(x,99);
context.reducedMotion.matches=true;
handlers.pointermove({clientX:102});
assert.equal(frames.length,0);
console.log('OK: scripts, interrupted chat, action recovery, quota, damaged storage, pointer coalescing, reduced motion');
Object.assign(context,{
  $:()=>null, rgbStr:()=>'', samplePalette:()=>({t:0.5}), sliders:[],
  miniInst:{fill:{style:{setProperty(){}},clientWidth:40,clientHeight:8}},
  paintStars:()=>{}, curState:{draggingSlider:null,nebulaPhase:0}
});
vm.runInContext(section('    function applyVisualFrame(dt, nowSec)', '    let rafId = 0;'),context);
for (const hz of [30,60,120]) {
  context.reducedMotion.matches=false;
  Object.assign(context.curState,{pos:0,target:3,vel:0,warpBoost:3});
  let n=0;
  while(context.applyVisualFrame(1/hz,n/hz)) assert(++n < 2*hz);
  assert.equal(context.curState.pos,3);
  assert.equal(context.applyVisualFrame(1/hz,3),false);
  console.log(hz+' Hz: stopped after '+(n+1)+' simulated frames');
}
context.curState.target=0;
context.reducedMotion.matches=true;
assert.equal(context.applyVisualFrame(1/60,0),false);
assert.equal(context.curState.pos,0);
