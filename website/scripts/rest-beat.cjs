// Adjust WebP timing and native repetition without re-encoding any pixels.
const fs = require('node:fs');
const file = process.argv[2], extra = Number(process.argv[3] || 360);
const rest = Number(process.argv[4] || 2200);
const b = fs.readFileSync(file);
if (b.toString('ascii',0,4)!=='RIFF' || b.toString('ascii',8,12)!=='WEBP') throw Error('Not a WebP');
let anim=-1, frames=[];
for (let i=12; i+8<=b.length;) {
  const type=b.toString('ascii',i,i+4), len=b.readUInt32LE(i+4);
  if(i+8+len>b.length) throw Error('Invalid chunk size');
  if(type==='ANIM') { if(len!==6)throw Error('Invalid ANIM'); anim=i+12; }
  if(type==='ANMF') { if(len<16)throw Error('Invalid ANMF'); frames.push(i+20); }
  i += 8+len+(len%2);
}
if(anim<0 || frames.length<2)throw Error('Not animated');
b.writeUInt16LE(0,anim); // native infinite repetition
const first=frames[0], last=frames.at(-1);
if(b.readUIntLE(first,3)<=40) b.writeUIntLE(b.readUIntLE(first,3)+extra,first,3);
if(b.readUIntLE(last,3)<=40) b.writeUIntLE(b.readUIntLE(last,3)+rest,last,3);
fs.writeFileSync(file,b);
