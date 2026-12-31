// Puts a firmware through its paces on the emulated board.
//   node check.mjs <bootrom.bin> <piano.uf2> [part...]
// The boot ROM is Raspberry Pi's b2.bin: https://github.com/raspberrypi/pico-bootrom-rp2040/releases
// Runs its parts side by side, one per processor. Works for the C++ firmware as well.
import { spawn } from 'node:child_process';
import { availableParallelism } from 'node:os';
import { fileURLToPath } from 'node:url';
import { Board } from './board.mjs';
import { makeBank } from './bank.mjs';

const [bootrom, uf2, ...wanted] = process.argv.slice(2);
let failed = 0;
function check(name, ok, got) { if (!ok) failed++; console.log(`${ok ? 'ok   ' : 'FAIL '} ${name}${ok || got === undefined ? '' : `\n      got ${typeof got === 'string' ? got : JSON.stringify(got)}`}`); }
function same(name, got, want) { check(name, String(got) === String(want), `${got}\n      want ${want}`); }

// Lets the board run until the PC's request is answered.
async function answer(board, promise) { let result; promise.then((r) => (result = { r })); await board.until(() => result, 600); return result.r; }

async function start(options = {}) {
  const board = new Board({ bootrom, uf2: [uf2], bank: makeBank(), ...options });
  board.record = false;
  if (!(await board.until(() => board.usb.ready, 1500))) throw new Error(`no USB: ${board.problems.join('; ')}`);
  await board.go(20);
  return board;
}
async function state(board) {
  const text = await board.ask('i', 8);
  const m = text.match(/^PIANO up=(\d+)s reset=(\S+) sound=(\w+) flash=(\d+)KB bank=(\w+) check=\d+ms\naudio now=([\d.]+)% max=([\d.]+)% missed=(\d+) blocks=(\d+) voices=(\d+) peak=(\d+) vol=(\d+) spare=(\d+)us\nkeys presses=(\d+) scans=(\d+) lost=(\d+) wait_max=(\d+)us loop_max=(\d+)us midi=(\w+) sent=(\d+)\nhand sensor=(\w+) errors=(\d+) restarts=(\d+) at=(-?\d+)mm pedal=(\w+)\nsettings state=(\w+) kept=(\d+\/\w+) saves=(\d+) room=(\d+) write_max=(\d+)us\npc speaker=(\w+) packets=(\d+) missing=(\d+) delay=(\d+)us gaps=(\d+) clock=([+-]\d+)ppm answer=(\d+)us answer_max=(\d+)us\n(?:crash .*\n)?$/);
  if (!m) throw new Error(`strange status: ${JSON.stringify(text)}`);
  const names = 'up reset sound flash bank now max missed blocks voices peak volume spare presses scans lost waitMax loopMax midi sent sensor errors restarts at pedal state kept saves room writeMax speaker packets missing delay gaps clock answer answerMax'.split(' ');
  return Object.fromEntries(names.map((n, i) => [n, /^[+-]?[\d.]+$/.test(m[i + 1]) ? Number(m[i + 1]) : m[i + 1]]));
}
// How loud a note is in some audio.
function level(audio, note) {
  let re = 0, im = 0; const w = 2 * Math.PI * 440 * 2 ** ((note - 69) / 12) / 48000;
  audio.forEach((x, i) => { const h = 1 - Math.cos(2 * Math.PI * i / audio.length); re += x * h * Math.cos(w * i); im += x * h * Math.sin(w * i); });
  return Math.hypot(re, im) * 2 / audio.length;
}
async function select(board, sound) { for (let i = 0; i < 5 && (await state(board)).sound !== sound; i++) await board.ask('s', 5); }
const HARMLESS = /Unimplemented peripheral (write to 0xd10|write to 0x(48|5c|7c|80|84|88|8c|98): 0x0|read from 0x74|write to 0x88: 0x3)|IC_SDA_HOLD|clkDivRestart|BUSCTRL_BASE/;
function clean(board, allow = /^$/) {
  const left = board.problems.filter((p) => !HARMLESS.test(p) && !allow.test(p));
  check('nothing went wrong unnoticed', left.length === 0 && !board.underruns, [...left, `${board.underruns} late samples`]);
}
const midi = (board) => board.usb.takeMidi().join(', ');

