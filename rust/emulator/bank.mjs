// A small made-up piano bank in the real format (tools/piano/bank.py): 17 zones of three keys, each a
// plucked tone that ends in a loop. The real recordings are not in the repository.
import { crc32 } from './board.mjs';
export function makeBank() {
  const ZONES = 17, RATE = 24000, LOOP_OVERRUN = 160, zones = [], audio = [];
  for (let z = 0; z < ZONES; z++) {
    const root = 37 + 3 * z, period = RATE / (440 * 2 ** ((root - 69) / 12));
    const attack = 3000 + 40 * z, cycles = Math.round(1500 / period), loop = Math.round(cycles * period);
    zones.push([z === 0 ? 0 : root - 1, z === ZONES - 1 ? 127 : root + 1, root, 2, audio.length, attack, loop, 32700 - 4 * z, 31900 - 60 * z]);
    for (let i = 0; i < attack + loop + LOOP_OVERRUN; i++) {
      const turn = (2 * Math.PI * i * cycles) / loop, loud = 9000 + 9000 * Math.exp(-i / 700);
      audio.push(Math.round(loud * (0.6 * Math.sin(turn) + 0.25 * Math.sin(2 * turn) + 0.15 * Math.sin(5 * turn))));
    }
    if (audio.length % 2) audio.push(0);
  }
  const bytes = Buffer.alloc(16 + 24 * ZONES + 2 * audio.length);
  zones.forEach(([low, high, root, divider, ...numbers], z) => {
    const at = 16 + 24 * z;
    bytes.set([low, high, root, divider], at);
    numbers.forEach((n, i) => bytes.writeInt32LE(n, at + 4 + 4 * i));
  });
  audio.forEach((sample, i) => bytes.writeInt16LE(sample, 16 + 24 * ZONES + 2 * i));
  [0x31425050, bytes.length, crc32(bytes.subarray(16)), ZONES].forEach((n, i) => bytes.writeUInt32LE(n, 4 * i));
  return bytes;
}
