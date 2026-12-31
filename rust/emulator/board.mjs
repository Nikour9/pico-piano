// The instrument on an emulated board: rp2040js, extended with what this firmware needs.
// Two cores, the flash chip's own commands, the DMA checksum unit, exact I2S pacing, a keybed,
// a VL53L0X, and a USB host that speaks serial and MIDI and plays sound.
import fs from 'node:fs';
import { RP2040 } from './node_modules/rp2040js/dist/esm/rp2040.js';
import { RPPPB } from './node_modules/rp2040js/dist/esm/peripherals/ppb.js';
import { BasePeripheral } from './node_modules/rp2040js/dist/esm/peripherals/peripheral.js';
import { RPPIO } from './node_modules/rp2040js/dist/esm/peripherals/pio.js';
import { RPSIO } from './node_modules/rp2040js/dist/esm/sio.js';
import { FastCore } from './cpu.mjs';

export const FLASH_BYTES = 4 << 20;
const ROWS = [21, 20, 1, 2, 0, 4, 3, 5, 6];
const LOW = [22, 16, 17, 15, 14, 12], HIGH = [7, 8, 9, 10, 11, 12];
const LOAD_ADDRESS = 0x20041f00;
const SDA = 18, SCL = 19, BCLK = 26, LRCLK = 27, DIN = 28;
const SIO = 5, I2C = 3, PIO0 = 6; // what a pin is used for
// Which bit of the reset controller holds which peripheral.
const HOLDS = new Map(Object.entries({
  0x4004c: 0, 0x40030: 1, 0x50000: 2, 0x40044: 3, 0x40048: 4, 0x40014: 5, 0x40018: 6, 0x4001c: 8, 0x40020: 9, 0x50200: 10, 0x50300: 11, 0x40028: 12, 0x4002c: 13,
  0x40050: 14, 0x4005c: 15, 0x4003c: 16, 0x40040: 17, 0x40004: 18, 0x40000: 19, 0x4006c: 20, 0x40054: 21, 0x40034: 22, 0x40038: 23, 0x50110: 24,
}).map(([base, bit]) => [Number(base), bit]));

export function loadUf2(file, flash) {
  const d = fs.readFileSync(file);
  for (let at = 0; at < d.length; at += 512) {
    const family = d.readUInt32LE(at + 28), address = d.readUInt32LE(at + 12), size = d.readUInt32LE(at + 16);
    if (d.readUInt32LE(at) !== 0x0a324655 || family !== 0xe48bff56) continue; // e.g. the RP2350 errata block
    const offset = address - 0x10000000;
    // Like the boot ROM: each touched 4 KB sector is erased first.
    flash.set(d.subarray(at + 32, at + 32 + size), offset);
  }
}

const crcTable = new Uint32Array(256).map((_, n) => {
  for (let k = 0; k < 8; k++) n = n & 1 ? (n >>> 1) ^ 0xedb88320 : n >>> 1;
  return n >>> 0;
});
export function crc32(bytes) {
  let c = ~0;
  for (const b of bytes) c = crcTable[(c ^ b) & 255] ^ (c >>> 8);
  return ~c >>> 0;
}

// Keeps written values and answers with them.
class Registers extends BasePeripheral {
  constructor(rp, name) { super(rp, name); this.regs = new Map(); }
  readUint32(offset) { return this.regs.get(offset) ?? 0; }
  writeUint32(offset, value) { this.regs.set(offset, value >>> 0); }
}

class FlashChip extends BasePeripheral {
  constructor(rp, board) {
    super(rp, 'SSI');
    this.board = board; this.regs = new Map(); this.rx = []; this.index = 0; this.command = 0;
  }
  readUint32(offset) {
    if (offset === 0x28) return 0x06 | (this.rx.length ? 8 : 0);
    if (offset === 0x20) return 0;
    if (offset === 0x24) return this.rx.length;
    if (offset >= 0x60 && offset < 0xf0) return this.rx.shift() ?? 0;
    return this.regs.get(offset) ?? 0;
  }
  writeUint32(offset, value) {
    if (offset >= 0x60 && offset < 0xf0) {
      const selected = ((this.board.ioQspi.regs.get(0x0c) ?? 0) >> 8 & 3) === 2;
      if (!selected) { this.index = 0; this.rx.push(2); return; } // stage 2 asks for the status: quad is on
      if (this.index === 0) this.command = value;
      const id = [0, 0xa1, 0x40, this.board.chipSize], serial = [0, 0, 0, 0, 0, 0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4];
      this.rx.push((this.command === 0x9f ? id : this.command === 0x4b ? serial : [])[this.index++] ?? 0);
      return;
    }
    if (offset === 0x08) { this.rx = []; this.index = 0; }
    if (offset === 0xf4 && value >>> 24 === 0xa0) this.board.xipOff = false;
    this.regs.set(offset, value >>> 0);
  }
  deselect() { this.index = 0; }
}

