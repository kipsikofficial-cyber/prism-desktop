// Deterministic asset, kinematics and lifetime tests. GL is a call recorder, not a GPU.
const assert=require('node:assert/strict'),fs=require('node:fs'),vm=require('node:vm');
const root=__dirname+'/../../dist/',read=f=>fs.readFileSync(root+f,'utf8');
const b=fs.readFileSync(root+'models/endoskeleton.glb'),buffer=b.buffer.slice(b.byteOffset,b.byteOffset+b.byteLength);
const hb=fs.readFileSync(root+'models/endoskeleton-hud.glb');
const html=read('index.html'),core=read('scripts/core.js');
const ids=new Set([...html.matchAll(/\bid="([^"]+)"/g)].map(m=>m[1]));
let frames=new Map(),seq=0,now=100,allocated=0,deleted=0,calls=0,loads=0,layout=0;
const raf=cb=>{frames.set(++seq,cb);return seq},caf=id=>frames.delete(id);
const tick=(ms=16.667)=>{now+=ms;let batch=Array.from(frames.values());frames.clear();for(const cb of batch)cb(now)};
const makeEventTarget=()=>({
  listeners:{},
  addEventListener(type,fn,opt){(this.listeners[type]??=new Set()).add(fn);opt?.signal?.addEventListener('abort',()=>this.removeEventListener(type,fn))},
  removeEventListener(type,fn){this.listeners[type]?.delete(fn)},
  emit(type,e={}){for(const fn of Array.from(this.listeners[type]||[]))fn(e)}
});
const gl=new Proxy({
  getProgramParameter:()=>true,getShaderParameter:()=>true,
  getUniformLocation:(_,n)=>n,getExtension:()=>null,
  getParameter:()=>4096,getAttribLocation:()=>0,
  drawElements(){calls++},drawArrays(){calls++},drawArraysInstanced(){calls++}
},{get(o,key){
  if(key in o)return o[key];
  if(key===key.toUpperCase())return 1;
  if(key.startsWith('create'))return ()=>{allocated++;return {live:true}};
  if(key.startsWith('delete'))return resource=>{if(resource?.live){resource.live=false;deleted++}};
  return ()=>{};
}});
const elements=new Map();
function make(id){
  const flags=new Set(),el={...makeEventTarget(),id,style:{},dataset:{},isConnected:true,clientWidth:960,clientHeight:720,
    getContext:()=>gl,getBoundingClientRect:()=>{layout++;return {width:960,height:720,left:0,top:0}},
    cloneNode:()=>make(id),replaceWith(other){elements.set(id,other);el.isConnected=false},
    classList:{toggle:(k,on)=>on?flags.add(k):flags.delete(k),contains:k=>flags.has(k),add:(...a)=>a.forEach(k=>flags.add(k)),remove:(...a)=>a.forEach(k=>flags.delete(k))},
    setAttribute(){},hasAttribute:()=>false,removeAttribute(){},querySelectorAll:()=>[],querySelector:()=>null,
    append(){},appendChild(){},click(){this.emit('click')}
  };
  return el;
}
const $=id=>{if(!ids.has(id))return null;if(!elements.has(id))elements.set(id,make(id));return elements.get(id)};
const document={...makeEventTarget(),body:make('body'),baseURI:'https://test.invalid/',hidden:false,
  createElement:()=>make('test'),querySelector:()=>null,querySelectorAll:()=>[],getElementById:$};
const state={view:'home',s:{uiLang:'ru',vizMode:'brain',vizMotion:85,vizTracking:100,vizGlow:100,vizQuality:'auto'}};
const window={...makeEventTarget(),devicePixelRatio:2,requestAnimationFrame:raf,cancelAnimationFrame:caf};
const env=vm.createContext({window,document,URL,TextDecoder,console,AbortController,devicePixelRatio:2,state,$,getModel:()=>({family:'openai'}),
  performance:{now:()=>now},isEn:()=>false,tUi:(a,b)=>a,esc:a=>a,reducedMotion:{...makeEventTarget(),matches:false},
  ResizeObserver:class{observe(){}disconnect(){}},requestAnimationFrame:raf,cancelAnimationFrame:caf,
  fetch:async u=>{const hud=u.pathname==='/models/endoskeleton-hud.glb';assert(hud||u.pathname==='/models/endoskeleton.glb');loads++;return {ok:true,arrayBuffer:async()=>hud?hb.buffer.slice(hb.byteOffset,hb.byteOffset+hb.byteLength):buffer}},
  setTimeout,clearTimeout});
const run=s=>vm.runInContext(s,env);
run(read('scripts/portrait.js'));
const p=window.PrismPortrait,mesh=p.decode(buffer);
assert.throws(()=>p.decode(new ArrayBuffer(23)));
assert.equal(mesh.ranges.length,7);
const hud=p.decode(hb.buffer.slice(hb.byteOffset,hb.byteOffset+hb.byteLength));assert(hud.indices.length<mesh.indices.length*.4);assert.equal(hud.ranges.length,7);
assert.equal(mesh.indices.length%3,0);
for(let j=0;j<mesh.ranges.length;j++){
  const [count,offset,first]=mesh.ranges[j],end=mesh.ranges[j+1]?.[2]??mesh.bytes.byteLength/16;
  for(let i=0;i<count;i++)assert(mesh.indices[i+offset/2]+first<end);
}
const self={postMessage:result=>{assert.equal(result.texture.length,512*512*4);assert.deepEqual([...result.indices.slice(0,30)],[...mesh.indices.slice(0,30)])}};
vm.runInNewContext(read('scripts/portrait.js'),{self,TextDecoder}); self.onmessage({data:buffer});
const doc=JSON.parse(b.toString('utf8',20,20+b.readUInt32LE(12)));
for(const m of doc.meshes)for(const prim of m.primitives){
  assert(prim.attributes.NORMAL>=0&&prim.attributes.COLOR_0>=0);
  assert.equal(doc.accessors[prim.attributes.POSITION].count,doc.accessors[prim.attributes.NORMAL].count);
}
console.log('GLB',mesh.indices.length/3,'triangles,',mesh.bytes.byteLength+mesh.indices.byteLength,'geometry bytes');
const r=p.rig(),cfg={sensitivity:1.5,motion:0,glow:1,quality:'auto'};
const advance=()=>r.advance(1/60,1.3,cfg),step=()=>{for(let i=0;i<180;i++)advance()};
step();
const initial=Array.from(r.pupils);
r.target.x=1;r.target.y=.8;step();
for(let j of [0,3]){assert(r.pupils[j]>initial[j]+24);assert(r.pupils[j+1]>initial[j+1]+12)}
assert(Math.abs(r.matrices[1][2])<.48);
r.target.x=r.target.y=0;step();
initial.forEach((v,i)=>assert(Math.abs(v-r.pupils[i])<.001));
cfg.glow=0;assert.equal(advance(),0);
cfg.sensitivity=0;r.target.x=1;step();assert(Math.abs(r.pupils[0]-initial[0])<.001);
for(const mat of r.matrices)assert(mat.every(Number.isFinite));
console.log('OK: both eyes, head limits, damping, return to neutral, zero tracking & glow');
const slice=(a,b)=>{let l=core.indexOf(a),h=core.indexOf(b,l);assert(l>=0&&h>l);return core.slice(l,h)};
run(slice('  function sceneName()', '  function makeImpactTags'));
assert.equal(run("normalizeSettingsTab('visualization')"),'visualization');
let raw;
env.STORE_KEY='sandbox';env.localStorage={getItem:()=>raw,setItem:(key,v)=>{raw=v}};
run(slice('  const DEFAULTS = {','  function localDateKey')+
    slice('  let unreadableStore =','  function showStorageWarning')+
    slice('  function sanitizeConvsForStorage','  // === Runtime dependency'));
state.s=run('Object.assign({}, DEFAULTS, state.s)');
Object.assign(state.s,{vizMode:'t800',vizGlow:135,vizMotion:40,vizTracking:65,vizQuality:'high'});
state.convs=[{id:'safe',msgs:[{text:'test'}]}];state.mcp=[{name:'mock'}];
assert(run('save()'));
const restored=run('load()');
for(const k of Object.keys(state.s))assert.equal(restored.s[k],state.s[k]);
assert.equal(restored.convs[0].msgs[0].text,'test');
assert.equal(restored.mcp[0].name,'mock');
env.decorateSetRow=r=>r;
run(slice('  function segSet(', '  function swSet(')+slice('  function sv4Seg(', '  function sv4Sw('));
const rows=run('sceneSettingsRows()');
assert.equal(rows.length,6);
for(const row of rows)assert(row.build());
console.log('OK: 3D settings rows, storage roundtrip, MCP and conversation preservation');
state.s.vizMode='brain';state.s.vizQuality='auto';
run(read('scripts/brain3d.js'));
run(slice('  window.PrismNeuralViz = (() => {','\n  renderSlider();'));
const viz=window.PrismNeuralViz;
const settle=async(ms=0)=>new Promise(resolve=>setTimeout(resolve,ms));
(async()=>{
  assert.equal(loads,0);
  state.s.vizMode='t800';viz.refreshScene();assert.equal(loads,0);
  state.view='brain';viz.setStageOpen(true);await settle();
  assert.equal(viz.sceneStats().mounted,'t800:stage');
  assert.equal(viz.sceneStats().paused,false);assert.equal(loads,1);
  const oldLayout=layout;
  for(let i=0;i<90;i++)window.emit('pointermove',{pointerId:1,clientX:940,clientY:100});
  assert.equal(frames.size,1);
  tick();assert.equal(calls,9);assert.equal(layout,oldLayout);
  document.hidden=true;document.emit('visibilitychange');tick();assert.equal(frames.size,0);
  document.hidden=false;document.emit('visibilitychange');tick();assert.equal(frames.size,1);
  state.view='home';viz.setStageOpen(false);tick();assert.equal(frames.size,0);
  state.view='brain';viz.setStageOpen(true);tick();assert.equal(loads,1);
  state.s.vizMode='brain';viz.refreshScene();state.s.vizMode='t800';viz.refreshScene();await settle(205);
  assert.equal(viz.sceneStats().mounted,'t800:stage');
  state.s.vizMode='off';viz.refreshScene();await settle(205);
  assert.equal(frames.size,0);assert.equal(allocated,deleted);
  assert.equal(window.listeners.pointermove.size,0);
  env.reducedMotion.matches=true;
  state.s.vizMode='brain';viz.refreshScene();assert.equal(viz.sceneStats().mounted,'brain:stage');
  assert.equal(viz.sceneStats().legacyStage,false);assert.equal(frames.size,1);
  tick();viz.setStageOpen(false);viz.setBusy('qa',true);viz.setBusy('qa',false);tick();
  viz.setStageOpen(true);
  for(let i=0;i<4;i++){state.s.vizMode='t800';viz.refreshScene();await settle();tick();state.s.vizMode='off';viz.refreshScene();tick()}
  assert.equal(frames.size,0);assert.equal(window.listeners.pointermove.size,0);
  state.s.vizMode='t800';viz.refreshScene();state.s.vizMode='off';viz.refreshScene();await settle();
  assert.equal(viz.sceneStats().mounted,'');assert.equal(frames.size,0);
  viz.setStageOpen(false);state.s.vizMode='t800';viz.setBusy('qa',true);await settle();tick();
  assert.equal(viz.sceneStats().mounted,'t800:hud');viz.setBusy('qa',false);
  state.s.vizMode='off';viz.refreshScene();window.emit('pagehide');tick();
  assert.equal(frames.size,0);
  console.log('OK: lazy loading, nine draw calls, hidden pause, transitions, HUD, cancellation and repeated teardown');
  assert.equal(allocated,deleted);console.log('GL recorder',allocated,'allocations,',deleted,'deletions');
})();
