// The instrument on an emulated board: rp2040js, extended with what this firmware needs.
// Two cores, the flash chip's own commands, the DMA checksum unit, exact I2S pacing, a keybed,
// a VL53L0X, and a USB host that speaks serial and MIDI.
import fs from 'node:fs';
import { CortexM0Core } from './node_modules/rp2040js/dist/esm/cortex-m0-core.js';
import { RP2040 } from './node_modules/rp2040js/dist/esm/rp2040.js';
import { RPPPB } from './node_modules/rp2040js/dist/esm/peripherals/ppb.js';
import { BasePeripheral } from './node_modules/rp2040js/dist/esm/peripherals/peripheral.js';
import { RPSIO } from './node_modules/rp2040js/dist/esm/sio.js';

export const FLASH_BYTES = 4 << 20;
const ROWS = [21, 20, 1, 2, 0, 4, 3, 5, 6];
const LOW = [22, 16, 17, 15, 14, 12], HIGH = [7, 8, 9, 10, 11, 12];
const LOAD_ADDRESS = 0x20041f00;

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
      const id = [0, 0xa1, 0x40, 0x16], serial = [0, 0, 0, 0, 0, 0xde, 0xad, 0xbe, 0xef, 1, 2, 3, 4];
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
    const later = (fn) => { if (this.jammed) return; const life = i2c.life; clock.createAlarm(() => { if (i2c.life === life) fn(); }).schedule(90_000); };
    i2c.onStart = () => i2c.completeStart();
    i2c.onConnect = (address, mode) => later(() => { this.first = mode === 0; i2c.completeConnect(this.plugged && address === 0x29); });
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
const CONSOLE = 2, MIDI = 3;
class UsbHost {
  constructor(board, usb) {
    Object.assign(this, { board, usb, text: '', midi: [], strings: {}, ready: false, resets: 0, listening: true, plugged: true });
    this.frameAt = 0; this.frame();
    this.forget();
    usb.onUSBEnabled = () => {};
    usb.onResetReceived = () => { this.resets++; this.forget(); this.enumerate(); };
    // The device appears when it switches its pull-up on.
    const write = usb.handleSieCtrlWrite.bind(usb);
    usb.handleSieCtrlWrite = (v) => { const was = usb.sieCtrl; write(v); if (v & 1 << 16 && !(was & 1 << 16)) usb.resetDevice(); };
    usb.DPRAMUpdated = (offset, value) => {
      if (offset < 0x80 || offset >= 0x100 || !(value & (ARMED | STALL))) return;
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
    const next = () => { this.frameAt = this.board.micros; usb.sofFrameNumber++; usb.intRaw |= MARK; usb.checkInterrupts(); this.board.after(1000, next); };
    this.board.after(700, next);
  }
  forget() { this.ready = false; this.jobs = []; this.job = null; this.number = { in: Array(16).fill(0), out: Array(16).fill(0) }; this.queue = { [CONSOLE]: [], [MIDI]: [] }; }
  get memory() { return this.board.rp.usbDPRAMView; }
  bufferOf(ep, out) { return ep ? this.memory.getUint32(8 * ep + (out ? 4 : 0), true) & 0xffc0 : 0x100; }
  done(ep, out, at, control) {
    this.memory.setUint32(at, control, true);
    this.usb.indicateBufferReady(ep, out);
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
      if (ep === CONSOLE) this.text += Buffer.from(data).toString('latin1');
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
    this.usb.sendSetupPacket(new Uint8Array([j.type, j.request, j.value & 255, j.value >> 8, j.index & 255, j.index >> 8, j.length & 255, j.length >> 8]));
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
    for (let i = 0; i <= 4; i++) this.strings[i] = await descriptor(0x300 + i, 255, i ? 0x409 : 0);
    await this.control(0, 9, 1, 0, 0);
    await this.lineCoding(115200);
    await this.terminal(true);
    this.ready = true;
  }
  // A new request from the PC: both ends start numbering again.
  clearHalt(address) { return this.control(2, 1, 0, address, 0); }
  terminal(open) { return this.control(0x21, 0x22, open ? 3 : 0, 0, 0); }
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
    const second = new CortexM0Core(rp);
    this.cores = [rp.core, second];
    this.lowestStack = [Infinity, Infinity];
    this.ppbs = [rp.ppb, null];
    rp.core = second; this.ppbs[1] = new RPPPB(rp, 'PPB1'); rp.core = this.cores[0];
    for (const [n, ppb] of this.ppbs.entries()) {
      const read = ppb.readUint32.bind(ppb), core = this.cores[n];
      // The memory protection unit only remembers its settings here; `lowestStack` says how deep each stack went.
      const guard = new Map([[0xd90, 0x800], [0xd94, 0], [0xd98, 0], [0xd9c, 0], [0xda0, 0]]);
      const write = ppb.writeUint32.bind(ppb);
      ppb.readUint32 = (o) => (o === 0x18 ? -core.t & 0xffffff : guard.has(o) ? guard.get(o) : read(o));
      ppb.writeUint32 = (o, v) => { if (guard.has(o)) guard.set(o, v >>> 0); else write(o, v); };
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
      if (o === 0x24) { share.gpioOutputEnable |= v; return; }
      if (o === 0x28) { share.gpioOutputEnable &= ~v; return; }
      if (o >= 0x60 && o < 0x100) own[me].writeUint32(o, v); else shareWrite(o, v);
    };
    rp.setInterrupt = (irq, on) => { for (const c of this.cores) c.setInterrupt(irq, on); };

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
      [at('EX'), () => { this.xipOff = true; }],
      [at('FC'), () => { qspiWrite(0x0c, 0); this.chip.deselect(); }],
      [at('RE'), (r) => {
        if (!this.xipOff) this.problem('erase while flash is mapped');
        const offset = r[0], size = r[1];
        if (offset % 4096 || size % 4096 || offset + size > FLASH_BYTES) this.problem(`bad erase ${offset.toString(16)}+${size}`);
        this.flash.fill(0xff, offset, offset + size); this.flashLog.push(['erase', offset, size]);
        return (size / 4096) * 2000;
      }],
      [at('RP'), (r) => {
        if (!this.xipOff) this.problem('program while flash is mapped');
        const [offset, from, size] = r;
        if (offset % 256 || size % 256) this.problem(`bad program ${offset.toString(16)}+${size}`);
        for (let i = 0; i < size; i++) this.flash[offset + i] &= rp.readUint8(from + i);
        this.flashLog.push(['program', offset, size]);
        return (size / 256) * 150;
      }],
      [at('UB'), () => { this.bootloader = true; }],
    ]);
    const read32 = rp.readUint32.bind(rp), read16 = rp.readUint16.bind(rp), read8 = rp.readUint8.bind(rp);
    const flashCheck = (a) => {
      if (a >= 0x10000000 && a < 0x14000000) { this.flashReads = (this.flashReads ?? 0) + 1; if (this.xipOff) this.problem(`core ${rp.core === second ? 1 : 0} read flash ${a.toString(16)} while unmapped, pc ${rp.core.PC.toString(16)}`); }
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

    this.fixDma(rp);
    this.pacedI2s(rp);
    this.sensor.attach(rp.i2c[1], rp.clock);
    this.usb = new UsbHost(this, rp.usbCtrl);
    const dog = rp.peripherals[0x40058];
    dog.onWatchdogTrigger = () => { this.reason = dog.reason; this.wantReset = true; dog.alarm.enable = dog.timer.enable = false; };

    // Core 1 waits in the boot ROM. Core 0 runs the boot stage from the image, as the ROM would.
    for (const c of this.cores) { c.t = 0; c.VTOR = 0; c.SP = this.rom[0]; }
    second.PC = this.rom[1] & ~1;
    sram.set(this.flash.subarray(0, 256), LOAD_ADDRESS - 0x20000000);
    const crc = this.flash.subarray(0, 252); let sum = ~0;
    for (const b of crc) { sum ^= b << 24; for (let i = 0; i < 8; i++) sum = sum & 0x80000000 ? (sum << 1) ^ 0x04c11db7 : sum << 1; }
    if ((sum >>> 0) !== new DataView(this.flash.buffer).getUint32(252, true)) this.problem('boot stage checksum is wrong: the board would not start');
    this.cores[0].PC = LOAD_ADDRESS; this.cores[0].SP = LOAD_ADDRESS; this.cores[0].LR = 0;
    this.now = 0;
  }
  wake(core) { core.eventRegistered = true; if (core.waiting) { core.waiting = false; core.t = Math.max(core.t, this.now); } }

  // The level of every pin: pulled up, unless driven low here or through a pressed key.
  pins() {
    const sio = this.rp.sio, driven = sio.gpioOutputEnable, low = driven & ~sio.gpioValue;
    let pins = 0x3fffffff & ~low;
    for (const key of this.pressed) {
      const row = key / 6 | 0;
      if (low >> ROWS[row] & 1) pins &= ~(1 << (row < 3 ? LOW : HIGH)[key % 6]);
    }
    return this.button ? pins & ~(1 << 13) : pins;
  }
  fixDma(rp) {
    const dma = rp.dma, read = dma.readUint32.bind(dma), write = dma.writeUint32.bind(dma);
    let control = 0, value = 0;
    let seen = -1;
    dma.readUint32 = (o) => {
      if (o === 0x434) return control;
      if (o === 0x438) return value;
      const got = read(o), core = rp.core;
      // The audio core waits here for the next block. Skip to the next thing that happens.
      if (o === 0x400 && core === this.cores[1] && !(got & 3)) {
        if (seen === core.PC) core.t = Math.max(core.t, this.now + Math.floor(rp.clock.nanosToNextAlarm * rp.clkSys / 1e9));
        seen = core.PC;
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
    pio.run = () => { this.audioStart = this.now; alarm.schedule(0); };
  }

  // Runs both cores for this many microseconds of board time.
  run(us) {
    let until = this.micros + us;
    while (this.micros < until) {
      if (this.wantReset) { this.wantReset = false; const left = until - this.micros; this.boot(this.rp); until = left; }
      const { rp, cores } = this, [a, b] = cores, clock = rp.clock, hooks = this.romCalls;
      const ns = 1e9 / rp.clkSys;
      for (let i = 0; i < 2000 && !this.wantReset; i++) {
        const core = a.waiting ? b : b.waiting ? a : a.t <= b.t ? a : b;
        if (core.waiting) { // both asleep
          const wait = Math.max(clock.nanosToNextAlarm, 1); clock.tick(wait); this.now += wait / ns; a.t = Math.max(a.t, this.now); b.t = Math.max(b.t, this.now); continue;
        }
        if (core.t > this.now) { clock.tick((core.t - this.now) * ns); this.now = core.t; }
        rp.core = core; rp.ppb = this.ppbs[core === b ? 1 : 0];
        if (core.waiting) continue;
        if (core.PC < 0x4000) {
          const call = hooks.get(core.PC);
          if (call) { const us = call(core.registers) ?? 0; core.t += us / 1000 * 1e6 / ns + 20; core.PC = core.LR & ~1; if (this.bootloader) return; continue; }
        }
        const pc = core.PC;
        if (this.trace) this.trace(core === b ? 1 : 0, pc, core);
        core.t += core.executeInstruction();
        const me = core === b ? 1 : 0, sp = core.registers[13] >>> 0;
        if (sp < this.lowestStack[me] && sp >= 0x20000000) this.lowestStack[me] = sp;
        if (core.IPSR === 3 && !this.faulted) { this.faulted = true; this.problem(`hard fault on core ${core === b ? 1 : 0} from ${pc.toString(16)}`); this.onFault?.(); }
      }
      if (this.rp.clkSys !== this.lastClock) this.lastClock = this.rp.clkSys;
    }
  }
  // Lets promises of the USB host settle between slices.
  async go(ms) { for (let left = ms * 1000; left > 0; left -= 250) { this.run(Math.min(left, 250)); await null; await null; await null; if (this.bootloader) return; } }
  async until(test, ms = 2000) { for (let t = 0; t < ms; t += 1) { if (test()) return true; await this.go(1); } return false; }
  async ask(text, ms = 20) { this.usb.text = ''; this.usb.send(text + '\n'); await this.go(ms); return this.usb.text; }
  key(k, down) { down ? this.pressed.add(k) : this.pressed.delete(k); }
}