// A sensor with registers, as in tests of the driver, on a wire with real timing.
class Sensor {
  constructor(board) {
    this.board = board; this.regs = Array.from({ length: 8 }, () => new Uint8Array(256));
    this.page = 0; this.power = true; this.jammed = false; this.quiet = false;
    this.holding = 0; // clock pulses until it lets go of the data wire, if it was cut off in the middle of a byte
    this.mm = 8190; this.status = 6; this.signal = 40; this.measuring = false; this.next = 0; this.pointer = 0; this.first = true;
  }
  // Pulling the plug also cuts its power, so it forgets everything.
  get plugged() { return this.power; }
  set plugged(on) { this.power = on; this.page = 0; this.measuring = false; for (const page of this.regs) page.fill(0); }
  set hand(mm) { if (mm > 0) { this.mm = mm; this.status = 11; } else { this.mm = 8190; this.status = 6; } }
  put(reg, v) {
    if (reg === 0xff) { this.page = v & 7; return; }
    this.regs[this.page][reg] = v;
    const now = this.board.micros;
    if (this.page === 0 && reg === 0) { this.measuring = v === 2; if (v & 1) this.regs[0][0x13] = 7; this.next = now + 16800; }
    if (this.page === 0 && reg === 0x0b) this.regs[0][0x13] = 0;
    if (this.page === 0 && reg === 0xbf && v === 0) this.measuring = false;
    if (this.page === 7 && reg === 0x83) this.regs[7][0x83] = 1;
  }
  get(reg) {
    const r = this.regs[0], now = this.board.micros;
    r[0xc0] = 0xee; this.regs[7][0x92] = 0x85;
    if (this.page === 0 && reg >= 0xb0 && reg < 0xb6) return 0xff;
    if (this.measuring && !this.quiet && now >= this.next) {
      this.next = now + 16800; r[0x13] = 4; r[0x14] = this.status << 3;
      r[0x1a] = this.signal >> 8; r[0x1b] = this.signal; r[0x1e] = this.mm >> 8; r[0x1f] = this.mm;
    }
    return this.regs[this.page][reg];
  }
  attach(i2c, clock) {
    this.log = [];
    const { gpio } = this.board.rp, wires = [gpio[SDA], gpio[SCL]];
    const us = (cycles) => cycles * 1e6 / this.board.rp.clkSys, low = () => us(i2c.sclLowPeriod + 1), high = () => us(i2c.sclHighPeriod + i2c.spikelen + 7);
    const later = (fn) => { if (this.jammed || this.holding) return; const life = i2c.life; clock.createAlarm(() => { if (i2c.life === life) { fn(); this.board.rouse(); } }).schedule(9000 * (low() + high())); };
    i2c.onStart = () => i2c.completeStart();
    i2c.onConnect = (address, mode) => {
      if (low() < 1.3 || high() < 0.6) this.board.problem(`I2C clock is too fast for the sensor: ${low().toFixed(1)} us low, ${high().toFixed(1)} us high`);
      if (!wires.every((w) => w.pullupEnabled)) this.board.problem('I2C wires without pull-ups');
      const connected = wires.every((w) => w.functionSelect === I2C && w.inputEnable && !w.outputDisable);
      later(() => { this.first = mode === 0; i2c.completeConnect(connected && this.plugged && address === 0x29); });
    };
    i2c.onWriteByte = (v) => later(() => {
      if (this.first) { this.pointer = v; this.first = false; } else { this.log.push([this.pointer, v]); this.put(this.pointer++ & 255, v); }
      i2c.completeWrite(this.plugged);
    });
    i2c.onReadByte = () => later(() => i2c.completeRead(this.plugged ? this.get(this.pointer++ & 255) : 255));
    i2c.onStop = () => i2c.completeStop();
  }
}

