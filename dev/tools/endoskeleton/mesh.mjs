// Right-handed glTF coordinates. Y up, viewer on +Z. One drawing unit = 0.65 mm.
export const unit = .00065;
export const add=(a,b)=>a.map((x,i)=>x+b[i]), sub=(a,b)=>a.map((x,i)=>x-b[i]), mul=(a,k)=>a.map(x=>x*k);
export const cross=([x,y,z],[i,j,k])=>[y*k-z*j,z*i-x*k,x*j-y*i], dot=(a,b)=>a[0]*b[0]+a[1]*b[1]+a[2]*b[2];
export const norm=a=>mul(a,1/(Math.hypot(...a)||1)), mix=(a,b,t)=>add(a,mul(sub(b,a),t));
export const tau=Math.PI*2;

export function createModel(compact=false){
  const parts=new Map(), X=[1,0,0], Y=[0,1,0], Z=[0,0,1];
  let side=1, group='Frame';
  function mirror(fn){ for(side of [1,-1])fn(side); side=1; }
  function part(id){group=id}
  function surface(mat,rings,flip=false,cap=false){
    const id=group+'/'+mat;
    if(!parts.has(id))parts.set(id,{group,mat,v:[],n:[],i:[]});
    const {v,n,i}=parts.get(id),start=v.length,N=rings[0].length;
    for(const ring of rings)for(const [x,y,z] of ring){v.push([side*x,y,z]);n.push([0,0,0])}
    const reverse=flip!==(side<0);
    function tri(a,b,c){
      if(reverse)[b,c]=[c,b];
      const f=cross(sub(v[b],v[a]),sub(v[c],v[a]));
      if(dot(f,f)<1e-14)return;
      i.push(a,b,c);
      const m=norm(f);
      for(const j of [a,b,c])n[j]=add(n[j],m);
    }
    for(let k=1;k<rings.length;k++)for(let j=0;j<N;j++){
      const a=start+N*(k-1)+j,b=start+N*(k-1)+(j+1)%N;
      tri(a,b,a+N); tri(b,b+N,a+N);
    }
    if(cap){
      // Ear clip concave face plates in their drawing plane, avoiding fan folds.
      const contour=rings.at(-1),order=contour.map((_,i)=>i),back=N*(rings.length-1)+start;
      const area=(a,b,c)=>{const A=contour[a],B=contour[b],C=contour[c];return (B[0]-A[0])*(C[1]-A[1])-(B[1]-A[1])*(C[0]-A[0])};
      const sign=Math.sign(order.reduce((s,j)=>s+area(0,j,(j+1)%N),0));
      while(order.length>=3){
        let found=false;
        for(let i=0;i<order.length;i++){
          const a=order.at(i-1),b=order[i],c=order[(i+1)%order.length];
          if(sign*area(a,b,c)<-1e-6)continue;
          if(order.some(d=>d!==a&&d!==b&&d!==c&&sign*area(a,b,d)>0&&sign*area(b,c,d)>0&&sign*area(c,a,d)>0))continue;
          tri(back+a,back+b,back+c);tri(start+c,start+b,start+a);
          order.splice(i,1);found=true;break;
        }
        if(!found)break;
      }
    }
  }
  const arr=(n,f)=>Array.from({length:n},(_,i)=>f(i*tau/n,i)),pow=(x,k)=>Math.sign(x)*Math.abs(x)**k;
  // Closed lathe along an arbitrary axis, including shallow bevels on both faces.
  function lathe(o,dir,profile,m='steel',N=24,phase=0){
    if(compact)N=Math.max(6,Math.round(N*.5));
    const w=norm(dir),u=norm(cross(Math.abs(w[1])<.95?Y:Z,w)),v=cross(w,u);
    surface(m,profile.map(([t,r])=>arr(N,a=>add(add(o,mul(w,t)),add(mul(u,r*Math.cos(a+phase)),mul(v,r*Math.sin(a+phase)))))));
  }
  function rod(a,b,r,m='steel',N=16,bevel=.13){
    const d=sub(b,a),h=Math.hypot(...d),e=Math.min(r*bevel,h*.22);
    if(compact)return lathe(a,d,[[0,.002],[0,r],[h,r],[h,.002]],m,N);
    lathe(a,d,[[0,.002],[0,r-e],[e,r],[h-e,r],[h,r-e],[h,.002]],m,N);
  }
  function hoop(o,d,r,t,m='edge',N=32,K=6){
    if(compact){if(t<1.6)return;K=4}
    lathe(o,d,arr(K+1,(_,i)=>[t*Math.sin(tau*i/K),r+t*Math.cos(tau*i/K)]),m,N);
  }
  function ball(o,rx,ry,rz,m='steel',N=24,K=14){
    if(compact){N=Math.max(8,Math.floor(N*.55));K=Math.max(5,Math.round(K*.6))}
    surface(m,Array.from({length:K+1},(_,i)=>{const b=Math.PI*(i/K-.5);
      return arr(N,a=>add(o,[rx*Math.sin(a)*Math.cos(b),ry*Math.sin(b),rz*Math.cos(a)*Math.cos(b)]))}));
  }
  function cable(path,r,m='black',N=9,res=5){
    if(compact){if(r<1.4)return;N=6;res=2}
    const points=[];
    for(let i=0;i<path.length-1;i++){
      const a=path[Math.max(0,i-1)],b=path[i],c=path[i+1],d=path[Math.min(path.length-1,i+2)];
      for(let j=0;j<res;j++){
        const t=j/res;
        points.push(b.map((x,k)=>.5*(2*x+t*((c[k]-a[k])+t*((2*a[k]-5*x+4*c[k]-d[k])+t*(3*(x-c[k])+d[k]-a[k]))))));
      }
    }
    points.push(path.at(-1));let u;
    surface(m,points.map((o,i)=>{
      const w=norm(sub(points[Math.min(i+1,points.length-1)],points[Math.max(0,i-1)]));
      if(!u)u=norm(cross(Math.abs(w[1])>.9?X:Y,w));
      const v=norm(cross(w,u));u=cross(v,w);
      return arr(N,a=>add(o,add(mul(u,r*Math.cos(a)),mul(v,r*Math.sin(a)))));
    }));
  }
  function round(loop,n=1,f=.18){
    if(compact)n=Math.min(1,n);
    for(let j=0;j<n;j++)loop=loop.flatMap((p,i)=>[mix(p,loop[(i+loop.length-1)%loop.length],f),mix(p,loop[(i+1)%loop.length],f)]);
    return loop;
  }
  const shift=(loop,z)=>loop.map(([x,y,d])=>[x,y,d+z]);
  const inset=(loop,s)=>{const c=mul(loop.reduce(add),1/loop.length);return loop.map(a=>mix(a,c,s))};
  // Clockwise control polygons, outer skin, polished rim, bore, back wall.
  function panel(loop,depth,m='steel',b=.06,k=1){
    const P=round(loop,k),Q=inset(P,b),f=Math.min(depth*.23,2.4);
    surface(m,[shift(Q,-depth),shift(P,-depth+f),shift(P,-f),shift(inset(P,b*.26),-f*.22),Q,inset(P,b+.01)],true,true);
  }
  function band(outer,inner,depth,m='steel',k=2){
    let A=round(outer,k),B=round(inner,k);
    const l=(t,h)=>shift(A.map((p,i)=>mix(p,B[i],t)),h);
    surface(m,[l(.12,-depth),l(0,-depth+2),l(0,-2.8),l(.035,-.85),l(.13,0),l(.45,.7),l(.79,0),l(.95,-.8),l(1,-2.8),l(1,-depth+2),l(.89,-depth),l(.12,-depth)],true);
  }
  function bolt(o,r=3.5,d=Z){
    if(compact&&r<4)return;
    const facets=r<3?8:12;
    lathe(o,d,[[-1,r],[0,r],[.48,r*.86],[.48,r*.63],[0,r*.54]],'edge',facets);
    lathe(o,d,[[.05,.001],[.05,r*.64],[.47,r*.64],[.52,r*.52],[.52,.001]],'void',6,.22);
  }
  function piston(a,b,r){
    const d=sub(b,a),p=t=>mix(a,b,t);
    rod(a,b,r*.53,'edge',16);
    rod(p(.16),p(.73),r,'gun',20);
    for(const t of [.12,.695])rod(p(t),p(t+.058),r*1.07,'steel',20);
    for(const t of [.19,.66,.82])hoop(p(t),d,t===.82?r*.56:r,r*.06,'black',18,5);
    for(const pt of [a,b])ball(pt,r*1.16,r*1.16,r*1.16,'gun',16,9);
  }
  function loft(rows,m='steel',N=64){
    if(compact)N=Math.max(20,N>>1);
    surface(m,rows.map(([y,rx,rz,z,k=1,cut=0])=>arr(N,a=>[rx*pow(Math.sin(a),k),y+cut*Math.cos(2*a),z+rz*pow(Math.cos(a),k)])));
  }
  return {parts,part,mirror,lathe,rod,hoop,ball,cable,arr,round,shift,inset,panel,band,bolt,piston,loft,surface,X,Y,Z};
}
