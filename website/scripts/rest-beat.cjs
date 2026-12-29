// Adjust the first ANMF duration in a WebP loop without re-encoding pixels.
// A deliberate stationary pose before the next action reads as natural timing.
const fs = require('node:fs');
const file = process.argv[2], extra = Number(process.argv[3] || 360);
const b = fs.readFileSync(file);
if (b.toString('ascii',0,4)!=='RIFF' || b.toString('ascii',8,12)!=='WEBP') throw Error('Not a WebP');
let found = false;
for (let i=12; i+8<=b.length;) {
  const type=b.toString('ascii',i,i+4), len=b.readUInt32LE(i+4);
  if(i+8+len>b.length) throw Error('Invalid chunk size');
  if(type==='ANMF') { const at=i+20; const old=b.readUIntLE(at,3); if(old>=15&&old<=40) b.writeUIntLE(old+extra,at,3); found=true; break; }
  i += 8+len+(len%2);
}
if(!found)throw Error('Not animated');
fs.writeFileSync(file,b);
