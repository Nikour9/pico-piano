// Plays the same music on two firmwares and compares every sample they send to the amplifier.
//   node compare.mjs <bootrom.bin> <a.uf2> <b.uf2>
// Notes arrive over USB at the same moment of the same audio block, so the two must be identical. If they are not,
// the second gets everything a block later: a version that starts its blocks late has a head start of just that.
import { spawn } from 'node:child_process';
import { fileURLToPath } from 'node:url';
import { Board } from './board.mjs';
import { makeBank } from './bank.mjs';

const [bootrom, a, b, sound, seed] = process.argv.slice(2);
const SOUNDS = ['organ', 'piano', 'theremin', 'prisoner'];

async function perform(uf2, later = 0) {
  const board = new Board({ bootrom, uf2: [uf2], bank: makeBank() });
  // Well before core 1 looks for events, so that a few cycles more or less do not move one to another block.
  const at = async (block) => { const from = (block + later) * 64; while (board.audio.length < from - 14) { board.run(board.audio.length < from - 60 ? 250 : 20); await null; await null; await null; } };
  let block = 150, state = seed * 2654435761 >>> 0;
  const random = (n) => { state ^= state << 13; state ^= state >>> 17; state ^= state << 5; state >>>= 0; return state % n; };
  await at(block);
  if (!board.usb.ready) throw new Error('USB not ready');
  // The bank is there, so the board starts with the piano. Not every version has the same sounds in between.
  for (let i = 0, now = 'piano'; i < 5; i++) { if (now !== sound) board.usb.send('s\n'); await at((block += 8)); now = board.usb.text.match(/.*sound (\w+)/s)?.[1] ?? now; }
  const held = [];
  for (let i = 0; i < 90; i++) {
    await at((block += 1 + random(18)));
    const what = random(20), u = board.usb;
    if (what < 9) { const note = 30 + random(70); held.push(note); u.play(0x90, note, 100); }
    else if (what < 15 && held.length) u.play(0x80, held.splice(random(held.length), 1)[0], 0);
    else if (what === 15) u.play(0xb0, 64, random(2) * 127);
    else if (what === 16) u.send(`v${20 + random(80)}\n`);
    else if (what === 17) { u.play(0xb0, 123, 0); held.length = 0; }
    else for (let k = 0; k < 4; k++) { await at(++block); const note = 40 + random(40); held.push(note); u.play(0x90, note, 100); }
  }
  await at(block + 60);
  const status = await board.ask('i', 5);
  return { audio: board.audio.slice(0, (block + 60) * 64), cycles: Number(status.match(/max=([\d.]+)%/)[1]), sound: status.match(/sound=(\w+)/)[1] };
}

if (sound !== undefined) {
  const one = await perform(a), first = (x) => one.audio.findIndex((s, i) => s !== x.audio[i]);
  let two = await perform(b), differ = first(two), sooner = '';
  if (differ >= 0) {
    const again = await perform(b, 1), at = first(again);
    if (at < 0) { two = again; differ = at; sooner = ', the second one block sooner'; }
  }
  const loud = one.audio.reduce((m, s) => Math.max(m, Math.abs(s)), 0);
  const ok = differ < 0 && one.sound === sound && two.sound === sound && loud > 1000;
  console.log(`${ok ? 'identical' : 'DIFFERENT'}: ${sound}, ${(one.audio.length / 48000).toFixed(1)} s, peak ${loud}, busiest block ${one.cycles}% and ${two.cycles}%${sooner}${differ < 0 ? '' : `, from sample ${differ}: ${one.audio.slice(differ, differ + 5)} and ${two.audio.slice(differ, differ + 5)}`}`);
  process.exit(ok ? 0 : 1);
}
const codes = await Promise.all(SOUNDS.map((s, i) => new Promise((done) => spawn(process.execPath, [fileURLToPath(import.meta.url), bootrom, a, b, s, `${i + 1}`], { stdio: 'inherit' }).on('close', done))));
process.exit(codes.some(Boolean) ? 1 : 0);
