import {norm,cross,dot,sub,unit} from './mesh.mjs';
import {sculpt} from './sculpt.mjs';
import {writeFileSync,mkdirSync} from 'node:fs';
import {gzipSync} from 'node:zlib';
const palette={ // linear RGB, metallic, perceptual roughness
  steel:[.42,.45,.47,.95,.32],gun:[.135,.153,.17,.91,.39],edge:[.68,.7,.71,.99,.22],
  black:[.026,.03,.036,.64,.48],void:[.004,.005,.006,.2,.62],tooth:[.54,.50,.442,.87,.38],
  ruby:[.28,.006,.002,.81,.21],iris:[.6,.01,.004,.61,.18],core:[.98,.12,.02,.46,.15]
};
const glow={ruby:[.31,0,0],iris:[1,.013,.002],core:[1,.33,.15]};
// Offline hemispherical visibility by Fibonacci depth sampling. No runtime AO pass.
export function visibility(parts,S=832,M=64){
  const vertices=parts.flatMap(a=>a.v),normals=parts.flatMap(a=>a.n),indices=[];
  let offset=0;
  for(const a of parts){for(const i of a.i)indices.push(i+offset);offset+=a.v.length}
  const x=new Float32Array(offset),y=x.slice(),z=x.slice(),weight=x.slice(),open=x.slice();
  const depth=new Float32Array(S*S);
  for(let k=0;k<M;k++){
    const a=2.39996323*k,t=(2*k+1)/M-1,r=Math.sqrt(1-t*t);
    const w=[r*Math.cos(a),t,r*Math.sin(a)],u=norm(cross([0,1,0],w)),v=cross(w,u);
    depth.fill(-1e4);
    for(let i=0;i<offset;i++){
      const p=vertices[i],b=p[1]+207;
      x[i]=(u[0]*p[0]+u[1]*b+u[2]*p[2])*S/1250+S/2;
      y[i]=(v[0]*p[0]+v[1]*b+v[2]*p[2])*S/1250+S/2;
      z[i]=dot(w,p);
    }
    for(let j=0;j<indices.length;j+=3){
      const A=indices[j],B=indices[j+1],C=indices[j+2],x0=x[A],y0=y[A],z0=z[A],
        bx=x[B]-x0,by=y[B]-y0,cx=x[C]-x0,cy=y[C]-y0,det=bx*cy-cx*by;
      if(Math.abs(det)<.001)continue;
      const l=Math.max(0,Math.ceil(Math.min(x0,x[B],x[C]))),h=Math.min(S-1,Math.max(x0,x[B],x[C]));
      const f=Math.max(0,Math.ceil(Math.min(y0,y[B],y[C]))),g=Math.min(S-1,Math.max(y0,y[B],y[C]));
      for(let py=f;py<=g;py++)for(let px=l;px<=h;px++){
        const s=((px-x0)*cy-(py-y0)*cx)/det;
        if(s<0||s>1)continue;
        const t=((py-y0)*bx-(px-x0)*by)/det;
        if(t<0||t+s>1)continue;
        const l=py*S+px,d=z0+s*(z[B]-z0)+t*(z[C]-z0);
        if(d>depth[l])depth[l]=d;
      }
    }
    for(let i=0;i<offset;i++){
      const h=dot(normals[i],w);if(h<=0)continue;
      const dz=depth[Math.round(y[i])*S+Math.round(x[i])]-z[i];
      weight[i]+=h;
      open[i]+=h*(dz<1.6?1:dz>135?.4:Math.max(.025,1-(dz-1.6)*.27));
    }
  }
  let j=0;
  for(const a of parts)a.ao=a.v.map(()=>{const i=j++;return Math.min(1,.08+.92*open[i]/(weight[i]||1))});
}
export function encode(parts){
  const gl={asset:{version:'2.0',generator:'Prism • mechanical portrait'},scene:0,scenes:[{nodes:[]}],nodes:[],meshes:[],materials:[],buffers:[{byteLength:0}],bufferViews:[],accessors:[]};
  const chunks=[];
  function accessor(array,componentType,type,target,extra={}){
    const data=Buffer.from(array.buffer),padding=(4-data.length%4)%4,buf=gl.buffers[0];
    const bufferView=gl.bufferViews.push({buffer:0,byteOffset:buf.byteLength,byteLength:data.length,target})-1;
    chunks.push(data,Buffer.alloc(padding));buf.byteLength+=data.length+padding;
    return gl.accessors.push({bufferView,componentType,type,count:array.length/({VEC3:3,VEC4:4,SCALAR:1}[type]),...extra})-1;
  }
  for(const [name,[r,g,b,metallicFactor,roughnessFactor]] of Object.entries(palette)){
    gl.materials.push({name,pbrMetallicRoughness:{baseColorFactor:[r,g,b,1],metallicFactor,roughnessFactor},emissiveFactor:glow[name]||[0,0,0]});
  }
  for(const name of new Set(parts.map(a=>a.group))){
    const primitives=[];
    for(const a of parts.filter(a=>a.group===name)){
      const min=[Infinity,Infinity,Infinity],max=min.map(x=>-x);
      const positions=Float32Array.from(a.v.flat(),v=>v*unit);
      positions.forEach((v,i)=>{min[i%3]=Math.min(v,min[i%3]);max[i%3]=Math.max(v,max[i%3])});
      const normals=Float32Array.from(a.n.flatMap(n=>dot(n,n)<.5?[0,0,1]:n));
      const colors=Uint8Array.from(a.ao.flatMap(v=>{const c=Math.round(v*255);return [c,c,c,255]}));
      if(a.v.length>=65536||!positions.every(Number.isFinite)||!normals.every(Number.isFinite))throw Error(name);
      const attributes={POSITION:accessor(positions,5126,'VEC3',34962,{min,max}),NORMAL:accessor(normals,5126,'VEC3',34962),COLOR_0:accessor(colors,5121,'VEC4',34962,{normalized:true})};
      primitives.push({attributes,indices:accessor(Uint16Array.from(a.i),5123,'SCALAR',34963),material:Object.keys(palette).indexOf(a.mat)});
    }
    gl.scenes[0].nodes.push(gl.nodes.push({name,mesh:gl.meshes.push({name,primitives})-1})-1);
  }
  const b=Buffer.concat(chunks),j=Buffer.from(JSON.stringify(gl)),js=Buffer.concat([j,Buffer.alloc((4-j.length%4)%4,32)]);
  const words=(...n)=>Buffer.from(new Uint32Array(n).buffer);
  return Buffer.concat([words(0x46546c67,2,28+js.length+b.length,js.length,0x4e4f534a),js,words(b.length,0x004e4942),b]);
}
export function bake(){
  const parts=sculpt();visibility(parts,1024,88);
  const bytes=encode(parts),dir=new URL('../../dist/models/',import.meta.url);
  mkdirSync(dir,{recursive:true});
  writeFileSync(new URL('endoskeleton.glb',dir),bytes);
  const compact=sculpt(true);visibility(compact,640,48);
  writeFileSync(new URL('endoskeleton-hud.glb',dir),encode(compact));
  console.log('GLB',bytes.length,'bytes, gzip',gzipSync(bytes,{level:9}).length);
}
