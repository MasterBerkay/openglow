// Layout test: edges in colours, then single marker LEDs at the corners.
const { HID, sc, find, send } = require('./rb.js');
const sleep = ms => new Promise(r => setTimeout(r, ms));
const dev = new HID.HID(find().main.path);
const frame = segs => send(dev, sc(segs));
const off = [1, 0, 0, 0, 63];
(async () => {
  console.log('fase 1: links rood (1-17), boven groen (18-46), rechts blauw (47-63) - 8 s');
  frame([[1, 255, 0, 0, 17], [18, 0, 255, 0, 46], [47, 0, 0, 255, 63]]); await sleep(8000);
  console.log('fase 2: alleen LED 1 wit - 4 s');
  frame([off, [1, 255, 255, 255, 1]]); await sleep(4000);
  console.log('fase 3: alleen LED 63 wit - 4 s');
  frame([off, [63, 255, 255, 255, 63]]); await sleep(4000);
  console.log('fase 4: hoeken: LED 17 geel + 18 paars, LED 46 geel + 47 paars - 6 s');
  frame([off, [17, 255, 255, 0, 17], [18, 255, 0, 255, 18], [46, 255, 255, 0, 46], [47, 255, 0, 255, 47]]); await sleep(6000);
  frame([off]); dev.close(); console.log('klaar (strip uit)');
})();
