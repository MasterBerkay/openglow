// Minimal DX Light strip tester (own implementation of the RB/SC protocol)
const HID = require('node-hid');
let seq = 1;
const nextSeq = () => (seq = seq + 1 >= 255 ? 1 : seq + 1);
const cs = b => { let s = 0; for (let i = 0; i < b.length - 1; i++) s += b[i]; b[b.length - 1] = s & 0xff; return b; };
function rb(action, payload = []) {
  const b = Buffer.alloc(6 + payload.length);
  b.write('RB', 0); b[2] = b.length; b[3] = nextSeq(); b[4] = action;
  Buffer.from(payload).copy(b, 5); return cs(b);
}
function sc(segments) { // segments: [[start,r,g,b,end],...]
  const flat = segments.flat(); const b = Buffer.alloc(7 + flat.length);
  b.write('SC', 0); b.writeUInt16BE(b.length, 2); b[4] = nextSeq(); b[5] = 0x80;
  Buffer.from(flat).copy(b, 6); return cs(b);
}
function find() {
  const d = HID.devices().filter(d => d.vendorId === 0x1a86 && d.productId === 0xfe07);
  return { all: d, main: d.find(x => x.interface === 0) };
}
function send(dev, pkt) {
  for (let i = 0; i < pkt.length; i += 64) dev.write([0x00, ...pkt.subarray(i, i + 64)]);
}
function request(dev, pkt, ms = 500) {
  send(dev, pkt);
  const end = Date.now() + ms;
  while (Date.now() < end) {
    const r = dev.readTimeout(100);
    if (r && r.length) { const b = Buffer.from(r); if (b[3] === pkt[3] || b[4] === pkt[4]) return b; }
  }
  return null;
}
const hex = b => b ? [...b].map(x => x.toString(16).padStart(2, '0')).join(' ') : '(geen antwoord)';
module.exports = { HID, rb, sc, find, send, request, hex };

if (require.main === module) {
  const cmd = process.argv[2] || 'info';
  const { all, main } = find();
  if (cmd === 'list') { console.log(all); process.exit(0); }
  if (!main) { console.error('Strip niet gevonden', all); process.exit(1); }
  const dev = new HID.HID(main.path);
  if (cmd === 'info') {
    const r = request(dev, rb(0x82));
    console.log('raw :', hex(r));
    if (r && r.length >= 24) console.log({
      deviceId: r.subarray(5, 8).toString('hex'), displaySize: r[8], lampsAmount: r[11],
      uuid: r.subarray(12, 20).toString('hex'), firmware: `${r[21]}.${r[22]}.${r[23]}`,
      checksumOk: (() => { const n = r[2]; let s = 0; for (let i = 0; i < n - 1; i++) s += r[i]; return (s & 0xff) === r[n - 1]; })()
    });
  } else if (cmd === 'color') {
    const [, , , n, R, G, B] = process.argv.map(Number);
    const p = rb(0x86, [1, R, G, B, n]); console.log('send:', hex(p)); send(dev, p);
  } else if (cmd === 'sync') { // test SC frame: n LEDs in 4 colour blocks
    const n = Number(process.argv[3]); const q = Math.floor(n / 4);
    const cols = [[255,0,0],[0,255,0],[0,0,255],[255,255,255]];
    const segs = cols.map((c, i) => [i * q + 1, ...c, i === 3 ? n : (i + 1) * q]);
    const p = sc(segs); console.log('send:', hex(p)); send(dev, p);
  } else if (cmd === 'off') { send(dev, rb(0x97)); }
  dev.close();
}