// The PC's end of the cable. As strict as a real one: a packet counts only if it was armed, and its
// number (0, 1, 0, 1...) is the expected one. Otherwise it is lost, and reported as a problem.
const FULL = 1 << 15, NUMBER = 1 << 13, STALL = 1 << 11, ARMED = 1 << 10, LENGTH = 0x3ff;
const CONSOLE = 2, MIDI = 3, SPEAKER = 4, SPEAKER_INTERFACE = 5;
class UsbHost {
  constructor(board, usb) {
    Object.assign(this, { board, usb, text: '', midi: [], strings: {}, ready: false, resets: 0, listening: true, plugged: true });
    this.frameUs = 1000; this.sound = null; this.turn = 1; this.lostSound = 0; // the turn is wherever an earlier program left it
    this.frameAt = 0; this.frame();
    this.forget();
    usb.onUSBEnabled = () => {};
    usb.onResetReceived = () => { this.resets++; this.forget(); this.enumerate(); };
    // The device appears when it switches its pull-up on.
    const write = usb.handleSieCtrlWrite.bind(usb);
    usb.handleSieCtrlWrite = (v) => { const was = usb.sieCtrl; write(v); if (v & 1 << 16 && !(was & 1 << 16)) usb.resetDevice(); };
    usb.DPRAMUpdated = (offset, value) => {
      if (offset < 0x80 || offset >= 0x100 || !(value & (ARMED | STALL))) return;
      if ((offset - 0x80) >> 3 === SPEAKER) return; // served by the clock
      if (value & 1 << 26) board.problem('double buffering is not emulated');
      const ep = (offset - 0x80) >> 3, phase = board.micros - this.frameAt;
      if ((ep === CONSOLE || ep === MIDI) && !(offset & 4) && value & ARMED && phase > 805 && phase < 995)
        board.problem(`USB: endpoint ${ep} filled ${phase.toFixed(0)} us into the frame (chip fault E15)`);
      board.after(10, () => this.serve((offset - 0x80) >> 3, !!(offset & 4)));
    };
  }
  // The PC marks every millisecond. The marks can also interrupt the processor.
  frame() {
    const usb = this.usb, read = usb.readUint32.bind(usb), MARK = 1 << 17;
    usb.readUint32 = (o) => { if (o === 0x48) { usb.intRaw &= ~MARK; usb.checkInterrupts(); } return read(o); };
    const next = () => { this.frameAt = this.board.micros; usb.sofFrameNumber++; usb.intRaw |= MARK; usb.checkInterrupts(); this.sendSound(); this.board.after(this.frameUs, next); };
    this.board.after(700, next);
  }
  // Plays `wave`, a function from the sample's number to [left, right], and from then on nothing waits: a packet
  // that finds no room is lost. `lateUs` is how far into its millisecond a packet comes.
  async play_sound(wave, { lateUs = () => 40 } = {}) {
    const ok = await this.control(1, 11, 1, SPEAKER_INTERFACE, 0);
    this.sound = ok && { wave, lateUs, next: 0 };
    return ok;
  }
  stop_sound() { this.sound = null; return this.control(1, 11, 0, SPEAKER_INTERFACE, 0); }
  sendSound() {
    const s = this.sound; if (!s) return;
    this.board.after(s.lateUs(s.next), () => {
      if (this.sound !== s) return;
      const data = new DataView(new ArrayBuffer(192));
      for (let i = 0; i < 48; i++) { const [l, r] = s.wave(s.next++, this.board.micros); data.setInt16(i * 4, l, true); data.setInt16(i * 4 + 2, r, true); }
      const controlAt = 8 * SPEAKER + 4, at = 0x80 + controlAt + 2 * this.turn;
      const endpoint = this.memory.getUint32(controlAt, true), half = this.memory.getUint16(at, true);
      if (endpoint >>> 26 !== 0b111001) this.board.problem(`USB: speaker set up wrongly, ${endpoint.toString(16)}`);
      if (!(half & ARMED)) { this.lostSound++; return; }
      if ((half & LENGTH) < 192 || half & FULL || half & NUMBER) this.board.problem(`USB: speaker buffer armed wrongly, ${half.toString(16)}`);
      if ((this.memory.getUint16(0x82 + controlAt, true) >> 11 & 3) !== 1) this.board.problem('USB: the second buffer is somewhere else');
      this.board.rp.usbDPRAM.set(new Uint8Array(data.buffer), (endpoint & 0xffc0) + 256 * this.turn);
      this.memory.setUint16(at, half & ~(ARMED | LENGTH) | FULL | 192, true);
      this.turn ^= 1;
      this.usb.indicateBufferReady(SPEAKER, true); this.board.rouse();
    });
  }
  forget() { this.ready = false; this.sound = null; this.jobs = []; this.job = null; this.number = { in: Array(16).fill(0), out: Array(16).fill(0) }; this.queue = { [CONSOLE]: [], [MIDI]: [] }; }
  get memory() { return this.board.rp.usbDPRAMView; }
  bufferOf(ep, out) { return ep ? this.memory.getUint32(8 * ep + (out ? 4 : 0), true) & 0xffc0 : 0x100; }
  done(ep, out, at, control) {
    this.memory.setUint32(at, control, true);
    this.usb.indicateBufferReady(ep, out); this.board.rouse();
  }
  serve(ep, out) {
    if (!this.plugged) return;
    const at = 0x80 + ep * 8 + (out ? 4 : 0), control = this.memory.getUint32(at, true), number = control >> 13 & 1;
    const job = this.job, bytes = this.board.rp.usbDPRAM, buffer = this.bufferOf(ep, out);
    if (ep === 0 && job && control & STALL && this.usb.epStallArm & (out ? 2 : 1) && job.stage === (out ? 'out' : 'in')) { this.finish(null); return; }
    if (!(control & ARMED)) return;
    if (out) {
      const queue = this.queue[ep];
      const data = ep ? queue?.length && queue.splice(0, 64) : job?.stage === 'out' && job.toSend.splice(0, 64);
      if (!data) return;
      const expected = number === this.number.out[ep];
      this.number.out[ep] ^= 1;
      if (!expected) { this.board.problem(`USB: packet to endpoint ${ep} lost, wrong number`); this.board.after(10, () => this.serve(ep, out)); return; }
      if (data.length > (control & LENGTH)) this.board.problem(`USB: endpoint ${ep} armed for only ${control & LENGTH} bytes`);
      bytes.set(data, buffer);
      this.done(ep, out, at, (control & ~(ARMED | LENGTH)) | FULL | data.length);
      if (ep === 0) { if (job.status) this.finish(job.got); else if (!job.toSend.length) this.status('in'); }
    } else {
      if (ep ? !this.listening : job?.stage !== 'in') return;
      if (!(control & FULL)) this.board.problem(`USB: endpoint ${ep} sent a packet it had not filled`);
      const data = [...bytes.slice(buffer, buffer + (control & LENGTH))], expected = number === this.number.in[ep];
      this.number.in[ep] ^= expected ? 1 : 0;
      this.done(ep, out, at, control & ~(ARMED | FULL));
      if (!expected) { this.board.problem(`USB: packet from endpoint ${ep} lost, wrong number`); return; }
      if (ep === CONSOLE) { this.textFull = data.length === 64; this.text += Buffer.from(data).toString('latin1'); }
      else if (ep === MIDI) { if (data.length % 4) this.board.problem('USB: broken MIDI packet'); this.midiFull = data.length === 64; for (let i = 0; i + 3 < data.length; i += 4) this.midi.push(data.slice(i, i + 4)); }
      else if (ep === 0) {
        if (job.status) { if (data.length) this.board.problem('USB: answer longer than asked'); this.finish(job.got); return; }
        job.got.push(...data);
        if (data.length < 64 || job.got.length >= job.length) this.status('out');
      }
    }
  }
  status(stage) { const job = this.job; Object.assign(job, { status: true, stage, toSend: [] }); this.board.after(5, () => job === this.job && this.serve(0, stage === 'out')); }
  // Resolves to the bytes received, or null if the device refused.
  control(type, request, value, index, length, data = []) {
    return new Promise((done) => { this.jobs.push({ type, request, value, index, length, toSend: [...data], got: [], done }); this.next(); });
  }
  next() {
    if (this.job || !this.jobs.length) return;
    const j = (this.job = this.jobs.shift()), incoming = !!(j.type & 0x80);
    j.stage = incoming || !j.length ? 'in' : 'out'; j.status = !incoming && !j.length;
    this.number.in[0] = this.number.out[0] = 1;
    // A new request ends whatever was under way.
    for (const at of [0x80, 0x84]) this.memory.setUint32(at, this.memory.getUint32(at, true) & ~ARMED, true);
    this.usb.epStallArm = 0;
    this.usb.sendSetupPacket(new Uint8Array([j.type, j.request, j.value & 255, j.value >> 8, j.index & 255, j.index >> 8, j.length & 255, j.length >> 8])); this.board.rouse();
    this.board.after(500_000, () => { if (this.job === j) { this.board.problem(`USB: no answer to request ${j.type}/${j.request}/${j.value}`); this.finish(null); } });
  }
  finish(result) {
    const j = this.job; this.job = null;
    if (result && j.type === 0 && j.request === 9) for (const n of [this.number.in, this.number.out]) n.fill(0);
    if (result && j.type === 2 && j.request === 1) this.number[j.index & 0x80 ? 'in' : 'out'][j.index & 15] = 0;
    this.board.after(100, () => { j.done(result); this.board.after(50, () => this.next()); });
  }
  async enumerate() {
    const descriptor = (value, length, index = 0) => this.control(0x80, 6, value, index, length);
    this.device = await descriptor(0x100, 64);
    await this.control(0, 5, 7, 0, 0);
    this.device = await descriptor(0x100, 18);
    const head = await descriptor(0x200, 9);
    this.config = await descriptor(0x200, head[2] | head[3] << 8);
    this.windows = await descriptor(0x3ee, 18); // Windows asks for this one. Refusing is right.
    this.strings = {};
    for (let i = 0; i <= 5; i++) this.strings[i] = await descriptor(0x300 + i, 255, i ? 0x409 : 0);
    await this.control(0, 9, 1, 0, 0);
    await this.lineCoding(115200);
    await this.terminal(true);
    this.ready = true;
  }
  // The PC goes to sleep: no more marks, and the device is told. Later it wakes up and goes on as before.
  sleep(on) {
    const [event, status] = on ? [1 << 14, 1 << 4] : [1 << 15, 1 << 11];
    this.asleep = on; this.usb.sieStatus |= status; this.usb.intRaw |= event; this.usb.checkInterrupts(); this.board.rouse();
  }
  // A new request from the PC: both ends start numbering again.
  clearHalt(address) { return this.control(2, 1, 0, address, 0); }
  terminal(open) { return this.control(0x21, 0x22, open ? 1 : 0, 0, 0); } // like scripts/serial.ps1
  lineCoding(baud) { return this.control(0x21, 0x20, 0, 0, 7, [baud & 255, baud >> 8 & 255, baud >> 16 & 255, 0, 0, 0, 8]); }
  listen(on) { this.listening = on; if (on) for (const ep of [1, CONSOLE, MIDI]) this.serve(ep, false); }
  put(ep, bytes) { this.queue[ep].push(...bytes); this.board.after(5, () => this.serve(ep, true)); }
  send(text) { this.put(CONSOLE, Buffer.from(text, 'latin1')); }
  play(...bytes) { this.put(MIDI, [bytes[0] >> 4, ...bytes]); }
  takeMidi() { const m = this.midi.map((p) => p.slice(1).map((v, i) => (i ? v : v.toString(16).toUpperCase())).join(' ')); this.midi = []; return m; }
}

