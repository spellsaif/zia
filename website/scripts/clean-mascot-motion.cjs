// Produce clean, transparent mascot motion from the hand-drawn keyframe GIFs.
// No chroma-keying or cross-dissolving between different facial expressions.
const {spawnSync}=require('node:child_process');
const path=require('node:path');
const W=352,H=352,S=W*H*4;
const file=process.argv[2],output=process.argv[3];
if(!file||!output)throw Error('usage: clean-mascot-motion.cjs INPUT.gif OUTPUT.webp');
function run(args,input){const r=spawnSync('ffmpeg',['-hide_banner','-loglevel','error','-threads','2',...args],{input,maxBuffer:160*1024*1024});if(r.status!==0)throw Error(r.stderr.toString());return r.stdout}
const raw=run(['-ignore_loop','1','-i',file,'-vf','format=rgba','-fps_mode','passthrough','-f','rawvideo','-pix_fmt','rgba','-']);
if(raw.length%S)throw Error('Unexpected frame size');
const frames=Array.from({length:raw.length/S},(_,i)=>raw.subarray(i*S,(i+1)*S));
if(frames.length!==12)throw Error('Expected 12 original poses, got '+frames.length);
const centers={welcome:[187,195],benchmark:[173,200],docs:[176,205],engine:[177,209],install:[191,199],'zia-coding':[177,217]};
const [faceX,faceY]=centers[path.basename(file,'.gif')]??[176,200];
// Keep the face from a single authored pose. Feather the protection into its outline.
const faceWeight=new Float32Array(W*H);
for(let y=0;y<H;y++)for(let x=0;x<W;x++){const r=Math.hypot((x-faceX)/60,(y-faceY)/42);const w=Math.min(1,Math.max(0,(r-0.88)/0.48));faceWeight[y*W+x]=w*w*(3-2*w)}
const step=8,G=Math.ceil(W/step)+1,J=Math.ceil(H/step)+1;
const lum=(f,i)=>{let a=f[i+3]/255;return (f[i]*.299+f[i+1]*.587+f[i+2]*.114)*a+255*(1-a)};
function gray(f){const o=new Float32Array(W*H);for(let i=0;i<o.length;i++)o[i]=lum(f,4*i);return o}
function flow(a,b){
  const x=new Float32Array(G*J),y=new Float32Array(G*J);
  function score(cx,cy,dx,dy,stride,rad){
    let c=0,n=0;
    for(let py=-rad;py<=rad;py+=stride)for(let px=-rad;px<=rad;px+=stride){
      let xx=cx+px,yy=cy+py,tx=xx+dx,ty=yy+dy;
      if(xx<0||yy<0||xx>=W||yy>=H||tx<0||ty<0||tx>=W||ty>=H)continue;
      let d=a[yy*W+xx]-b[ty*W+tx];c+=d*d;n++;
    }
    return n?c/n+0.7*(dx*dx+dy*dy):1e9;
  }
  for(let gy=0;gy<J;gy++)for(let gx=0;gx<G;gx++){
    const cx=Math.min(W-1,gx*step),cy=Math.min(H-1,gy*step),i=gy*G+gx;
    let zero=score(cx,cy,0,0,2,8);
    if(zero<6)continue;
    let bx=0,by=0,best=score(cx,cy,0,0,4,12);
    for(let dy=-24;dy<=24;dy+=4)for(let dx=-24;dx<=24;dx+=4){let s=score(cx,cy,dx,dy,4,12);if(s<best){best=s;bx=dx;by=dy}}
    let ox=bx,oy=by;best=score(cx,cy,bx,by,2,8);
    for(let dy=oy-3;dy<=oy+3;dy++)for(let dx=ox-3;dx<=ox+3;dx++){let s=score(cx,cy,dx,dy,2,8);if(s<best){best=s;bx=dx;by=dy}}
    // Discard noisy/ambiguous matches rather than warping linework across occlusions.
    if(best<zero*.72){const mag=Math.hypot(bx,by);const scale=mag>13?13/mag:1;x[i]=bx*scale;y[i]=by*scale}
  }
  return {x,y};
}
function at(arr,x,y){const xx=Math.max(0,Math.min(G-1.001,x/step)), yy=Math.max(0,Math.min(J-1.001,y/step)),i=Math.floor(xx),j=Math.floor(yy),u=xx-i,v=yy-j,k=j*G+i;return (arr[k]*(1-u)+arr[k+1]*u)*(1-v)+(arr[k+G]*(1-u)+arr[k+G+1]*u)*v}
function warp(src,field,t){
  if(t===0)return src;
  const out=Buffer.alloc(S);
  for(let y=0;y<H;y++)for(let x=0;x<W;x++){
    const i=(y*W+x)*4;
    // Inverse map through a smooth field; use only one drawing at each instant.
    const amount=t*faceWeight[y*W+x];
    let sx=x-amount*at(field.x,x,y),sy=y-amount*at(field.y,x,y);
    for(let k=0;k<2;k++){let ax=x-amount*at(field.x,sx,sy),ay=y-amount*at(field.y,sx,sy);sx=(sx+ax)*.5;sy=(sy+ay)*.5}
    if(sx<0||sy<0||sx>=W-1||sy>=H-1)continue;
    const xx=Math.floor(sx),yy=Math.floor(sy),u=sx-xx,v=sy-yy,p=(yy*W+xx)*4;
    let w=[(1-u)*(1-v),u*(1-v),(1-u)*v,u*v],p0=[p,p+4,p+W*4,p+W*4+4],alpha=0,r=0,g=0,b=0;
    for(let k=0;k<4;k++){let a=src[p0[k]+3]*w[k];alpha+=a;r+=a*src[p0[k]];g+=a*src[p0[k]+1];b+=a*src[p0[k]+2]}
    if(alpha>0.5){out[i]=Math.round(r/alpha);out[i+1]=Math.round(g/alpha);out[i+2]=Math.round(b/alpha);out[i+3]=Math.round(alpha)}
  }
  return out;
}
const grays=frames.map(gray),result=[];
for(let i=0;i<frames.length;i++){
  const j=(i+1)%frames.length;
  let f=flow(grays[i],grays[j]),b=flow(grays[j],grays[i]);
  // 8 samples per authored pose, 60 fps. Hard switches only at pose midpoint;
  // no duplicated eyes or transparent crossfade of fingers/props.
  for(let k=0;k<8;k++){let t=k/8;result.push(t<.5?warp(frames[i],f,t):warp(frames[j],b,1-t))}
}
run(['-f','rawvideo','-pix_fmt','rgba','-s',W+'x'+H,'-r','60','-i','-','-c:v','libwebp_anim','-lossless','0','-quality','91','-compression_level','5','-loop','0','-y',output],Buffer.concat(result));
console.log(output,result.length+' frames');
