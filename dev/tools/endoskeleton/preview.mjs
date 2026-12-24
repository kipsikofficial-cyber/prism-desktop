// Offline reference rasterizer for inspecting the real indexed GLB without a GPU.
export function preview(mesh,rig,W,H,config){
  const packed=new Uint8Array(mesh.bytes),sn=new Int8Array(mesh.bytes),short=new Int16Array(mesh.bytes);
  const zb=new Float32Array(W*H).fill(1e6),g=new Float32Array(W*H*8),img=new Uint8Array(W*H*4);
  const V=Array.from({length:packed.length/16},()=>new Float32Array(7));
  const {lens,matrices,pupils}=rig;
  const [fx,fy,dist,center]=lens;
  const unit=(x,y,z)=>{let l=Math.hypot(x,y,z)||1;return [x/l,y/l,z/l]};
  const dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2];
  const lights=[[.47,.86,.54,1.32,1.63,1.88,.054],[-.82,.33,.31,.62,.44,.30,.078],[.44,.55,-.79,1.82,2.4,2.8,.048],[-.3,-.6,.62,.15,.19,.23,.11]].map(l=>[unit(...l),l.slice(3,6),l[6]]);
  const panels=[[.36,.85,.24,.53,.13,1.05,.75,.91,1],[.95,.12,-.2,.1,.74,.96,.52,.75,.93],[-.84,.39,.45,.08,.51,.52,.64,.70,.79],[-.92,-.13,-.29,.14,.41,.42,.9,.48,.26]].map(l=>{
    const w=unit(...l),u=unit(-w[2],0,w[0]),v=[w[1]*u[2],w[2]*u[0]-w[0]*u[2],-w[1]*u[0]];
    return [w,u,v,l];
  });
  const a=Uint32Array.from(mesh.indices);
  for(let m=0;m<mesh.ranges.length;m++){
    const [len,off,first]=mesh.ranges[m],r=matrices[m];
    for(let i=off/2;i<off/2+len;i++){
      a[i]+=first;
      const j=a[i],p=V[j];if(p[2])continue;
      for(let k=0;k<3;k++){
        p[k]=(short[j*8]*r[k]+short[j*8+1]*r[k+4]+short[j*8+2]*r[k+8])/40+r[k+12];
        p[k+3]=(sn[j*16+6]*r[k]+sn[j*16+7]*r[k+4]+sn[j*16+8]*r[k+8])/127;
      }
      p[6]=packed[j*16+9]/255;
      p[2]=dist-p[2];p[0]=(1+p[0]*fx/p[2])*W*.5;p[1]=(1-(p[1]-center)*fy/p[2])*H*.5;
    }
  }
  for(let i=0;i<a.length;i+=3){
    const A=V[a[i]],B=V[a[i+1]],C=V[a[i+2]],bx=B[0]-A[0],by=B[1]-A[1],cx=C[0]-A[0],cy=C[1]-A[1],det=bx*cy-cx*by;
    if(Math.abs(det)<.001)continue;
    const left=Math.max(0,Math.ceil(Math.min(A[0],B[0],C[0]))),right=Math.min(W-1,Math.max(A[0],B[0],C[0])),top=Math.max(0,Math.ceil(Math.min(A[1],B[1],C[1]))),bot=Math.min(H-1,Math.max(A[1],B[1],C[1]));
    for(let y=top;y<=bot;y++)for(let x=left;x<=right;x++){
      const s=((x-A[0])*cy-(y-A[1])*cx)/det,t=((y-A[1])*bx-(x-A[0])*by)/det,o=1-s-t;
      if(s<0||t<0||o<0)continue;
      const j=y*W+x,z=A[2]*o+B[2]*s+C[2]*t;
      if(z>zb[j])continue;
      zb[j]=z;for(let k=3;k<=6;k++)g[8*j+k]=A[k]*o+B[k]*s+C[k]*t;
      g[8*j]=a[i]*16;
    }
  }
  let seed=501;const rand=()=>((seed=(1664525*seed+1013904223)>>>0)/4294967296);
  const grade=x=>Math.round(255*Math.min(1,Math.max(0,x*(2.51*x+.03)/(x*(2.43*x+.59)+.14)))**.454545);
  for(let y=0;y<H;y++)for(let x=0;x<W;x++){
    let j=y*W+x,z=zb[j],i=4*j,o=j*8;img[i+3]=255;
    if(z>9e5){
      const haze=Math.exp(-4.3*(1.35*((x-.52*W)/H)**2+.93*(y/H-.39)**2))*(.85+.08*Math.sin((x+y*.3)/42)+.14*rand());
      img[i]=2+22*haze;img[i+1]=2+38*haze;img[i+2]=3+46*haze;continue;
    }
    const X=(x/W*2-1)*z/fx,Y=(1-y/H*2)*z/fy+center,Z=dist-z,b=g[o],v=unit(-X,center-Y,z);
    const n=unit(g[o+3]+(rand()-.5)*.043,g[o+4]+(rand()-.5)*.043,g[o+5]+(rand()-.5)*.043);
    if(dot(n,v)<0)for(let k=0;k<3;k++)n[k]*=-1;
    const nv=Math.max(.045,dot(n,v)),r=n.map((x,i)=>2*nv*x-v[i]),metal=packed[b+13]/255;
    const rough=Math.max(.15,packed[b+14]/255+.17*(rand()-.5)),alpha=rough**2,ao=g[o+6]**1.65*(.16+.84*Math.max(0,Math.min(1,(Y+585)/343)));
    const f0=[0,1,2].map(k=>.04*(1-metal)+metal*packed[b+10+k]/255);
    const c=[.025,.037,.048].map(t=>t*(.12+Math.max(0,r[1]+.42)));
    for(const [w,u,q,l] of panels)if(dot(r,w)>.39){
      const d=Math.max(Math.abs(dot(r,u))-l[3],Math.abs(dot(r,q))-l[4]),k=.04+alpha*1.35,t=Math.min(1,Math.max(0,(k-d)/(2*k)));
      for(let i=0;i<3;i++)c[i]+=l[6+i]*l[5]*t*t*(3-2*t);
    }
    for(let i=0;i<3;i++)c[i]*=(f0[i]+(Math.max(1-rough,f0[i])-f0[i])*(1-nv)**5)*(1-rough*.62);
    for(const [l,col,size] of lights){
      const nl=dot(n,l);if(nl<=0)continue;
      const h=unit(v[0]+l[0],v[1]+l[1],v[2]+l[2]),nh=Math.max(0,dot(n,h)),a=alpha*alpha+size,k=.5*Math.sqrt(a);
      const spec=a/(Math.PI*(nh*nh*(a-1)+1)**2)*.25/((nv*(1-k)+k)*(nl*(1-k)+k));
      for(let i=0;i<3;i++){const f=f0[i]+(1-f0[i])*(1-dot(v,h))**5;c[i]+=col[i]*nl*(spec*f+(1-f)*(1-metal)*packed[b+10+i]/255*.31831)}
    }
    const glow=packed[b+15],emission=[[0,0,0],[.42,.001,0],[4,.065,.016],[11,2.1,1.3]][glow];
    let flare=0;
    for(let k of [0,3]){const d=dist-pupils[k+2]-3;if(d<=z){
      const rr=(((x/W*2-1)*d/fx-pupils[k])**2+((1-y/H*2)*d/fy+center-pupils[k+1])**2)/1024;
      flare+=.52*Math.exp(-rr*22)+.16*Math.exp(-rr*4.8);
    }}
    for(let l=0;l<3;l++)img[i+l]=Math.min(255,grade(c[l]*ao+config.glow*emission[l])+config.glow*255*flare*[1,.092,.039][l]);
  }
  return img;
}