const parts = {
  async usb() {
    const b = await start(), u = b.usb;
    const text = (i) => Buffer.from(u.strings[i].slice(2)).toString('utf16le');
    same('identity', Buffer.from(u.device).toString('hex'), '12010002ef020140091201000001010203' + '01');
    same('interfaces', Buffer.from(u.config).toString('hex'),
      '09020a01060100807d' + '080b000202020000' + '0904000001020200' + '04' + '0524002001' + '0524010001' + '04240206' + '0524060001' + '07058103080010' + '09040100020a000000' + '07050202400000' + '07058202400000' +
      '090402000001010002' + '092401000109000103' + '090403000201030000' + '07240100014100' + '062402010100' + '062402020200' + '092403010301020100' + '092403020401010100' + '090503024000000000' + '0525010101' + '090583024000000000' + '0525010103' +
      '080b040201010005' + '090404000001010005' + '09240100011e000105' + '0c24020101010002' + '03000000' + '092403020103000100' +
      '090405000001020000' + '090405010101020000' + '07240101010100' + '0b24020102021001' + '80bb00' + '090504' + '09c400010000' + '07250100000000');
    same('names', [1, 2, 3, 4, 5].map(text).join('|'), 'pico-piano|MT-68 Piano|DEADBEEF01020304|MT-68 Console|MT-68 Speaker');
    same('language', u.strings[0], [4, 3, 9, 4]);
    same('refuses what it does not have', u.windows, null);
    same('remembers the serial settings', await answer(b, u.lineCoding(9600)) && Buffer.from(await answer(b, u.control(0xa1, 0x21, 0, 0, 7))).toString('hex'), '80250000000008');
    same('status of the device', await answer(b, u.control(0x80, 0, 0, 0, 2)), [0, 0]);
    // Endless text: more than the queue holds, in one go.
    u.text = ''; u.send('i\n'.repeat(12)); await b.go(40);
    check('a flood of commands does no harm', (u.text.match(/PIANO/g) ?? []).length >= 2 && (await state(b)).midi === 'on', u.text.length);
    u.text = ''; u.send('x'.repeat(500) + '\nv41\n'); await b.go(20);
    same('a far too long line is ignored', u.text.replace(/pretend.*\n/, ''), 'volume 41\n');
    same('volume 0 is the least', await b.ask('v-5'), 'volume 0\n');
    midi(b); await b.ask('k60 200 128', 300); same('there are 128 notes', midi(b), '90 60 100, 80 60 0');
    u.text = ''; u.send('v5\n'.repeat(6) + 'v41\n'); await b.go(20);
    same('exactly one full packet of text is followed by a shorter one', `${u.text.length} ${u.textFull}`, '64 false');
    // The PC stops reading, with a program still there.
    u.listen(false); u.text = '';
    for (let i = 0; i < 6; i++) { u.send('i\n'); await b.go(10); }
    for (let i = 0; i < 60; i++) u.play(0x90, 60, 100), u.play(0x80, 60, 0);
    await b.go(40);
    u.listen(true); await b.go(20);
    const after = await state(b);
    check('a PC that does not read costs nothing', after.missed === 0 && after.lost === 0 && after.loopMax < 2500, after);
    // Packet numbering starts again when the PC says so.
    for (const address of [0x81, 0x02, 0x82, 0x03, 0x83]) await answer(b, u.clearHalt(address));
    same('still talks after the PC restarts the numbering', await b.ask('v42'), 'volume 42\n');
    // Twice, with one packet between, as a wrong start goes unnoticed after an even number.
    midi(b); b.key(3, true); await b.go(5); await answer(b, u.clearHalt(0x83)); b.key(3, false); await b.go(20);
    same('and still plays', midi(b), '90 39 100, 80 39 0');
    await answer(b, u.control(0, 9, 1, 0, 0)); same('and after it is set up again', await b.ask('v43'), 'volume 43\n');
    u.sleep(true); await b.go(20); u.sleep(false); await b.go(5); same('and after the PC has slept', await b.ask('v45'), 'volume 45\n');
    const resets = u.resets; b.rp.usbCtrl.resetDevice(); await b.until(() => u.resets > resets); await b.until(() => u.ready);
    same('and after a bus reset', await b.ask('v44'), 'volume 44\n');
    same('names are the same', text(3), 'DEADBEEF01020304');
    clean(b);
  },
  async bootloader() {
    let b = await start();
    b.usb.lineCoding(1200); await b.go(30);
    check('opening the port at 1200 baud starts the bootloader', b.bootloader);
    b = await start(); b.usb.send('B\n'); await b.go(10);
    check('so does the command, with the watchdog off', b.bootloader && !b.rp.peripherals[0x40058].enable);
    clean(b);
  },
  async flood() {
    const b = await start();
    await select(b, 'prisoner'); await b.ask('l', 60); await b.ask('r', 5);
    for (let i = 0; i < 60; i++) { b.usb.play(0x90, 40 + i, 100); b.usb.play(0x80, 40 + i, 0); }
    await b.go(30); let s = await state(b);
    check('a flood of notes on top of 16 voices does not hurt the sound', s.missed === 0 && s.lost === 0, s);
    for (let i = 0; i < 1500; i++) { b.usb.play(0x90, 40 + i % 60, 100); b.usb.play(0x80, 40 + i % 60, 0); }
    await b.go(90); await b.ask('p', 3500); s = await state(b);
    same('and after far too many nothing keeps sounding', `${s.missed} ${s.voices}`, '0 0');
    // The pedal goes up at the end of a flood: that must not get lost either.
    await select(b, 'piano'); await b.go(50); b.usb.play(0xb0, 64, 127); await b.go(5);
    for (let i = 0; i < 600; i++) b.usb.play(0x80, i & 127, 0);
    b.usb.play(0xb0, 64, 0); await b.go(4); b.key(0, true); await b.go(60); await b.ask('k60', 1000);
    s = await state(b); same('a pedal released during a flood is up, and a key pressed then sounds', `${s.pedal} ${s.voices} ${s.missed}`, 'up 1 0');
    clean(b);
  },
  // The same steps and expectations as scripts/midi_check.ps1, on the real board.
  async midi1() {
    const b = await start();
    await b.ask('v0'); await select(b, 'piano'); await b.go(50); midi(b);
    await b.ask('k60', 250); same('key press reaches the PC', midi(b), '90 60 100, 80 60 0');
    // A full packet needs a shorter one after it, or some drivers hold it back.
    b.usb.listen(false); await b.ask('x150'); await b.ask('k48 50 52 53 55 57 59 60', 300); b.usb.listen(true); await b.go(10);
    check('17 messages at once, the last 16 in one packet', b.usb.midi.length === 17 && !b.usb.midiFull, [b.usb.midi.length, b.usb.midiFull]);
    await b.go(1200); midi(b);
    await b.ask('k84', 60); await b.ask('p', 250);
    same('panic ends the note, then resets', midi(b), '90 84 100, 80 84 0, B0 64 0, B0 123 0, B0 120 0, E0 0 64');
    b.usb.play(0x95, 60, 100); b.usb.play(0x90, 64, 1); await b.go(20);
    same('PC plays two notes', (await state(b)).voices, 2);
    b.usb.play(0x95, 60, 0); b.usb.play(0x80, 64, 0); await b.go(350);
    same('PC releases them', (await state(b)).voices, 0);
    for (const [name, number] of [['notes', 123], ['sound', 120]]) {
      b.usb.play(0x90, 60, 100); await b.go(20); b.usb.play(0xb0, number, 0); await b.go(350);
      same(`all-${name}-off from the PC`, (await state(b)).voices, 0);
    }
    b.usb.play(0xb0, 64, 64); await b.go(5); same('pedal from the PC', (await state(b)).pedal, 'down');
    b.usb.play(0xb0, 64, 63); await b.go(5); same('and up', (await state(b)).pedal, 'up');
    same('nothing is echoed back', midi(b), '');
    b.usb.play(0xb0, 64, 127); await b.go(5); await b.ask('p'); same('panic lets go of the pedal', (await state(b)).pedal, 'up');
    clean(b);
  },
  async midi2() {
    const b = await start();
    await select(b, 'piano'); await b.go(350); midi(b);
    await b.ask('x150', 60); await b.ask('k60 64 67', 500);
    same('piano: the hand keeps three released notes ringing', (await state(b)).voices, 3);
    await b.go(900);
    same('piano: they stop when the hand leaves', (await state(b)).voices, 0);
    same('piano: the pedal goes out over USB', midi(b), 'B0 64 127, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0, B0 64 0');
    await b.ask('x150', 60); await b.ask('s', 20);
    const s = midi(b); check('another sound lets go of the pedal', s.startsWith('B0 64 127, B0 64 0') && (await state(b)).pedal === 'up', s);
    clean(b);
  },
  async midi3() {
    const b = await start(), range = 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127';
    await select(b, 'theremin'); await b.ask('k60', 250); midi(b);
    await b.ask('x210', 1250);
    same('theremin: hand halfway raises the last note half an octave', midi(b), `${range}, E0 127 95, 90 60 100, 80 60 0`);
    midi(b); await b.ask('x210', 300); midi(b); b.key(24, true); await b.go(20); b.key(24, false); await b.go(20);
    same('theremin: the note goes on when its key is pressed once more', midi(b), ''); await b.go(900); midi(b);
    await b.ask('k65', 250);
    same('theremin: a key alone plays its own note', midi(b), `${range}, E0 0 64, 90 65 100, 80 65 0`);
    await select(b, 'prisoner'); b.key(24, true); await b.ask('x210', 300); midi(b); await b.ask('s', 100);
    same('prisoner: another sound ends the note and the bend, and there the hand is a pedal', midi(b), 'B0 64 127, 80 60 0, E0 0 64');
    await select(b, 'theremin'); await b.go(900); midi(b); await b.go(50);
    same('theremin: a key held since then does not start by itself', midi(b), ''); b.key(24, false);
    clean(b);
  },
  async midi4() {
    const b = await start(), range = 'B0 101 0, B0 100 0, B0 6 12, B0 101 127, B0 100 127';
    await select(b, 'prisoner'); midi(b);
    // Fingers never lift together. No note stops or starts, and the hand keeps all three.
    b.sensor.hand = 390; await b.go(300); for (const k of [24, 28, 31]) b.key(k, true); await b.go(300); midi(b);
    for (const k of [28, 24, 31]) { b.key(k, false); await b.go(23); } await b.go(300);
    same('prisoner: a chord lifted unevenly under a hand goes on whole', midi(b), '');
    b.sensor.hand = 0; await b.go(300); same('and ends with the hand', midi(b), '80 60 0, 80 64 0, 80 67 0');
    await b.ask('x210', 100); await b.ask('k60 64 67', 1200);
    same('prisoner: a chord bends together and the hand keeps it', midi(b), `${range}, E0 127 95, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0`);
    await b.ask('x365', 1250);
    same('prisoner: the far zone returns the chord to its exact notes', midi(b), `${range}, E0 0 64, 90 60 100, 90 64 100, 90 67 100, 80 60 0, 80 64 0, 80 67 0`);
    clean(b);
  },
  async hand() {
    // A real hand in front of the sensor, moving, with the theremin.
    const b = await start();
    await select(b, 'theremin'); midi(b);
    b.sensor.hand = 390; await b.go(120);
    for (let mm = 390; mm > 80; mm -= 10) { b.sensor.hand = mm; await b.go(17); }
    b.sensor.hand = 0; await b.go(250);
    const played = midi(b).split(', ').filter((m) => !m.startsWith('B0')), bends = played.filter((m) => m.startsWith('E0')).map((m) => { const [, low, high] = m.split(' ').map(Number); return low + 128 * high; });
    check('a hand coming closer glides upwards', bends.length > 12 && Math.max(...bends) > 14000, played.join(', '));
    check('and plays one note from start to end', played.filter((m) => m.startsWith('90')).length === 1 && played.at(-1).startsWith('80'), played.join(', '));
    const s = await state(b);
    check('sensor is healthy', s.sensor === 'ok' && s.errors === 0 && s.at === -1, s);
    clean(b);
  },
  async keys() {
    const b = await start();
    await b.ask('v0'); midi(b);
    for (let k = 0; k < 49; k++) { b.key(k, true); await b.go(3); b.key(k, false); await b.go(10); }
    await b.go(5);
    same('all 49 keys play their own note', midi(b), Array.from({ length: 49 }, (_, k) => `90 ${36 + k} 100, 80 ${36 + k} 0`).join(', '));
    await b.go(300);
    // Keys that do not share wires in a way that makes ghosts: one per row.
    const chord = [0, 7, 14, 21, 28, 35, 42]; for (const k of chord) b.key(k, true);
    await b.go(20); same('a chord of seven', (await state(b)).voices, 7);
    for (const k of chord) b.key(k, false); await b.go(20);
    midi(b); for (let k = 0; k < 49; k++) b.key(k, true); await b.go(20); for (let k = 0; k < 49; k++) b.key(k, false); await b.go(20);
    const all = midi(b).split(', '); same('all keys at once', `${all.length} ${new Set(all).size}`, '98 98');
    b.key(5, true); await b.go(0.24); b.key(5, false); await b.go(10); same('a spike shorter than the time between two scans is no key press', midi(b), '');
    for (let i = 0; i < 8; i++) { b.key(9, i % 2 === 0); await b.go(1.1); } b.key(9, true); await b.go(30);
    same('a bouncing contact is one key press', midi(b), '90 45 100'); b.key(9, false); await b.go(20);
    midi(b); b.key(30, true); await b.go(20); await select(b, 'theremin'); b.key(30, false); await b.go(1000);
    const s = await state(b); await b.go(92);
    same('a key held while the sound changes still ends', `${midi(b)} ${s.voices}`, '90 66 100, 80 66 0 0');
    const scans = (await state(b)).scans - s.scans;
    check('4000 scans a second', Math.abs(scans - 400) < 8, scans);
    same('counted right', `${s.presses} ${s.lost} ${s.missed}`, '107 0 0');
    clean(b);
  },
  async button() {
    const b = await start();
    await select(b, 'organ'); midi(b);
    await b.go(900); b.button = true; await b.go(60); b.key(48, true); await b.go(20); b.key(48, false); await b.go(20);
    same('a change of volume can be heard', (await state(b)).voices, 1);
    b.key(47, true); await b.go(20); b.key(47, false); await b.go(20); b.key(47, true); await b.go(20); b.key(47, false); await b.go(20);
    b.key(20, true); await b.go(20); b.key(20, false); await b.go(20); b.button = false; await b.go(60);
    let s = await state(b);
    same('button and top keys set the volume', `${s.volume} ${s.sound}`, '45 organ'); same('and only other keys play', midi(b), '90 56 100, 80 56 0');
    const sounds = [];
    for (let i = 0; i < 5; i++) { b.button = true; await b.go(60); b.button = false; await b.go(60); sounds.push((await state(b)).sound); }
    same('a tap goes to the next sound', sounds, ['piano', 'theremin', 'prisoner', 'pc', 'organ']);
    b.key(24, true); await b.go(20); b.button = true; await b.go(1100); b.button = false; await b.go(60);
    s = await state(b);
    same('holding it is panic', `${s.sound} ${s.voices}`, 'organ 0');
    check('and the PC hears it', midi(b).includes('B0 123 0, B0 120 0'));
    b.key(24, false); await b.go(1100); s = await state(b);
    same('volume and sound are saved', `${s.state} ${s.kept} ${s.saves}`, 'ok 45/organ 1');
    clean(b);
  },
  async settings1() {
    const b = await start();
    await select(b, 'prisoner'); await b.ask('v25'); await b.ask('m', 1100);
    let s = await state(b); same('saved', `${s.state} ${s.kept} ${s.saves} ${s.room}`, 'ok 25/prisoner 1 4095');
    b.usb.send('R\n'); await b.until(() => b.boots === 2, 200); await b.until(() => b.usb.ready, 1000); await b.go(20);
    s = await state(b); same('volume and sound survive a restart', `${s.volume} ${s.sound} ${s.reset} ${s.state}`, '25 prisoner power-on ok');
    await b.ask('v5'); await b.ask('s', 1100);
    same('changes from the console are not saved', (await state(b)).saves, 1);
    check('only the settings area was written', b.flashLog.every(([, at]) => at >= 0x3f0000 && at < 0x400000), b.flashLog);
    clean(b);
  },
  async settings2() {
    const b = await start();
    await select(b, 'piano'); await b.ask('v15'); await b.ask('h1'); await b.ask('k48 55 60 64', 250); await b.ask('m', 1100);
    let s = await state(b); same('a save waits while the piano rings', `${s.state} ${s.saves} ${s.voices}`, 'waiting 0 4');
    await b.ask('h0', 700); s = await state(b);
    same('and is done once it is quiet', `${s.state} ${s.kept} ${s.saves} ${s.missed}`, 'ok 15/piano 1 0');
    // Twice more, the second time with a note that the audio core learns of only after the save is due.
    let from, wait;
    const again = async (volume) => { await b.ask(`v${volume}`); from = b.micros; b.usb.send('m\n'); };
    await again(16); await b.until(() => b.flashLog.length === 2); wait = b.flashLog[1][3] - from;
    await again(17); await b.go((wait - 700) / 1000); b.usb.play(0x90, 60, 100); await b.go(20); b.usb.play(0x80, 60, 0); await b.go(700);
    s = await state(b); same('and later ones too, even as a note begins', `${s.state} ${s.kept} ${s.saves} ${s.missed}`, 'ok 17/piano 3 0');
    b.wornOut = true; await b.ask('v18'); await b.ask('m', 1200); s = await state(b);
    same('worn-out flash is tried three times', `${s.state} ${s.kept} ${b.flashLog.length}`, 'failed 17/piano 6');
    clean(b);
  },
  async hang1() {
    const b = await start();
    await b.ask('v0'); await select(b, 'theremin'); await b.ask('m', 1100);
    b.usb.text = ''; b.usb.send('W\n'); await b.go(5); same('says so first', b.usb.text, 'hanging core 0\n');
    await b.go(400); same('waits half a second', b.boots, 1);
    await b.until(() => b.boots === 2, 300); await b.until(() => b.usb.ready, 1000); await b.go(20);
    const s = await state(b); same('recovers from a main-loop hang, and is not silent', `${s.reset} ${s.volume} ${s.sound} ${s.missed}`, 'main-loop-stall 10 theremin 0');
    clean(b);
  },
  async hang2() {
    const b = await start();
    await select(b, 'piano'); await b.ask('h1'); await b.ask('k48 55', 100); b.usb.send('A\n'); await b.until(() => b.boots === 2, 900); await b.until(() => b.usb.ready, 1000); await b.go(20);
    const s = await state(b); same('recovers from an audio hang during a chord', `${s.reset} ${s.sound} ${s.missed}`, 'audio-core-stall piano 0');
    b.usb.send('W\n'); await b.until(() => b.boots === 3, 700); await b.until(() => b.usb.ready, 1000); await b.go(20);
    same('and knows the next reason from this one', (await state(b)).reset, 'main-loop-stall');
    b.problems = b.problems.filter((p) => !/late/.test(p)); b.underruns = 0;
    clean(b);
  },
  async sensor() {
    const b = await start();
    const worst = async (name, test) => { await b.ask('r', 5); await test(); const s = await state(b); check(`${name}: nothing else suffers`, s.missed === 0 && s.lost === 0 && s.loopMax < 700, s); return s; };
    let s = await worst('unplugged', async () => { b.sensor.plugged = false; await b.go(150); });
    check('is noticed', s.sensor === 'missing' && s.errors > 0, s);
    b.sensor.plugged = true; check('and works again once plugged in', await b.until(() => false, 700) || (await state(b)).sensor === 'ok', await state(b));
    await worst('wires stuck', async () => { b.sensor.jammed = true; await b.go(250); });
    b.sensor.jammed = false; await b.go(700); same('works again', (await state(b)).sensor, 'ok');
    // Cut off in the middle of a byte it holds the data wire, until it has been clocked to the end of it.
    b.sensor.holding = 9; await b.go(900); same('works again after being cut off', `${(await state(b)).sensor} ${b.sensor.holding}`, 'ok 0');
    b.sensor.hand = 200; await b.go(150); s = await state(b); check('sees a hand', Math.abs(s.at - 200) < 3, s);
    s = await worst('gone quiet', async () => { b.sensor.quiet = true; await b.go(400); }); same('and the hand is gone too', s.at, -1);
    b.sensor.quiet = false; await b.go(700); same('works again', (await state(b)).sensor, 'ok');
    clean(b);
  },
  async noSensor() {
    const b = new Board({ bootrom, uf2: [uf2] }); b.record = false; b.sensor.plugged = false;
    await b.until(() => b.usb.ready, 1500); await b.go(200);
    const s = await state(b); same('plays without sensor and without recordings', `${s.sensor} ${s.bank} ${s.sound} ${s.missed}`, 'missing missing organ 0');
    await b.ask('s'); same('and skips the piano', (await state(b)).sound, 'theremin');
    clean(b);
    const small = new Board({ bootrom, uf2: [uf2] }); small.record = false; small.chipSize = 21;
    await small.until(() => small.usb.ready, 1500); await small.go(20); await small.ask('v33'); await small.ask('m', 1100);
    const t = await state(small); same('a chip of 2 MB has no room for settings, and is left alone', `${t.flash} ${t.state} ${small.flashLog.length}`, '2048 off 0');
    clean(small);
  },
  async badBank() {
    const bank = makeBank(); bank[5000] ^= 1;
    const b = new Board({ bootrom, uf2: [uf2], bank }); b.record = false;
    b.flash.fill(0x5a, 0x3f0000, 0x400000); // rubbish where the settings belong takes a while to erase
    await b.go(300); b.key(24, true); await b.go(10); b.key(24, false);
    await b.until(() => b.usb.ready, 1500); await b.go(20);
    let s = await state(b); same('a damaged bank is not played', `${s.bank} ${s.sound}`, 'missing organ');
    same('keys are read even while the flash is being erased', s.presses, 1);
    await b.ask('v33'); await b.ask('m', 1100); s = await state(b);
    same('and then settings can be saved', `${s.state} ${s.kept} ${s.room}`, 'ok 33/organ 4095');
    clean(b);
  },
  async sound() {
    // A held note is a smooth line. Blocks that are mixed up, late or overwritten while they play are not.
    const b = await start(), smooth = async (name) => {
      b.audio = []; b.record = true; await b.go(150); b.record = false;
      const a = b.audio, bends = a.slice(2).map((x, i) => Math.abs(x - 2 * a[i + 1] + a[i])), peak = Math.max(...a);
      check(name, peak > 1000 && Math.max(...bends) < peak / 50, [peak, Math.max(...bends)]);
    };
    await select(b, 'theremin'); await b.go(900); b.key(24, true); await b.go(300);
    await smooth('a held note is smooth');
    same('and in time', (await state(b)).missed, 0);
    b.key(24, false); await select(b, 'prisoner'); await b.go(900); b.sensor.hand = 210; await b.go(200);
    b.key(12, true); await b.go(300); b.key(12, false); await b.go(100);
    b.audio = []; b.record = true; b.key(24, true); await b.go(150); b.record = false;
    const halfway = [0, 1, 2, 3, 4, 5, 6].map((i) => level(b.audio.slice(i * 960, i * 960 + 960), 60)); // the hand adds 6 to both notes
    check('prisoner: a new note slides from the one the hand keeps', Math.max(...halfway) > 400, halfway.map(Math.round));
    b.stall = 1.5; await b.go(20);
    same('a late block is counted', (await state(b)).missed, 1);
    await smooth('and the sound finds back into step'); b.underruns = 0;
    clean(b);
  },
  // Core 1 starts each block as late as it dares. The most that notes can suddenly ask for must still fit.
  async crowd() {
    const b = await start();
    const notes = (on, from, count) => { for (let i = 0; i < count; i++) b.usb.play(on ? 0x90 : 0x80, from + i, 100); };
    const step = async (name, act) => {
      await b.ask('r', 4); act(); await b.go(60);
      const s = await state(b); check(`${name}: ${s.spare} us to spare`, s.missed === 0 && s.spare > 80, s);
    };
    await step('32 piano notes', () => notes(true, 36, 32)); await step('32 more in their place', () => notes(true, 68, 32));
    await select(b, 'theremin'); await step('then theremin', () => notes(true, 36, 32)); notes(false, 36, 32); await b.go(10);
    await select(b, 'prisoner'); await step('prisoner while those fade', () => notes(true, 50, 32)); await step('32 more', () => notes(true, 82, 32));
    await step('all of them end', () => b.usb.play(0xb0, 123, 0)); await b.go(4000);
    await step('the room wakes up', () => notes(true, 50, 16));
    await step('on and off', () => { for (let i = 0; i < 4; i++) { notes(true, 70, 16); notes(false, 70, 16); } });
    clean(b);
  },
  async pc1() {
    const b = await start(), u = b.usb;
    const wave = (hz, level) => (n) => { const x = Math.round(level * Math.sin(2 * Math.PI * hz * n / 48000)); return [x, x]; };
    const listen = async (ms) => { b.audio = []; b.record = true; await b.go(ms); b.record = false; return b.audio; };
    await select(b, 'pc'); await b.go(900); midi(b);
    await b.ask('k60 64', 60); let s = await state(b); await b.go(300);
    same('keys play the PC and not the synth', `${midi(b)} ${s.voices} ${s.speaker}`, '90 60 100, 90 64 100, 80 60 0, 80 64 0 0 closed');
    u.play(0x90, 60, 100); await b.go(20); same('and notes from the PC are not played', (await state(b)).voices, 0); u.play(0x80, 60, 0);
    await b.ask('x150', 60); await b.go(1300); same('the hand is its pedal', midi(b), 'B0 64 127, B0 64 0');
    check('the PC opens the speaker', await answer(b, u.play_sound(wave(1000, 16000)))); await b.ask('v50'); await b.go(300);
    let audio = await listen(200);
    const bends = audio.slice(2).map((x, i) => Math.abs(x - 2 * audio[i + 1] + audio[i])), peak = Math.max(...audio);
    check('its sound comes out whole, at half the level for volume 50', Math.abs(peak - 8000) < 150 && Math.max(...bends) < 0.0172 * peak + 4, [peak, Math.max(...bends)]);
    s = await state(b); check(`and in time: ${s.delay} us after it arrives, ${s.max}% of core 1`, s.speaker === 'playing' && s.delay < 2600 && !s.gaps && !s.missed && s.max < 40, s);
    // Left and right are mixed.
    u.sound.wave = (n) => { const x = wave(500, 16000)(n)[0]; return [x, -x]; }; await b.go(30); audio = await listen(20);
    check('left and right are mixed into one', Math.max(...audio.map(Math.abs)) < 40, Math.max(...audio.map(Math.abs)));
    // Everything at once: flash writes, floods, the console, volume and the chime.
    u.sound.wave = wave(1000, 16000); await b.ask('r'); await b.ask('m', 20);
    for (let i = 0; i < 300; i++) u.play(0x90, i & 127, 0);
    for (let i = 0; i < 6; i++) await b.ask('i', 5); await b.ask('l', 1300); await b.go(300); s = await state(b);
    same('saving, floods and the load test do not disturb it', `${s.gaps} ${s.missed} ${s.missing} ${u.lostSound} ${s.kept}`, '0 0 0 0 50/pc');
    const packets = s.packets; await b.go(200 - 8); s = await state(b); check('no packet is lost', Math.abs(s.packets - packets - 200) <= 1, s.packets - packets);
    // Another sound: silence, though the PC goes on.
    await select(b, 'piano'); await b.go(1500); audio = await listen(20);
    check('in other modes the PC is not heard', Math.max(...audio.map(Math.abs)) < 20 && (await state(b)).speaker === 'open', Math.max(...audio.map(Math.abs)));
    await select(b, 'pc'); await b.go(900); check('and heard again', Math.max(...(await listen(20))) > 7000);
    // The program closes, opens again, the PC sleeps, the bus is reset.
    await answer(b, u.stop_sound()); await b.go(50); s = await state(b); same('a program that ends is no fault', `${s.speaker} ${s.gaps}`, 'closed 0');
    await answer(b, u.play_sound(wave(1000, 16000))); await b.go(100); check('the next one plays', Math.max(...(await listen(20))) > 7000);
    const resets = u.resets; b.rp.usbCtrl.resetDevice(); await b.until(() => u.resets > resets); await b.until(() => u.ready); await b.go(20);
    same('a bus reset closes it', (await state(b)).speaker, 'closed');
    await answer(b, u.play_sound(wave(1000, 16000))); await b.go(100); check('and it plays after that', Math.max(...(await listen(20))) > 7000 && (await state(b)).gaps === 0);
    // The last packet of a stream may come just as the stream is closed. The PC falling asleep must still be noticed.
    await answer(b, u.stop_sound()); u.usb.indicateBufferReady(4, true); await select(b, 'organ'); await b.go(500);
    u.play(0x90, 60, 100); await b.go(50); const before = (await state(b)).voices;
    u.sleep(true); await b.go(1000); u.sleep(false); await b.go(5); same('its notes end when it falls asleep', `${before > 0} ${(await state(b)).voices}`, 'true 0');
    clean(b);
  },
  async pc2() {
    // Clocks that disagree, packets that wander within their millisecond, and one that is a whole one late.
    const b = await start(), u = b.usb;
    await select(b, 'pc'); u.frameUs = 1000 / 1.0003;
    let late = 0; const jitter = (n) => 30 + (n * 7919 % 200) + late;
    await answer(b, u.play_sound((n) => { const x = Math.round(16000 * Math.sin(2 * Math.PI * 440 * n / 48000)); return [x, x]; }, { lateUs: jitter }));
    await b.go(6000); let s = await state(b);
    check(`a clock 300 millionths fast is followed (${s.clock}), ${s.delay} us`, s.gaps === 0 && s.clock > 100 && s.clock < 450 && s.delay < 3000 && !s.missed, s);
    // A PC that skips a packet, and one that pauses for 5 ms.
    await b.ask('r'); const sound = u.sound, skip = async (ms) => { sound.lateUs = () => 1e9; await b.go(ms); sound.lateUs = jitter; };
    await skip(5); await b.go(300); s = await state(b);
    check('sound that the PC did not send is counted', s.missing >= 4 && s.missing <= 6 && s.gaps === 1, s);
    await answer(b, u.stop_sound()); await b.go(20); await answer(b, u.play_sound(sound.wave, { lateUs: jitter })); await b.go(400); s = await state(b);
    check(`and a new stream starts with a short queue again, ${s.delay} us`, s.delay < 3000 && s.gaps === 1, s);
    late = 700; await b.go(3); late = 0; await b.go(500); s = await state(b);
    check('a late packet is not noticed', s.gaps === 1 && u.lostSound === 0, s);
    b.audio = []; b.record = true; await b.go(300); b.record = false;
    const a = b.audio, bends = a.slice(2).map((x, i) => Math.abs(x - 2 * a[i + 1] + a[i])), peak = Math.max(...a);
    check('and the tone stays smooth', peak > 7000 && Math.max(...bends) < peak * 0.0034 + 4, [peak, Math.max(...bends)]);
    clean(b);
  },
  async pc3() {
    // How long from the key to the sound, with a PC that needs exactly 10 ms to answer.
    const b = await start(), u = b.usb, times = [];
    await select(b, 'pc'); let from = Infinity, sounding = false;
    await answer(b, u.play_sound((n, now) => {
      const on = u.midi.some((m) => m[1] === 0x90); if (on && !sounding) from = now + 10_000; sounding = on;
      const x = sounding && now >= from ? (n >> 3 & 1 ? 20000 : -20000) : 0; return [x, x];
    }));
    await b.go(1500);
    for (let i = 0; i < 12; i++) {
      u.midi = []; await b.go(250 + i * 0.77);
      b.audio = []; b.record = true; const at = b.micros; b.key(24, true); await b.go(40); b.record = false; b.key(24, false);
      const heard = b.audio.findIndex((x) => Math.abs(x) > 1000); times.push(heard / 48);
      if (i === 11) { const s = await state(b); check(`it measures that itself: ${s.answer} us, really ${Math.round(heard / 0.048)}`, Math.abs(s.answer - heard / 0.048) < 1000 && s.answerMax < 18000, s); }
      await b.go(20); u.midi = [];
    }
    const mean = times.reduce((a, x) => a + x) / 12; console.log(`      key to sound: ${mean.toFixed(1)} ms on average, ${Math.max(...times).toFixed(1)} at most, 10 of them the PC's`);
    check('a key is heard soon', mean < 16 && Math.max(...times) < 18 && Math.min(...times) > 10, times);
    clean(b);
  },
  async pc4() {
    // What a PC, a player and bad luck can do to that mode.
    let b = await start(), u = b.usb;
    const tone = (level) => (n) => { const x = Math.round(level * Math.sin(2 * Math.PI * 1000 * n / 48000)); return [x, x]; };
    const loudest = async (ms) => { b.audio = []; b.record = true; await b.go(ms); b.record = false; return b.audio.reduce((p, x) => Math.max(p, Math.abs(x)), 0); };
    // Notes held while the sound changes, either way.
    await select(b, 'organ'); midi(b); b.key(3, true); await b.go(20); await select(b, 'pc'); await b.go(20); b.key(3, false); await b.go(700); let s = await state(b);
    same('a note begun before the switch ends, here and on the PC', `${midi(b)} ${s.voices}`, '90 39 100, 80 39 0 0');
    b.key(3, true); await b.go(20); await select(b, 'theremin'); await b.go(20); b.key(3, false); await b.go(700); s = await state(b);
    same('and so does one begun in it', `${midi(b)} ${s.voices}`, '90 39 100, 80 39 0 0');
    // A key pressed while nobody listens must not be measured later. Three packets are too few to be played.
    await select(b, 'pc'); b.key(3, true); await b.go(10); b.key(3, false); await b.go(1050);
    await answer(b, u.play_sound(tone(16000))); await b.go(3); await answer(b, u.stop_sound()); await b.go(20);
    await answer(b, u.play_sound(() => [0, 0])); const old = await loudest(40); s = await state(b);
    same('a stream too short to be played leaves nothing behind', `${old} ${s.answer} ${s.gaps}`, '0 0 0');
    // Its first block takes longer than the one before, and may bring new notes and wake the room too.
    await answer(b, u.stop_sound()); await b.go(20); await b.ask('r'); await answer(b, u.play_sound(() => [0, 0])); await b.go(3); u.send('l\n'); await b.go(15); s = await state(b);
    check(`it starts in time along with new notes: ${s.spare} us to spare`, !s.missed && s.spare > 60 && s.voices > 8, s);
    // The program echoes the hand's pedal and is gone before the hand is.
    u.play(0xb0, 64, 127); await b.go(5); same('an echo of the pedal holds nothing', (await state(b)).pedal, 'up');
    u.sound = null; u.sleep(true); await b.go(150); u.sleep(false); u.sound = { wave: tone(32767), lateUs: () => 40, next: 0 }; await b.go(50); s = await state(b);
    same('a PC that sleeps is not one that is late', `${s.missing} ${s.gaps}`, '0 0');
    // As loud as it goes, with 32 voices and the chime starting on top.
    await b.ask('v100'); await b.ask('r'); u.send('l\ns\ns\ns\ns\ns\n'); const most = await loudest(80); s = await state(b);
    check(`nothing is louder than the limit, nothing is late: ${most}, ${s.spare} us to spare`, most > 20000 && most <= 23000 && s.sound === 'pc' && !s.missed && s.spare > 60 && !s.gaps, s);
    // The PC sets the device up again in the middle of it.
    u.sound = null; await answer(b, u.control(0, 9, 1, 0, 0)); await b.go(20); s = await state(b); same('a new set-up closes the speaker', `${s.speaker} ${s.gaps}`, 'closed 0');
    await answer(b, u.play_sound(tone(16000))); await b.go(50); check('and it plays again', (await loudest(20)) > 7000);
    // The main loop hangs in the middle of it.
    await b.ask('p', 5); await b.ask('m', 1100); const boots = b.boots; u.send('W\n');
    await b.go(30); const rest = await loudest(20); check('a hang ends the sound of the PC', rest < 2000, rest); await b.until(() => b.boots > boots, 1500); u = b.usb; await b.until(() => u.ready); await b.go(20);
    await answer(b, u.play_sound(tone(16000))); await b.go(50); s = await state(b);
    check('and then the mode comes back and plays', s.reset === 'main-loop-stall' && s.sound === 'pc' && s.speaker === 'playing' && (await loudest(20)) > 7000, s);
    clean(b);
  },
  async load() {
    const b = await start(); b.nap = 0;
    for (const sound of ['organ', 'piano', 'theremin', 'prisoner']) {
      await select(b, sound); await b.go(120); await b.ask('r', 5); await b.ask('l', 90);
      const s = await state(b); console.log(`      ${sound}: ${s.voices} voices take ${s.max}% of core 1, longest main loop ${s.loopMax} us`);
      check(`${sound}: 32 voices in time`, s.missed === 0 && s.voices === 32 && s.max < 75, s);
      await b.ask('p', 60);
    }
    const [zero, one] = b.lowestStack, spare = one - 0x20000000 - b.cores[1].guardEnd;
    console.log(`      stack: core 0 ${0x20042000 - zero} bytes, core 1 has ${spare} to spare`);
    check('both stacks have room', 0x20042000 - zero < 16_384 && spare > 500);
    clean(b);
  },
};

if (wanted.length === 1) {
  try { await parts[wanted[0]](); } catch (e) { check(e.message, false); }
  process.exit(failed ? 1 : 0);
}
const names = wanted.length ? wanted : Object.keys(parts), begin = Date.now();
let bad = 0;
await Promise.all(Array.from({ length: Math.max(1, availableParallelism()) }, async () => {
  for (let name; (name = names.shift()); ) await new Promise((done) => {
    let out = '';
    const child = spawn(process.execPath, [fileURLToPath(import.meta.url), bootrom, uf2, name]);
    child.stdout.on('data', (d) => (out += d)); child.stderr.on('data', (d) => (out += d));
    child.on('close', (code) => { if (code) bad++; console.log(`--- ${name}\n${out.trimEnd()}`); done(); });
  });
}));
console.log(bad ? `${bad} parts FAILED` : 'all parts passed', `in ${((Date.now() - begin) / 1000).toFixed(0)} s`);
process.exit(bad ? 1 : 0);
