/* Prism mechanical portrait. WebGL 2, no network dependencies. */
(() => {
  'use strict';
  const clamp=(x,a,b)=>Math.max(a,Math.min(x,b));
  const names=['Frame','Skull','Mandible','OpticR','OpticL','RamR','RamL'];
  const pivots=[[0,0,0],[0,-109,-20],[0,-57,41],[52,0,90],[-52,0,90],[0,0,0],[0,0,0]];
  // Read only the indexed triangle subset exported by tools/endoskeleton.
  function decode(buffer) {
    const header=new DataView(buffer);
    if(header.getUint32(0,true)!==0x46546c67||header.getUint32(4,true)!==2||
        header.getUint32(8,true)!==buffer.byteLength)throw Error('Invalid GLB');
    const size=header.getUint32(12,true),start=28+size;
    const doc=JSON.parse(new TextDecoder().decode(new Uint8Array(buffer,20,size)));
    const types={5121:Uint8Array,5123:Uint16Array,5125:Uint32Array,5126:Float32Array};
    function data(id){
      const a=doc.accessors[id],v=doc.bufferViews[a.bufferView],T=types[a.componentType];
      const n=({SCALAR:1,VEC3:3,VEC4:4})[a.type];
      if(!T||!n||v.byteStride||v.buffer!==0||a.sparse)throw Error('Unexpected glTF layout');
      return new T(buffer,start+(v.byteOffset||0)+(a.byteOffset||0),n*a.count);
    }
    const parts=names.map(name=>{
      const obj=doc.nodes.find(o=>o.name===name);
      if(!obj||obj.matrix||obj.translation||obj.rotation||obj.scale)throw Error('Invalid pivot: '+name);
      return doc.meshes[obj.mesh].primitives;
    });
    let count=0,length=0;
    for(const a of parts)for(const prim of a){
      count+=doc.accessors[prim.attributes.POSITION].count;
      length+=doc.accessors[prim.indices].count;
    }
    const bytes=new ArrayBuffer(count*16),v=new Int16Array(bytes),n=new Int8Array(bytes),c=new Uint8Array(bytes);
    const indices=new Uint16Array(length),ranges=[];
    let j=0,k=0;
    for(const list of parts){
      const offset=k,first=j;
      for(const prim of list){
        const {POSITION,NORMAL,COLOR_0}=prim.attributes,pos=data(POSITION),nor=data(NORMAL),ao=data(COLOR_0),idx=data(prim.indices);
        const mat=doc.materials[prim.material],m=mat.pbrMetallicRoughness,albedo=m.baseColorFactor;
        if(!albedo||pos.length!==nor.length||idx.length%3)throw Error('Invalid glTF primitive');
        const step=ao.length/(pos.length/3),gain=ao instanceof Float32Array?255:ao instanceof Uint16Array?1/257:1;
        const light=({ruby:1,iris:2,core:3})[mat.name]||0;
        if(j-first+pos.length/3>65535)throw Error('16-bit index overflow');
        for(let i=0;i<idx.length;i++)indices[k++]=idx[i]+j-first;
        for(let i=0;i<pos.length;i+=3,j++){
          const b=j*16;
          for(let l=0;l<3;l++){
            v[j*8+l]=Math.round(pos[i+l]*40/.00065);
            n[b+6+l]=Math.round(127*nor[i+l]);
            c[b+10+l]=Math.round(255*albedo[l]);
          }
          c[b+9]=Math.round(ao[(i/3)*step]*gain);
          c[b+13]=Math.round(255*m.metallicFactor);
          c[b+14]=Math.round(255*m.roughnessFactor);
          c[b+15]=light;
        }
      }
      ranges.push([k-offset,offset*2,first]);
    }
    return {bytes,indices,ranges};
  }
  // Procedural packed surface map. Fine grit, scored nickel, oxide flecks and pits.
  function metalMap(){
    const N=512,pixels=new Uint8Array(N*N*4);
    let state=10931;
    const rand=()=>((state=(Math.imul(state,1664525)+1013904223)>>>0)/4294967296);
    for(let i=0;i<pixels.length;i+=4){
      pixels[i]=255*rand(); pixels[i+1]=255*rand(); pixels[i+3]=255*rand();
    }
    const mark=(x,y,v)=>{
      const i=4*((x&511)+N*(y&511))+2;
      if(pixels[i]<v)pixels[i]=v;
    };
    for(let i=0;i<1650;i++){
      const x=512*rand(),y=512*rand(),a=rand()*6.283,l=2+Math.pow(rand(),6)*77;
      const dx=Math.cos(a),dy=Math.sin(a),s=.25+.75*rand();
      for(let j=0;j<l;j++)mark(x+dx*j,y+dy*j,240*s*Math.sin(Math.PI*j/l));
    }
    for(let i=0;i<540;i++){
      const x=512*rand(),y=512*rand(),s=1+rand()**5*5;
      for(let j=0;j<s*s;j++)mark(x+rand()*s,y+rand()*s,255*rand());
    }
    return pixels;
  }
  const vert=`#version 300 es
    precision highp float;
    layout(location=0) in vec3 position;
    layout(location=1) in vec3 normal;
    layout(location=2) in vec4 tint;
    layout(location=3) in vec2 properties;
    layout(location=4) in float glow;
    uniform mat4 model;
    uniform vec4 lens;
    out vec3 N,P,Q,base;
    out vec4 surface;
    void main(){
      Q=position/40.;
      P=(model*vec4(Q,1.)).xyz;
      N=mat3(model)*normal;
      base=tint.yzw;
      surface=vec4(tint.x,properties,glow);
      float depth=lens.z-P.z;
      gl_Position=vec4(P.x*lens.x,(P.y-lens.w)*lens.y,1.009*depth-70.,depth);
    }`;
  const film=`
    vec3 grade(vec3 x){
      vec3 a=x*(2.51*x+.03)/(x*(2.43*x+.59)+.14);
      return pow(clamp(a,0.,1.),vec3(.454545));
    }`;
  const frag=`#version 300 es
    precision highp float;
    in vec3 N,P,Q,base;
    in vec4 surface;
    uniform vec4 lens;
    uniform sampler2D wear;
    uniform float energy;
    uniform vec3 pupil[2];
    out vec4 color;
    ${film}
    vec3 direct(vec3 n,vec3 v,vec3 f0,float alpha,vec3 l,vec3 light,float size){
      vec3 h=normalize(v+l);
      float nv=max(.045,dot(n,v)),nl=max(.0,dot(n,l)),nh=max(0.,dot(n,h));
      float a2=min(1.,alpha*alpha+size);
      float d=a2/(3.14159*pow(nh*nh*(a2-1.)+1.,2.));
      float k=.5*sqrt(a2);
      float vis=.25/((nv*(1.-k)+k)*(nl*(1.-k)+k));
      vec3 F=f0+(1.-f0)*pow(1.-clamp(dot(v,h),0.,1.),5.);
      return light*nl*(d*vis*F+(1.-F)*(1.-surface.y)*base*.31831);
    }
    float panel(vec3 r,vec3 w,vec3 d,float k){
      vec3 u=normalize(cross(w,vec3(0,1,0))),v=cross(u,w);
      vec2 m=abs(vec2(dot(u,r),dot(v,r)))-d.xy;
      return (1.-smoothstep(-k,k,max(m.x,m.y)))*smoothstep(.15,.55,dot(r,w))*d.z;
    }
    void main(){
      vec3 v=normalize(vec3(0.,lens.w,lens.z)-P);
      vec3 n=normalize(N);
      if(dot(n,v)<0.)n=-n;
      vec2 uv=vec2(Q.x+.43*Q.z,Q.y+.64*Q.z)/184.;
      vec4 fine=texture(wear,uv),coarse=texture(wear,uv*.107),patina=texture(wear,uv*.023);
      float scratch=smoothstep(.15,.85,fine.b);
      float damage=smoothstep(.73,.97,coarse.b+patina.b*.35);
      float dirt=clamp(.65*coarse.a+.35*patina.r,0.,1.);
      n=normalize(n+(fine.rga-.5)*(.048+.29*scratch)+(coarse.rga-.5)*(.025+.38*damage));
      float ao=clamp(surface.x,0.,1.);
      float rough=clamp(surface.z+.20*(fine.g-.5)+.28*(dirt-.5)+.26*damage-.11*scratch,.15,.78);
      vec3 metal=mix(base,vec3(.61,.63,.64),.5*scratch)*(1.-.72*damage)*(.72+.48*dirt);
      vec3 f0=mix(vec3(.04),metal,surface.y);
      vec3 r=reflect(-v,n);
      float alpha=rough*rough;
      float k=.04+alpha*1.35;
      vec3 env=vec3(.025,.037,.048)*(.12+max(.0,r.y+.42));
      env+=vec3(.75,.91,1.)*panel(r,normalize(vec3(.36,.85,.24)),vec3(.53,.13,1.05),k);
      env+=vec3(.52,.75,.93)*panel(r,normalize(vec3(.95,.12,-.2)),vec3(.10,.74,.96),k);
      env+=vec3(.64,.70,.79)*panel(r,normalize(vec3(-.84,.39,.45)),vec3(.08,.51,.52),k);
      env+=vec3(.9,.48,.26)*panel(r,normalize(vec3(-.92,-.13,-.29)),vec3(.14,.41,.42),k);
      vec3 fres=f0+(max(vec3(1.-rough),f0)-f0)*pow(1.-clamp(dot(n,v),0.,1.),5.);
      vec3 radiance=env*fres*(1.-rough*.62);
      radiance+=direct(n,v,f0,alpha,normalize(vec3(.47,.86,.54)),vec3(1.32,1.63,1.88),.054);
      radiance+=direct(n,v,f0,alpha,normalize(vec3(-.82,.33,.31)),vec3(.62,.44,.30),.078);
      radiance+=direct(n,v,f0,alpha,normalize(vec3(.44,.55,-.79)),vec3(1.82,2.4,2.8),.048);
      radiance+=direct(n,v,f0,alpha,normalize(vec3(-.3,-.6,.62)),vec3(.15,.19,.23),.11);
      radiance*=pow(ao,1.65)*mix(.16,1.,smoothstep(-585.,-242.,P.y));
      float g=surface.w;
      for(int i=0;i<2;i++){
        vec3 delta=pupil[i]-P;
        radiance+=energy*vec3(.085,.002,.001)*max(.0,dot(n,normalize(delta)))*min(1.,150./(1.+dot(delta,delta)));
      }
      if(g>.5)radiance+=energy*(g>2.5?vec3(11.,2.1,1.3):g>1.5?vec3(4.,.065,.016):vec3(.42,.001,0.));
      color=vec4(grade(radiance),1.);
    }`;
  const quad=`#version 300 es
    out vec2 uv;
    void main(){
      uv=vec2((gl_VertexID<<1)&2,gl_VertexID&2);
      gl_Position=vec4(uv*2.-1.,0.,1.);
    }`;
  const mist=`#version 300 es
    precision highp float;
    in vec2 uv;
    uniform sampler2D wear;
    uniform float aspect;
    out vec4 color;
    void main(){
      vec2 p=uv-vec2(.52,.61);
      p.x*=aspect;
      float d=dot(p,p*vec2(1.35,.93));
      float haze=.56*texture(wear,p*.009).r+.28*texture(wear,p*.027).g+.16*texture(wear,p*.11).a;
      float shafts=smoothstep(.78,.97,cos((p.x-.42*p.y)*19.))*max(p.y,0.);
      vec3 c=vec3(.087,.151,.184)*exp(-4.3*d)*(.41+haze+.29*shafts);
      c+=vec3(.007,.009,.012)+.011*(texture(wear,gl_FragCoord.xy/512.).aaa-.5);
      color=vec4(c,1.);
    }`;
  const flareVert=`#version 300 es
    uniform vec4 lens;
    uniform vec3 pupil[2];
    out vec2 local;
    void main(){
      vec3 p=pupil[gl_InstanceID];
      local=vec2((gl_VertexID<<1)&2,gl_VertexID&2)*2.-1.;
      float d=lens.z-p.z-3.;
      gl_Position=vec4((p.xy-vec2(0.,lens.w)+local*32.)*lens.xy,1.009*d-70.,d);
    }`;
  const flareFrag=`#version 300 es
    precision highp float;
    in vec2 local;
    uniform float energy;
    out vec4 color;
    void main(){
      float r=dot(local,local);
      float f=.52*exp(-r*22.)+.16*exp(-r*4.8)+.09*exp(-r*3.-abs(local.y)*38.);
      color=vec4(vec3(1.,.092,.039)*f*energy,0.);
    }`;

  // Column-major rigid transforms, composed in place around the mechanical pivots.
  function pose(a,b,p,yaw,pitch,roll,lift=0){
    const c=Math.cos(yaw),s=Math.sin(yaw),u=Math.cos(pitch),v=Math.sin(pitch),m=Math.cos(roll),l=Math.sin(roll);
    a[0]=m*c-l*v*s;a[1]=l*c+m*v*s;a[2]=-u*s;
    a[4]=-l*u;a[5]=m*u;a[6]=v;
    a[8]=m*s+l*v*c;a[9]=l*s-m*v*c;a[10]=u*c;
    a[15]=1;
    for(let i=0;i<3;i++)a[12+i]=p[i]-a[i]*p[0]-a[i+4]*p[1]-a[i+8]*p[2];
    a[13]+=lift;
    if(b)for(let i=0;i<16;i+=4){
      const x=a[i],y=a[i+1],z=a[i+2];
      for(let j=0;j<3;j++)a[i+j]=x*b[j]+y*b[j+4]+z*b[j+8]+(i===12?b[j+12]:0);
    }
  }
  function rig(){
    const centre=[0,-120,0];
    const matrices=names.map(()=>new Float32Array(16)),pupils=new Float32Array(6),lens=new Float32Array(4);
    let time=0,yaw=0,pitch=0,roll=.087,ex=0,ey=0,orbit=0,tilt=0,zoom=1,burst=0;
    const target={x:0,y:0,orbit:0,tilt:0,zoom:1,busy:false};
    function advance(dt,aspect,config){
      const a=config.motion,track=config.sensitivity,drag=1-Math.exp(-dt*7.4),fast=1-Math.exp(-dt*18);
      time+=dt;
      const scan=Math.exp(-((time%19-13.6)**2)/.39);
      const x=target.x*track,y=target.y*track;
      yaw+=(clamp(x*.41+a*(.028*Math.sin(time*.85)-.12*scan),-.49,.49)-yaw)*drag;
      pitch+=(clamp(-y*.24+a*(.018*Math.cos(time*.7)+.043*scan),-.26,.31)-pitch)*drag;
      roll+=(.087+a*(.031*Math.sin(time*.51)+.104*scan)-.055*x-roll)*drag;
      ex+=(clamp(x*.68-yaw+.021*a*Math.sin(time*2.7),-.38,.38)-ex)*fast;
      ey+=(clamp(-y*.45-pitch,-.25,.25)-ey)*fast;
      orbit+=(target.orbit-orbit)*drag;tilt+=(target.tilt-tilt)*drag;zoom+=(target.zoom-zoom)*drag;
      burst*=Math.exp(-dt*3.1);
      const breath=a*(Math.sin(time*1.13)+.29*Math.sin(time*2.2));
      pose(matrices[0],null,centre,orbit,tilt,0,breath*.86);
      pose(matrices[1],matrices[0],pivots[1],yaw,pitch,roll,breath*.53);
      pose(matrices[2],matrices[1],pivots[2],0,a*(.006+.026*scan+.005*Math.sin(time*2.32)+burst*.04),0);
      for(let i=0;i<2;i++){
        const side=i?-1:1,eye=matrices[3+i],o=pivots[3+i];
        pose(eye,matrices[1],o,ex-side*.023,ey,0);
        for(let l=0;l<3;l++)pupils[i*3+l]=eye[l]*o[0]+eye[l+8]*110+eye[l+12];
        pose(matrices[i+5],matrices[0],pivots[0],0,0,0,side*yaw*11+breath*1.4);
      }
      lens[0]=4.6/aspect;lens[1]=4.6;lens[2]=Math.max(1720,1260/aspect)/zoom;
      lens[3]=-146+156*(1-1/zoom);
      return config.glow*(1+a*(.075*Math.sin(time*2.23)+.026*Math.sin(time*7.4)+.26*scan+.65*burst+(target.busy?.19:0)));
    }
    return {matrices,pupils,lens,target,advance,pulse(){burst=1}};
  }

  // The same local script is a worker entry point. WKWebView versions without
  // workers on custom schemes use the same decoder on the main thread.
  if (typeof window==='undefined') {
    self.onmessage=({data})=>{
      const mesh=decode(data);
      mesh.texture=metalMap();
      self.postMessage(mesh,[mesh.bytes,mesh.indices.buffer,mesh.texture.buffer]);
    };
    return;
  }
  async function prepare(source,signal) {
    if (window.Worker && location.protocol!=='file:') {
      let worker;
      try {
        worker=new Worker(new URL('scripts/portrait.js',document.baseURI));
      } catch (_) { /* Unsupported custom protocol */ }
      if(worker){
        const result=await new Promise(resolve=>{
          let timer;
          const finish=value=>{
            clearTimeout(timer);
            signal.removeEventListener('abort',cancel);
            worker.terminate();resolve(value);
          };
          const cancel=()=>finish(null);
          signal.addEventListener('abort',cancel,{once:true});
          worker.onmessage=event=>finish(event.data);
          worker.onmessageerror=cancel;
          worker.onerror=cancel;
          timer=setTimeout(cancel,4000);
          worker.postMessage(source);
        });
        if (result || signal.aborted)return result;
      }
    }
    const mesh=decode(source);
    mesh.texture=metalMap();
    return mesh;
  }

  async function create(canvas,options){
    const {signal,settings,mini}=options;
    const source=options.buffer||await fetch(new URL(mini?'models/endoskeleton-hud.glb':'models/endoskeleton.glb',document.baseURI),{signal}).then(r=>{
      if(!r.ok)throw Error('GLB '+r.status);return r.arrayBuffer();
    });
    if(signal.aborted)return;
    const mesh=await prepare(source,signal);
    if(signal.aborted||!mesh)return;
    const gl=canvas.getContext('webgl2',{alpha:false,antialias:!mini&&settings().quality!=='low',powerPreference:'default',preserveDrawingBuffer:false});
    if(!gl)throw Error('WebGL 2');
    const cleanup=[],rigid=rig(),{matrices,pupils,lens,target}=rigid;
    let disposed=false,paused=true,raf=0,timer=0,last=0,frames=0,scale=1.35,avg=16.7,samples=0,epoch=0;
    let nextFrame=0;
    let drag=null,px=0,py=0,lastInput=-1e5,box=canvas.getBoundingClientRect(),config=settings();
    let w=box.width,h=box.height,cssAspect=1;
    function own(obj,fn){cleanup.push(()=>fn.call(gl,obj));return obj}
    function program(vs,fs){
      const p=own(gl.createProgram(),gl.deleteProgram);
      for(const [type,src] of [[gl.VERTEX_SHADER,vs],[gl.FRAGMENT_SHADER,fs]]){
        const s=gl.createShader(type);
        gl.shaderSource(s,src);gl.compileShader(s);
        gl.attachShader(p,s);gl.deleteShader(s);
      }
      gl.linkProgram(p);
      if(!gl.getProgramParameter(p,gl.LINK_STATUS))throw Error(gl.getProgramInfoLog(p)+' / '+gl.getAttachedShaders(p).map(s=>gl.getShaderInfoLog(s)).join(' '));
      const out={p};
      for(const id of ['lens','model','pupil[0]','energy','aspect'])out[id]=gl.getUniformLocation(p,id);
      return out;
    }
    function stop(){
      cancelAnimationFrame(raf);clearTimeout(timer);raf=timer=last=nextFrame=0;
    }
    function dispose(){
      if(disposed)return;
      disposed=true;stop();
      for(const fn of cleanup.reverse())fn();
      cleanup.length=0;
      gl.getExtension('WEBGL_lose_context')?.loseContext();
    }
    signal.addEventListener('abort',dispose,{once:true});
    function listen(el,name,fn,opts){
      el.addEventListener(name,fn,opts);
      cleanup.push(()=>el.removeEventListener(name,fn,opts));
    }
    function resize(){
      box=canvas.getBoundingClientRect();
      w=box.width;h=box.height;
      if(!w||!h)return;
      cssAspect=w/h;
      const dpr=Math.min(devicePixelRatio||1,2);
      const q=mini?1.5:({low:.8,high:2,medium:1.2})[config.quality]||scale;
      const ratio=Math.min(dpr,q,Math.sqrt(4e6/(w*h)));
      const width=Math.max(1,Math.round(w*ratio)),height=Math.max(1,Math.round(h*ratio));
      if(canvas.width!==width||canvas.height!==height){
        canvas.width=width;canvas.height=height;
        gl.viewport(0,0,width,height);
      }
    }
    try{
      const main=program(vert,frag),fog=program(quad,mist),flare=program(flareVert,flareFrag);
      const vertexBuffer=own(gl.createBuffer(),gl.deleteBuffer);
      const indexBuffer=own(gl.createBuffer(),gl.deleteBuffer);
      gl.bindBuffer(gl.ARRAY_BUFFER,vertexBuffer);
      gl.bufferData(gl.ARRAY_BUFFER,mesh.bytes,gl.STATIC_DRAW);
      gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,indexBuffer);
      gl.bufferData(gl.ELEMENT_ARRAY_BUFFER,mesh.indices,gl.STATIC_DRAW);
      mesh.bytes=mesh.indices=null;
      const arrays=mesh.ranges.map(range=>{
        const vao=own(gl.createVertexArray(),gl.deleteVertexArray);
        gl.bindVertexArray(vao);
        gl.bindBuffer(gl.ELEMENT_ARRAY_BUFFER,indexBuffer);
        for(const [i,count,type,normalized,offset] of [[0,3,gl.SHORT,false,0],[1,3,gl.BYTE,true,6],[2,4,gl.UNSIGNED_BYTE,true,9],[3,2,gl.UNSIGNED_BYTE,true,13],[4,1,gl.UNSIGNED_BYTE,false,15]]){
          gl.enableVertexAttribArray(i);
          gl.vertexAttribPointer(i,count,type,normalized,16,range[2]*16+offset);
        }
        return vao;
      });
      gl.bindVertexArray(null);
      gl.bindTexture(gl.TEXTURE_2D,own(gl.createTexture(),gl.deleteTexture));
      gl.texImage2D(gl.TEXTURE_2D,0,gl.RGBA,512,512,0,gl.RGBA,gl.UNSIGNED_BYTE,mesh.texture);
      mesh.texture=null;
      gl.generateMipmap(gl.TEXTURE_2D);
      gl.texParameteri(gl.TEXTURE_2D,gl.TEXTURE_MIN_FILTER,gl.LINEAR_MIPMAP_LINEAR);
      gl.blendFunc(gl.ONE,gl.ONE);
      resize();
      const ro=new ResizeObserver(()=>{resize();wake()});
      ro.observe(canvas);cleanup.push(()=>ro.disconnect());
      function schedule(wait=0){
        if(raf||timer||paused||disposed||document.hidden)return;
        if(wait)timer=setTimeout(()=>{timer=0;schedule()},wait);
        else raf=requestAnimationFrame(draw);
      }
      function wake(){
        if(timer){clearTimeout(timer);timer=0}
        schedule();
      }
      function draw(now){
        raf=0;
        if(paused||disposed||document.hidden||!w||!h)return;
        const age=now-lastInput,idle=age>5200&&!drag;
        const elapsed=last?now-last:16.67;
        if(last&&now+.7<nextFrame){schedule();return}
        nextFrame=now-nextFrame>32?now+1000/60:nextFrame+1000/60;
        last=now;
        if(age>2600){target.x=target.y=0}
        if(config.quality==='auto'&&!mini&&!idle&&age>150&&elapsed<80){
          avg+=(elapsed-avg)*.08;
          if(++samples>=60&&now-epoch>1800){
            let next=clamp(scale+(avg>21?-.2:avg<17.45?.1:0),.7,2);
            if(next!==scale){scale=next;resize()}
            epoch=now;samples=0;
          }
        }
        const energy=rigid.advance(Math.min(elapsed*.001,.1),cssAspect,config);
        gl.clear(gl.DEPTH_BUFFER_BIT);
        gl.disable(gl.DEPTH_TEST);gl.useProgram(fog.p);
        gl.uniform1f(fog.aspect,cssAspect);gl.drawArrays(gl.TRIANGLES,0,3);
        gl.enable(gl.DEPTH_TEST);gl.useProgram(main.p);
        gl.uniform4fv(main.lens,lens);gl.uniform3fv(main['pupil[0]'],pupils);gl.uniform1f(main.energy,energy);
        for(let i=0;i<matrices.length;i++){
          gl.uniformMatrix4fv(main.model,false,matrices[i]);
          const range=mesh.ranges[i];
          gl.bindVertexArray(arrays[i]);
          gl.drawElements(gl.TRIANGLES,range[0],gl.UNSIGNED_SHORT,range[1]);
        }
        gl.bindVertexArray(null);
        if(energy>.001){
          gl.useProgram(flare.p);gl.uniform4fv(flare.lens,lens);gl.uniform3fv(flare['pupil[0]'],pupils);gl.uniform1f(flare.energy,energy);
          gl.enable(gl.BLEND);gl.depthMask(false);gl.drawArraysInstanced(gl.TRIANGLES,0,3,2);
          gl.depthMask(true);gl.disable(gl.BLEND);
        }
        frames++;
        if(config.motion===0&&idle)return;
        schedule(mini?50:idle?27:0);
      }
      function pointer(e){
        if(paused||disposed||(!config.sensitivity&&drag===null))return;
        if(drag===e.pointerId){
          target.orbit+=(e.clientX-px)*.007;target.tilt=clamp(target.tilt+(e.clientY-py)*.005,-.55,.55);
          target.x=target.y=0;px=e.clientX;py=e.clientY;
        }else{
          target.x=clamp(2*(e.clientX-box.left)/w-1,-1,1);
          target.y=clamp(1-2*(e.clientY-box.top)/h,-1,1);
        }
        lastInput=performance.now();wake();
      }
      function resetCamera(){
        target.orbit=target.tilt=target.x=target.y=0;target.zoom=1;
        lastInput=performance.now();wake();
      }
      listen(window,'pointermove',pointer,{passive:true});
      if(mini)target.zoom=1.18;
      if(!mini){
        listen(canvas,'pointerdown',e=>{
          if(e.button!==0)return;
          drag=e.pointerId;px=e.clientX;py=e.clientY;canvas.setPointerCapture(drag);pointer(e);
        });
        listen(canvas,'lostpointercapture',()=>{drag=null});
        listen(canvas,'dblclick',resetCamera);
        listen(canvas,'wheel',e=>{
          e.preventDefault();target.zoom=clamp(target.zoom*Math.exp(-e.deltaY*.0011),.78,2.38);
          lastInput=performance.now();wake();
        },{passive:false});
      }
      listen(canvas,'webglcontextlost',e=>{if(!disposed){e.preventDefault();stop();options.onLost?.()}});
      listen(window,'resize',resize,{passive:true});
      listen(document,'visibilitychange',()=>document.hidden?stop():wake());
      return {
        dispose,resetCamera,
        setPaused(v){paused=v;if(v)stop();else{resize();wake()}},
        update(){const next=settings();if(next.quality!==config.quality){config=next;resize()}else config=next;lastInput=performance.now();wake()},
        setBusy(v){target.busy=v;wake()},
        triggerGlobalVolley(){rigid.pulse();lastInput=performance.now();wake()},
        inspect:()=>({frames,paused,drawCalls:config.glow>0?9:8,scale,avg,disposed})
      };
    }catch(error){dispose();throw error}
  }
  window.PrismPortrait={create,decode,rig};
})();