export class Board {
  constructor({ bootrom, uf2 = [], bank, onFault } = {}) {
    this.rom = new Uint32Array(fs.readFileSync(bootrom).buffer.slice(0, 16384));
    this.flash = new Uint8Array(16 << 20).fill(0xff);
    for (const f of uf2) loadUf2(f, this.flash);
    if (bank) this.flash.set(bank, 0x40000);
    this.chipSize = 22; // log2 of its bytes
    this.wornOut = false; // the flash takes no more writes
    this.stall = 0; // ms, see fixDma
    this.nap = 100; // microseconds the main loop may rest for while nothing happens; 0 to run every turn, for measuring
    this.pressed = new Set(); this.button = false; this.audio = []; this.record = true; this.boots = 0; this.problems = []; this.flashLog = [];
    this.onFault = onFault;
    this.sensor = new Sensor(this);
    this.boot();
  }
  problem(text) { if (this.problems.length < 40) this.problems.push(`${(this.micros / 1000).toFixed(3)} ms: ${text}`); }
  get micros() { return this.rp.clock.nanos / 1000; }
  after(us, fn) { this.rp.clock.createAlarm(fn).schedule(us * 1000); }

  boot(old) {
    const rp = (this.rp = new RP2040());
    const board = this;
    this.boots++;
    rp.logger = {
      debug() {}, info: (_, m) => { if (m === 'SEV') for (const c of this.cores) if (c !== rp.core) this.wake(c); },
      warn: (n, m) => this.problem(`${n}: ${m}`), error: (n, m) => this.problem(`${n}: ${m}`),
    };
    rp.reset();
    rp.bootrom.set(this.rom);
    rp.flash = this.flash; rp.flash16 = new Uint16Array(this.flash.buffer); rp.flashView = new DataView(this.flash.buffer);
    if (old) { rp.sram.set(old.sram); rp.peripherals[0x40058].scratchData.set(old.peripherals[0x40058].scratchData); rp.peripherals[0x40058].reason = this.reason; }
    else for (let i = 0; i < rp.sram.length; i++) rp.sram[i] = (i * 167 + 13) & 255; // memory is not zero at power-on
    this.xipOff = false; this.underruns = 0; this.missedReads = 0;

    // Two cores, each with its own interrupt controller, divider and mailbox.
    this.cores = [new FastCore(rp), new FastCore(rp)];
    const second = this.cores[1];
    for (const c of this.cores) c.attach();
    rp.core = this.cores[0];
    this.lowestStack = [Infinity, Infinity];
    this.ppbs = [rp.ppb, null];
    rp.core = second; this.ppbs[1] = new RPPPB(rp, 'PPB1'); rp.core = this.cores[0];
    for (const [n, ppb] of this.ppbs.entries()) {
      const read = ppb.readUint32.bind(ppb), core = this.cores[n];
      // Of the memory protection unit only the guard below a stack is emulated: one region, no access.
      const guard = new Map([[0xd90, 0x800], [0xd94, 0], [0xd98, 0], [0xd9c, 0], [0xda0, 0]]);
      const write = ppb.writeUint32.bind(ppb);
      ppb.readUint32 = (o) => (o === 0x18 ? -core.t & 0xffffff : guard.has(o) ? guard.get(o) : read(o));
      ppb.writeUint32 = (o, v) => {
        if (!guard.has(o)) { write(o, v); return; }
        guard.set(o, v >>> 0);
        const from = guard.get(0xd9c) & ~255, what = guard.get(0xda0), part = [0, 1, 2, 3, 4, 5, 6, 7].find((i) => !(what >> 8 + i & 1));
        if (guard.get(0xd94) & 1 && what & 1) {
          if ((what & 0x3f) !== 0x0f || what >> 24 & 7) this.problem('this memory protection is not emulated');
          core.guardFrom = from + part * 32 - 0x20000000; core.guardEnd = core.guardFrom + 32;
        }
      };
    }
    const mail = [[], []];
    const share = rp.sio, own = [0, 1].map(() => new RPSIO({ core: { cycles: 0 }, gpio: [] }));
    const shareRead = share.readUint32.bind(share), shareWrite = share.writeUint32.bind(share);
    share.readUint32 = (o) => {
      const me = rp.core === second ? 1 : 0;
      if (o === 0x004) return this.pins();
      if (o === 0) return me;
      if (o === 0x50) return (mail[me].length ? 1 : 0) | (mail[1 - me].length < 8 ? 2 : 0);
      if (o === 0x58) return mail[me].shift() ?? 0;
      return o >= 0x60 && o < 0x100 ? own[me].readUint32(o) : shareRead(o);
    };
    share.writeUint32 = (o, v) => {
      const me = rp.core === second ? 1 : 0;
      if (o === 0x50) return;
      if (o === 0x54) { mail[1 - me].push(v >>> 0); this.wake(this.cores[1 - me]); return; }
      if (o >= 0x10 && o < 0x30) {
        // The wires of the keybed are long: a new level can be read only after a moment.
        const before = this.pins(), was = share.gpioOutputEnable;
        if (o === 0x24) share.gpioOutputEnable |= v; else if (o === 0x28) share.gpioOutputEnable &= ~v; else shareWrite(o, v);
        // A clock pulse for the sensor, if it is long enough.
        const clock = (share.gpioOutputEnable ^ was) & 1 << SCL;
        if (clock && share.gpioOutputEnable & clock) this.clockedAt = this.micros;
        else if (clock && this.sensor.holding && this.micros - this.clockedAt > 1.3) this.sensor.holding--;
        this.before = before; this.movedAt = this.micros;
        return;
      }
      if (o >= 0x60 && o < 0x100) own[me].writeUint32(o, v); else shareWrite(o, v);
    };
    rp.setInterrupt = (irq, on) => {
      for (const c of this.cores) c.setInterrupt(irq, on);
      if (on && this.cores[0].enabledInterrupts >>> irq & 1) this.rouse(false);
    };

    // Flash chip, and the boot ROM routines that erase and program it.
    this.ioQspi = rp.peripherals[0x40018] = new Registers(rp, 'IO_QSPI');
    const qspiWrite = this.ioQspi.writeUint32.bind(this.ioQspi);
    this.chip = rp.peripherals[0x18000] = new FlashChip(rp, this);
    this.ioQspi.writeUint32 = (o, v) => { qspiWrite(o, v); if (o === 0x0c) this.chip.deselect(); };
    rp.peripherals[0x14000] = { readUint32: () => 1, writeUint32Atomic() {} }; // cache control
    for (const [at, name] of [[0x40060, 'ROSC'], [0x40064, 'VREG']]) rp.peripherals[at] = new Registers(rp, name);
    rp.peripherals[0x40060].regs.set(0x18, 0x80000000);
    rp.peripherals[0x40064].regs.set(0, 0x10b1);
    this.hooks = new Map();
    const rom16 = new DataView(this.rom.buffer);
    for (let p = rom16.getUint16(0x14, true); rom16.getUint16(p, true); p += 4)
      this.hooks.set(rom16.getUint16(p, true), rom16.getUint16(p + 2, true) & ~1);
    const at = (code) => this.hooks.get(code.charCodeAt(0) | code.charCodeAt(1) << 8);
    this.romCalls = new Map([
      [at('IF'), () => {}],
      [at('EX'), () => { this.xipOff = true; qspiWrite(0x0c, 3 << 8); }], // and keeps the chip deselected
      [at('FC'), () => { qspiWrite(0x0c, 0); this.chip.deselect(); }],
      [at('RE'), (r) => {
        if (!this.xipOff) this.problem('erase while flash is mapped');
        const offset = r[0], size = r[1];
        if (offset % 4096 || size % 4096 || offset + size > FLASH_BYTES) this.problem(`bad erase ${offset.toString(16)}+${size}`);
        this.flash.fill(0xff, offset, offset + size); this.flashLog.push(['erase', offset, size, this.micros]);
        return (size / 4096) * 45_000;
      }],
      [at('RP'), (r) => {
        if (!this.xipOff) this.problem('program while flash is mapped');
        const [offset, from, size] = r;
        if (offset % 256 || size % 256) this.problem(`bad program ${offset.toString(16)}+${size}`);
        if (!this.wornOut) for (let i = 0; i < size; i++) this.flash[offset + i] &= rp.readUint8(from + i);
        this.flashLog.push(['program', offset, size, this.micros]);
        return (size / 256) * 400;
      }],
      [at('UB'), () => { this.bootloader = true; }],
    ]);
    const read32 = rp.readUint32.bind(rp), read16 = rp.readUint16.bind(rp), read8 = rp.readUint8.bind(rp);
    const flashCheck = (a) => {
      if (a >= 0x10000000 && a < 0x14000000) { if (this.xipOff || (this.ioQspi.regs.get(0x0c) ?? 0) & 3 << 8) this.problem(`core ${rp.core === second ? 1 : 0} read flash ${a.toString(16)} while unmapped, pc ${rp.core.PC.toString(16)}`); }
    };
    // 0x13... is the uncached window onto the same chip.
    const plain = (a) => (a >= 0x11000000 && a < 0x14000000 ? 0x10000000 + (a & 0xffffff) : a);
    const sram = rp.sram, view = rp.sramView;
    rp.readUint32 = (a) => { a >>>= 0; if (a >= 0x20000000 && a < 0x20042000) return view.getUint32(a - 0x20000000, true); flashCheck(a); return read32(plain(a)); };
    rp.readUint16 = (a) => { a >>>= 0; if (a >= 0x20000000 && a < 0x20042000) return view.getUint16(a - 0x20000000, true); flashCheck(a); return a < 0x10000000 ? (a & 2 ? rp.bootrom[a >> 2] >>> 16 : rp.bootrom[a >> 2] & 0xffff) : read16(plain(a)); };
    rp.readUint8 = (a) => { a >>>= 0; if (a >= 0x20000000 && a < 0x20042000) return sram[a - 0x20000000]; flashCheck(a); return read8(plain(a)); };

    // Holding the I2C controller in reset clears it, whatever it was doing.
    const resets = rp.peripherals[0x4000c], resetWrite = resets.writeUint32.bind(resets), i2c = rp.i2c[1];
    i2c.life = 0;
    resets.writeUint32 = (o, v) => {
      resetWrite(o, v);
      if (o || !(v & 1 << 4)) return;
      Object.assign(i2c, { life: i2c.life + 1, state: 0, busy: false, stop: false, pendingRestart: false, firstByte: false, enable: 0, intRaw: 0, abortSource: 0 });
      for (const fifo of [i2c.rxFIFO, i2c.txFIFO]) while (!fifo.empty) fifo.pull();
    };

    this.movedAt = -Infinity;
    this.watch(rp);
    this.fixDma(rp);
    this.pacedI2s(rp);
    this.sensor.attach(rp.i2c[1], rp.clock);
    this.usb = new UsbHost(this, rp.usbCtrl);
    const dog = rp.peripherals[0x40058];
    const dogWrite = dog.writeUint32.bind(dog);
    dog.writeUint32 = (o, v) => { dogWrite(o, v); if (o === 4) this.turned(); };
    dog.onWatchdogTrigger = () => {
      if (rp.peripherals[0x40010].wdsel !== 0x1fffc) this.problem('the watchdog would not restart everything but the oscillators');
      this.reason = dog.reason; this.wantReset = true; dog.alarm.enable = dog.timer.enable = false;
    };

    // Core 1 waits in the boot ROM. Core 0 runs the boot stage from the image, as the ROM would.
    for (const [id, c] of this.cores.entries()) Object.assign(c, { id, t: 0, steps: 0, turn: 0, turnAt: 0, dozing: false, napUntil: 0, inside: 0, calls: Array(9).fill(0), VTOR: 0, SP: this.rom[0], busyUntil: null, guardFrom: 0, guardEnd: 0 });
    second.PC = this.rom[1] & ~1;
    sram.set(this.flash.subarray(0, 256), LOAD_ADDRESS - 0x20000000);
    const crc = this.flash.subarray(0, 252); let sum = ~0;
    for (const b of crc) { sum ^= b << 24; for (let i = 0; i < 8; i++) sum = sum & 0x80000000 ? (sum << 1) ^ 0x04c11db7 : sum << 1; }
    if ((sum >>> 0) !== new DataView(this.flash.buffer).getUint32(252, true)) this.problem('boot stage checksum is wrong: the board would not start');
    this.cores[0].PC = LOAD_ADDRESS; this.cores[0].SP = LOAD_ADDRESS; this.cores[0].LR = 0;
    this.now = 0;
  }
  wake(core) { core.eventRegistered = true; if (core.waiting) { core.waiting = false; core.t = Math.max(core.t, this.now); } }

