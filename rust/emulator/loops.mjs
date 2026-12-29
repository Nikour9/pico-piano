// Runs the synth's assembly loops against the plain Rust ones on an emulated chip (see firmware/loops).
//   node loops.mjs <bootrom.bin> <loops.uf2> [blocks of each loop, default 10000]
import { Board } from './board.mjs';

const [bootrom, uf2, blocks = 10000] = process.argv.slice(2);
const board = new Board({ bootrom, uf2: [uf2] });
if (!(await board.until(() => board.usb.ready, 500))) throw new Error('USB not ready');
const problems = () => board.problems.filter((p) => !/Unimplemented/.test(p));
let results = [];
do {
  await board.go(200);
  const text = await board.ask('i', 15);
  results = [...text.matchAll(/(\w+) same=(\d+) different=(\d+) cycles=(\d+) plain=(\d+)/g)].map(([, name, ...n]) => [name, ...n.map(Number)]);
  if (results.length !== 7) { board.problem(`unexpected report: ${text}`); break; }
} while (results.every(([, , different]) => !different) && results.some(([, same]) => same < blocks) && !problems().length);

for (const [name, same, different, fast, plain] of results)
  console.log(`${different ? 'DIFFERENT' : 'identical'}: ${name.padEnd(8)} ${same} blocks${different ? `, but not ${different}` : ''}. At most ${fast} cycles a block, plain Rust ${plain}`);
for (const p of problems()) console.log(p);
process.exit(results.length && results.every(([, , different]) => !different) && !problems().length ? 0 : 1);
