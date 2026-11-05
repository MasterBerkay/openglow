// Per-LED test: 63 segments (one per LED) as a rainbow in one SC packet.
const { HID, sc, find, send, hex } = require('./rb.js');
const n = 63, segs = [];
for (let i = 0; i < n; i++) {
  const h = i / n * 6, x = Math.round(255 * (1 - Math.abs(h % 2 - 1)));
  const [r, g, b] = [[255, x, 0], [x, 255, 0], [0, 255, x], [0, x, 255], [x, 0, 255], [255, 0, x]][Math.floor(h)];
  segs.push([i + 1, r, g, b, i + 1]);
}
const pkt = sc(segs);
const dev = new HID.HID(find().main.path);
send(dev, pkt); dev.close();
console.log('verstuurd:', pkt.length, 'bytes in', Math.ceil(pkt.length / 64), 'HID-reports');