  // The level of every pin: as driven here or through a pressed key, otherwise as pulled.
  pins() {
    if (this.micros - this.movedAt < 2) return this.before;
    const { sio, gpio } = this.rp;
    let ours = 0, pins = 0, readable = 0;
    for (let i = 0; i < 30; i++) {
      const { padValue, ctrl } = gpio[i];
      if ((ctrl & 31) === SIO && !(padValue & 0x80)) ours |= 1 << i;
      if (padValue & 8) pins |= 1 << i;
      if (padValue & 0x40) readable |= 1 << i;
    }
    const driven = sio.gpioOutputEnable & ours, low = driven & ~sio.gpioValue;
    pins = (pins | driven) & ~low;
    for (const key of this.pressed) {
      const row = key / 6 | 0;
      if (low >> ROWS[row] & 1) pins &= ~(1 << (row < 3 ? LOW : HIGH)[key % 6]);
    }
    return (this.button ? pins & ~(1 << 13) : pins) & readable;
  }
  // What the real chip would not forgive.
  watch(rp) {
    const hex = (a) => a.toString(16), at = () => `core ${rp.core.id}, pc ${hex(rp.core.PC)}`;
    const resets = rp.peripherals[0x4000c], answer = resets.readUint32.bind(resets);
    resets.readUint32 = (o) => (o === 8 ? ~resets.reset & 0x1ffffff : answer(o));
    resets.reset = 0x1ffffff & ~(1 << 6 | 1 << 9 | 1 << 21); // as the boot ROM leaves it
    for (const [name, bytes] of [['readUint32', 4], ['readUint16', 2], ['writeUint32', 4], ['writeUint16', 2], ['writeUint8', 1]]) {
      const access = rp[name].bind(rp), writes = name.startsWith('write');
      rp[name] = (a, v) => {
        a >>>= 0;
        if (a & bytes - 1) this.problem(`${name} at ${hex(a)} is not aligned: a hard fault, ${at()}`);
        if (a >= 0x40000000 && a < 0x50400000 && resets.reset >> HOLDS.get(a >>> 14 << 2) & 1 && HOLDS.has(a >>> 14 << 2)) this.problem(`${name} at ${hex(a)}, which is held in reset, ${at()}`);
        if (writes && a < 0x14000000) this.problem(`write to read-only memory at ${hex(a)}, ${at()}`);
        const inRam = a - 0x20000000;
        if (writes && inRam >= rp.core.guardFrom && inRam < rp.core.guardEnd) this.problem(`stack overflow, ${at()}`);
        return access(a, v);
      };
    }
    // Speed needs voltage, and a microsecond is only one if it is made from 12 cycles of the crystal.
    const volts = rp.peripherals[0x40064];
    rp.addClockListener((hz) => { if (hz > 133e6 && (volts.readUint32(0) >> 4 & 15) < 0b1100) this.problem(`${hz / 1e6} MHz at too low a voltage`); });
    const dog = rp.peripherals[0x40058], set = dog.writeUint32.bind(dog);
    dog.writeUint32 = (o, v) => { set(o, v); if (o === 0x2c && v !== (1 << 9 | 12)) this.problem('the microsecond tick is wrong'); };
  }
  // Runs the loaded transmitter on its own for three samples, and listens to its wires like the amplifier.
  tryTransmitter(pio) {
    const { rp } = this, real = pio.machines[0];
    const trial = new RPPIO({ dma: { setDREQ() {}, clearDREQ() {} }, setInterrupt() {}, gpio: [], logger: rp.logger }, 'PIO', 0, 0), m = trial.machines[0];
    for (const pin of [BCLK, LRCLK, DIN]) if ((rp.gpio[pin].ctrl & 31) !== PIO0 || rp.gpio[pin].outputDisable || !(pio.pinDirections >> pin & 1)) this.problem(`I2S: pin ${pin} is not an output of the transmitter`);
    trial.instructions.set(pio.instructions);
    for (const field of ['x', 'y', 'pc', 'outputShiftCount', 'execCtrl', 'shiftCtrl', 'pinCtrl']) m[field] = real[field];
    const words = [0x80017ffe, 0x12345678, 0xfedc0001];
    for (const w of words) m.txFIFO.push(w);
    // The amplifier looks at each rising edge of BCLK. When LRCLK changes, the new side begins one bit later.
    let was = 0, side = 1, heard = '', starts = [];
    for (let i = 0; i < 400 && m.cycles < 480; i++) {
      const cycle = m.cycles; m.step();
      const now = trial.pinValues, left = !(now >> LRCLK & 1);
      if (now & ~was & 1 << BCLK) {
        if ((now ^ was) & (1 << LRCLK | 1 << DIN)) this.problem('I2S: a wire changes just as the clock rises');
        if (left === !!side) { heard += left ? ' L' : ' R'; side = left ? 0 : 1; if (left) starts.push(cycle); }
        heard += now >> DIN & 1;
      }
      was = now;
    }
    const bits = '0' + words.map((w) => w.toString(2).padStart(32, '0')).join('');
    const want = bits.match(/.{16}/g).map((part, i) => ` ${'LR'[i & 1]}${part}`).join('');
    if (heard !== want) this.problem(`I2S: the amplifier hears${heard} instead of${want}`);
    const rate = rp.clkSys / (real.clockDivInt + real.clockDivFrac / 256) / (starts[2] - starts[1]);
    if (rate !== 48000 || starts[1] - starts[0] !== starts[2] - starts[1]) this.problem(`I2S: ${rate} samples per second`);
  }
  fixDma(rp) {
    const dma = rp.dma, read = dma.readUint32.bind(dma), write = dma.writeUint32.bind(dma);
    let control = 0, value = 0;
    let seen = -1, seenAt = 0;
    dma.readUint32 = (o) => {
      if (o === 0x434) return control;
      if (o === 0x438) return value;
      const got = read(o), core = rp.core;
      // Here core 1 has just seen which block to fill. `stall` makes it lose so many ms, once.
      if (o === 0x0c && this.stall && core === this.cores[1]) { core.t += this.stall * rp.clkSys / 1000; this.stall = 0; }
      // The audio core waits here for the next block. Skip to the next thing that happens.
      if (o === 0x400 && core === this.cores[1] && !(got & 3)) {
        // The compiler may have unrolled the loop, so "here again" means close by, a moment later.
        if (Math.abs(seen - core.PC) < 40 && core.t - seenAt < 40) core.t = Math.max(core.t, this.now + Math.floor(rp.clock.nanosToNextAlarm * rp.clkSys / 1e9));
        seen = core.PC; seenAt = core.t;
      }
      return got;
    };
    dma.writeUint32 = (o, v) => { if (o === 0x434) control = v; else if (o === 0x438) value = v; else write(o, v); };
    for (const ch of dma.channels) {
      const start = ch.start.bind(ch);
      ch.start = () => {
        if (!(ch.ctrl & 1 << 23) || !(control & 1)) return start();
        // Bit-reversed CRC-32 with output reversed and inverted: the ordinary zlib CRC.
        if ((control >> 5 & 15) !== 1 || !(control >> 10 & 1) || !(control >> 11 & 1) || value >>> 0 !== 0xffffffff || (control >> 1 & 15) !== ch.index) this.problem('unexpected checksum set-up');
        const from = ch.readAddr - 0x10000000, bytes = ch.transCountReload * 4;
        ch.ctrl |= 1 << 24;
        if (this.xipOff) this.problem('checksum of flash while it is unmapped');
        const done = rp.clock.createAlarm(() => { value = crc32(this.flash.subarray(from, from + bytes)); ch.transCount = 0; ch.ctrl &= ~(1 << 24); dma.intRaw |= 1 << ch.index; });
        done.schedule(bytes * 67.6);
      };
    }
  }
  // Takes one stereo word from the queue per sample, exactly as fast as the PIO program would.
  pacedI2s(rp) {
    const pio = rp.pio[0], board = this;
    const alarm = rp.clock.createAlarm(function tick() {
      const m = pio.machines[0];
      if (!m.enabled) return;
      if (m.txFIFO.empty) board.underruns++;
      else { const w = m.txFIFO.pull(); m.updateDMATx(); if (board.record) { board.audio.push((w << 16) >> 16); if ((w >>> 16) !== (w & 0xffff)) board.problem('left and right differ'); } }
      alarm.schedule((160 * m.clockDivInt * 1e9) / rp.clkSys);
    });
    pio.run = () => { this.tryTransmitter(pio); this.audioStart = this.now; alarm.schedule(0); };
  }

