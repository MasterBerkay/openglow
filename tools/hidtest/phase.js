// Show one layout-test phase and leave it on: node phase.js <1|2|3|4|off>
const { HID, sc, find, send } = require('./rb.js');
const dev = new HID.HID(find().main.path);
const off = [1, 0, 0, 0, 63];
const phases = {
  1: [[1, 255, 0, 0, 17], [18, 0, 255, 0, 46], [47, 0, 0, 255, 63]],
  2: [off, [1, 255, 255, 255, 1]],
  3: [off, [63, 255, 255, 255, 63]],
  4: [off, [17, 255, 255, 0, 17], [18, 255, 0, 255, 18], [46, 255, 255, 0, 46], [47, 255, 0, 255, 47]],
  off: [off],
};
send(dev, sc(phases[process.argv[2]])); dev.close();
console.log('fase', process.argv[2], 'verstuurd');