  // Runs both cores for this many microseconds of board time. The one that is behind goes on until it has
  // overtaken the other, or until something else is due. Returns how many microseconds too far it went.
  run(us) {
    let until = this.micros + us;
    while (this.micros < until) {
      if (this.wantReset) { this.wantReset = false; const left = until - this.micros; this.boot(this.rp); until = left; }
      const { rp } = this, [a, b] = this.cores, clock = rp.clock, ns = 1e9 / rp.clkSys;
      const core = a.waiting || (!b.waiting && b.t < a.t) ? b : a, other = core === a ? b : a;
      if (core.waiting) { // both asleep
        const wait = Math.max(clock.nanosToNextAlarm, 1); this.now += wait / ns; clock.tick(wait);
        a.t = Math.max(a.t, this.now); b.t = Math.max(b.t, this.now); continue;
      }
      const alarm = clock.nextAlarm, due = this.now + clock.nanosToNextAlarm / ns;
      rp.core = core; rp.ppb = this.ppbs[core.id];
      do {
        if (core.t >= due) { this.now = due; clock.tick(clock.nanosToNextAlarm); break; } // one event at a time: it may change everything
        if (core.t > this.now) { clock.nanosCounter += (core.t - this.now) * ns; this.now = core.t; }
        this.step(core, ns);
        if (this.bootloader) return 0;
      } while (!core.waiting && (other.waiting || core.t <= other.t) && clock.nextAlarm === alarm && !this.wantReset);
    }
    return this.micros - until;
  }
  step(core, ns) {
    const pc = core.PC;
    if (pc < 0x4000) {
      const call = this.romCalls.get(pc);
      if (call) {
        core.dozing = false;
        core.busyUntil ??= core.t + (call(core.registers) ?? 0) * 1000 / ns + 20;
        if (core.interruptsUpdated && core.checkForInterrupts()) return; // interrupts go on meanwhile
        if (core.t < core.busyUntil) this.doze(core, core.busyUntil);
        else { core.busyUntil = null; core.PC = core.LR & ~1; }
        return;
      }
    }
    if (this.trace) this.trace(core.id, pc, core);
    const inside = core.IPSR !== 0;
    core.dozing = false;
    if (inside) core.inside++; else core.steps++;
    const cycles = core.executeInstruction(); // may itself have moved `t`
    core.t += cycles;
    if (inside && core.IPSR === 0) this.returned(core);
    const sp = core.registers[13];
    if (sp < this.lowestStack[core.id] && sp >= 0x20000000) this.lowestStack[core.id] = sp;
    if (core.IPSR === 3 && !this.faulted) { this.faulted = true; this.problem(`hard fault on core ${core.id} from ${pc.toString(16)}`); this.onFault?.(); }
  }
  // Core 0 has fed the watchdog, which it does once per turn of the main loop. If this turn was exactly as
  // long as the one before, nothing is going on: it may rest until an interrupt or the next USB or I2C event.
  turned() {
    const core = this.cores[0], length = core.steps - core.turnAt;
    if (length === core.turn && this.nap) this.doze(core, this.now + this.nap * this.rp.clkSys / 1e6);
    core.turn = length; core.turnAt = core.steps;
  }
  // An interrupt handler has finished. If it did just what it did nine calls ago, when it looked at the same
  // row of keys, then there is no news, and the rest goes on.
  returned(core) {
    core.calls.push(core.inside); core.inside = 0;
    if (core.calls.shift() === core.calls[8] && core.napUntil > core.t) this.doze(core, core.napUntil);
  }
  doze(core, until) { core.t = core.napUntil = until; core.dozing = true; }
  rouse(news = true) {
    const core = this.cores[0];
    if (core.dozing) { core.dozing = false; core.t = this.now; }
    if (news) core.napUntil = 0;
  }
  // Lets promises of the USB host settle between slices.
  async go(ms) { for (let left = ms * 1000; left > 0;) { const slice = Math.min(left, 250); left -= slice + this.run(slice); await null; await null; await null; if (this.bootloader) return; } }
  async until(test, ms = 2000) { for (let t = 0; t < ms; t += 1) { if (test()) return true; await this.go(1); } return false; }
  async ask(text, ms = 20) { this.usb.text = ''; this.usb.send(text + '\n'); await this.go(ms); return this.usb.text; }
  key(k, down) { down ? this.pressed.add(k) : this.pressed.delete(k); }
}
