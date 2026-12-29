// The processor of rp2040js with a fast path: the common instructions, in RAM and on RAM, are done here at
// several times the speed. Anything else goes to the original, which is also what this is tested against:
//   node cpu.mjs
import { pathToFileURL } from 'node:url';
import { CortexM0Core } from './node_modules/rp2040js/dist/esm/cortex-m0-core.js';

const RAM = 0x20000000, RAM_BYTES = 0x42000;

// Every 16-bit code sorted by its first bits. The numbers are the cases of the switch below.
const FORMS = `00000 00001 00010 0001100 0001101 0001110 0001111 00100 00101 00110 00111
  0100000000 0100000001 0100000010 0100000011 0100000101 0100000110 0100001000 0100001001 0100001010 0100001100 0100001101 0100001110 0100001111
  01000100 01000101 01000110 010001110 01001
  0101000 0101010 0101100 0101110 0101101 0101111 0101011
  01100 01101 01110 01111 10000 10001 10010 10011 10101 101100000 101100001
  1011001000 1011001001 1011001010 1011001011 1011010 1011110 11000 11001 1101 11100 11110`.split(/\s+/);
const KIND = new Uint8Array(65536).fill(255);
FORMS.forEach((bits, kind) => { const free = 16 - bits.length, first = parseInt(bits, 2) << free; KIND.fill(kind, first, first + (1 << free)); });

const COUNT = Uint8Array.from({ length: 256 }, (_, n) => { let bits = 0; for (; n; n >>= 1) bits += n & 1; return bits; });

export class FastCore extends CortexM0Core {
  attach() { const { buffer } = this.rp2040.sram; this.r32 = new Uint32Array(buffer); this.r16 = new Uint16Array(buffer); this.r8 = new Uint8Array(buffer); }
  executeInstruction() {
    const r = this.registers, pc = r[15], at = pc - RAM;
    if (this.interruptsUpdated || at < 0 || at >= RAM_BYTES || pc & 1) return super.executeInstruction();
    const op = this.r16[at >> 1], d = op & 7, n = op >> 3 & 7, m = op >> 6 & 7, imm5 = op >> 6 & 31, t = op >> 8 & 7, imm8 = op & 255;
    let v, cycles = 1;
    switch (KIND[op]) {
      case 0: if (imm5) this.C = (r[n] >>> 32 - imm5 & 1) === 1; v = r[n] << imm5; break; // LSLS
      case 1: if (!imm5) return super.executeInstruction(); this.C = (r[n] >>> imm5 - 1 & 1) === 1; v = r[n] >>> imm5; break; // LSRS
      case 2: if (!imm5) return super.executeInstruction(); this.C = (r[n] >>> imm5 - 1 & 1) === 1; v = r[n] >> imm5; break; // ASRS
      case 3: v = this.add(r[n], r[m], 0); break;
      case 4: v = this.sub(r[n], r[m], 0); break;
      case 5: v = this.add(r[n], m, 0); break;
      case 6: v = this.sub(r[n], m, 0); break;
      case 7: r[t] = imm8; this.N = false; this.Z = imm8 === 0; r[15] = pc + 2; return 1; // MOVS
      case 8: this.flags(this.sub(r[t], imm8, 0)); r[15] = pc + 2; return 1; // CMP
      case 9: this.flags(r[t] = this.add(r[t], imm8, 0)); r[15] = pc + 2; return 1;
      case 10: this.flags(r[t] = this.sub(r[t], imm8, 0)); r[15] = pc + 2; return 1;
      case 11: v = r[d] & r[n]; break;
      case 12: v = r[d] ^ r[n]; break;
      case 13: { const s = r[n] & 255; if (s > 31) return super.executeInstruction(); if (s) this.C = (r[d] >>> 32 - s & 1) === 1; v = r[d] << s; break; } // LSLS
      case 14: { const s = r[n] & 255; if (s > 31) return super.executeInstruction(); if (s) this.C = (r[d] >>> s - 1 & 1) === 1; v = r[d] >>> s; break; } // LSRS
      case 15: v = this.add(r[d], r[n], this.C ? 1 : 0); break; // ADCS
      case 16: v = this.sub(r[d], r[n], this.C ? 0 : 1); break; // SBCS
      case 17: this.flags(r[d] & r[n]); r[15] = pc + 2; return 1; // TST
      case 18: v = this.sub(0, r[n], 0); break; // RSBS
      case 19: this.flags(this.sub(r[d], r[n], 0)); r[15] = pc + 2; return 1; // CMP
      case 20: v = r[d] | r[n]; break;
      case 21: v = Math.imul(r[d], r[n]); break;
      case 22: v = r[d] & ~r[n]; break;
      case 23: v = ~r[n]; break;
      case 24: { const to = d | op >> 4 & 8, from = op >> 3 & 15; if (to === 15 || from === 15 || to === 13) return super.executeInstruction(); r[to] += r[from]; r[15] = pc + 2; return 1; }
      case 25: { const a = d | op >> 4 & 8, b = op >> 3 & 15; if (a === 15 || b === 15) return super.executeInstruction(); this.flags(this.sub(r[a], r[b], 0)); r[15] = pc + 2; return 1; }
      case 26: { const to = d | op >> 4 & 8, from = op >> 3 & 15; if (to === 15 || from === 15 || to === 13) return super.executeInstruction(); r[to] = r[from]; r[15] = pc + 2; return 1; }
      case 27: { const from = op >> 3 & 15, to = r[from]; if (op & 7 || from === 15 || to >>> 28 === 15) return super.executeInstruction(); r[15] = to & ~1; return 2; } // BX
      case 28: { const a = (pc + 4 & ~3) + imm8 * 4 - RAM; if (a >= RAM_BYTES) return super.executeInstruction(); r[t] = this.r32[a >> 2]; r[15] = pc + 2; return 2; } // LDR literal
      // Loads and stores. What is not in RAM, or not aligned, is for the original.
      case 29: return this.store(r[n] + r[m], 4, d, pc);
      case 30: return this.store(r[n] + r[m], 1, d, pc);
      case 31: return this.load(r[n] + r[m], 4, d, pc);
      case 32: return this.load(r[n] + r[m], 1, d, pc);
      case 33: return this.load(r[n] + r[m], 2, d, pc);
      case 34: cycles = this.load(r[n] + r[m], 2, d, pc); if (this.fast) r[d] = r[d] << 16 >> 16; return cycles;
      case 35: cycles = this.load(r[n] + r[m], 1, d, pc); if (this.fast) r[d] = r[d] << 24 >> 24; return cycles;
      case 36: return this.store(r[n] + imm5 * 4, 4, d, pc);
      case 37: return this.load(r[n] + imm5 * 4, 4, d, pc);
      case 38: return this.store(r[n] + imm5, 1, d, pc);
      case 39: return this.load(r[n] + imm5, 1, d, pc);
      case 40: return this.store(r[n] + imm5 * 2, 2, d, pc);
      case 41: return this.load(r[n] + imm5 * 2, 2, d, pc);
      case 42: return this.store(r[13] + imm8 * 4, 4, t, pc);
      case 43: return this.load(r[13] + imm8 * 4, 4, t, pc);
      case 44: r[t] = r[13] + imm8 * 4; r[15] = pc + 2; return 1;
      case 45: r[13] += (op & 127) * 4; r[15] = pc + 2; return 1;
      case 46: r[13] -= (op & 127) * 4; r[15] = pc + 2; return 1;
      case 47: r[d] = r[n] << 16 >> 16; r[15] = pc + 2; return 1;
      case 48: r[d] = r[n] << 24 >> 24; r[15] = pc + 2; return 1;
      case 49: r[d] = r[n] & 0xffff; r[15] = pc + 2; return 1;
      case 50: r[d] = r[n] & 0xff; r[15] = pc + 2; return 1;
      case 51: { // PUSH
        const list = imm8 | (op & 256 ? 1 << 14 : 0); let a = r[13] - 4 * COUNT[imm8] - (op & 256 ? 4 : 0) - RAM;
        if (a < 0 || r[13] - RAM > RAM_BYTES || a & 3 || a >= this.guardFrom - 64 && a < this.guardEnd) return super.executeInstruction();
        r[13] = a + RAM;
        for (let i = 0; i < 15; i++) if (list >> i & 1) { this.r32[a >> 2] = r[i]; a += 4; }
        r[15] = pc + 2; return 1 + COUNT[imm8];
      }
      case 52: { // POP
        let a = r[13] - RAM; const end = a + 4 * COUNT[imm8];
        if (a < 0 || end >= RAM_BYTES || a & 3 || op & 256 && this.r32[end >> 2] >>> 28 === 15) return super.executeInstruction();
        for (let i = 0; i < 8; i++) if (op >> i & 1) { r[i] = this.r32[a >> 2]; a += 4; }
        if (op & 256) { r[15] = this.r32[a >> 2] & ~1; r[13] = a + 4 + RAM; return 3 + COUNT[imm8]; }
        r[13] = a + RAM; r[15] = pc + 2; return 1 + COUNT[imm8];
      }
      case 53: case 54: { // STM, LDM
        let a = r[t] - RAM;
        if (a < 0 || a + 32 > RAM_BYTES || a & 3 || a + 32 > this.guardFrom && a < this.guardEnd) return super.executeInstruction();
        for (let i = 0; i < 8; i++) if (op >> i & 1) { if (op & 0x800) r[i] = this.r32[a >> 2]; else this.r32[a >> 2] = r[i]; a += 4; }
        if (!(op >> t & 1)) r[t] = a + RAM;
        r[15] = pc + 2; return 1 + COUNT[imm8];
      }
      case 57: { // BL
        const low = this.r16[at + 2 >> 1];
        if ((low & 0xd000) !== 0xd000) return super.executeInstruction();
        const s = op << 21 >> 31, i1 = ~(s ^ low >> 13) & 1, i2 = ~(s ^ low >> 11) & 1;
        r[14] = pc + 4 | 1; r[15] = pc + 4 + (s << 24 | i1 << 23 | i2 << 22 | (op & 1023) << 12 | (low & 2047) << 1); return 3;
      }
      case 55: // B with a condition
        if (!this.holds(op >> 8 & 15)) { if ((op >> 8 & 15) > 13) return super.executeInstruction(); r[15] = pc + 2; return 1; }
        r[15] = pc + 4 + (imm8 << 24 >> 23); return 2;
      case 56: r[15] = pc + 4 + (op << 21 >> 20); return 2; // B
      default: return super.executeInstruction();
    }
    this.flags(r[d] = v); r[15] = pc + 2;
    return cycles;
  }
  add(a, b, carry) { const sum = a + b + carry; this.C = sum > 0xffffffff; this.V = ((a ^ sum) & (b ^ sum)) < 0; return sum; }
  sub(a, b, borrow) { const rest = a - b - borrow; this.C = rest >= 0; this.V = ((a ^ b) & (a ^ rest)) < 0; return rest; }
  flags(v) { v |= 0; this.N = v < 0; this.Z = v === 0; }
  holds(condition) {
    switch (condition) {
      case 0: return this.Z; case 1: return !this.Z; case 2: return this.C; case 3: return !this.C;
      case 4: return this.N; case 5: return !this.N; case 6: return this.V; case 7: return !this.V;
      case 8: return this.C && !this.Z; case 9: return !this.C || this.Z;
      case 10: return this.N === this.V; case 11: return this.N !== this.V;
      case 12: return !this.Z && this.N === this.V; case 13: return this.Z || this.N !== this.V;
      default: return false;
    }
  }
  load(address, size, to, pc) {
    const a = (address >>> 0) - RAM;
    this.fast = a >= 0 && a < RAM_BYTES && !(a & size - 1);
    if (!this.fast) return super.executeInstruction();
    this.registers[to] = size === 4 ? this.r32[a >> 2] : size === 2 ? this.r16[a >> 1] : this.r8[a];
    this.registers[15] = pc + 2;
    return 2;
  }
  store(address, size, from, pc) {
    const a = (address >>> 0) - RAM, v = this.registers[from];
    if (a < 0 || a >= RAM_BYTES || a & size - 1 || a >= this.guardFrom && a < this.guardEnd) return super.executeInstruction();
    if (size === 4) this.r32[a >> 2] = v; else if (size === 2) this.r16[a >> 1] = v; else this.r8[a] = v;
    this.registers[15] = pc + 2;
    return 2;
  }
}
FastCore.prototype.guardFrom = FastCore.prototype.guardEnd = 0;

// Random instructions in random states must do the same as the original's.
if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const { RP2040 } = await import('./node_modules/rp2040js/dist/esm/rp2040.js');
  const rp = new RP2040(), one = new FastCore(rp), two = new CortexM0Core(rp), random = () => Math.random() * 2 ** 32 >>> 0;
  const ram = rp.sram, view = rp.sramView, before = new Uint8Array(256), EDGES = [0, 1, 0x7fffffff, 0x80000000, 0xffffffff];
  one.attach(); rp.logger = { debug() {}, info() {}, warn() {}, error() {} };
  const state = (c, start) => [...c.registers].map((v, i) => i === 15 ? v - start : v).concat(c.N, c.Z, c.C, c.V).join(' ');
  let tried = 0, wrong = 0, ownWay = 0;
  for (let op = 0; op < 65536; op++) {
    if (op >> 11 === 0b11101 || op >> 11 === 0b11111 || op >> 8 === 0b11011111 || op >> 1 === 0b101101100110001 || op >> 8 === 0b10111111) continue;
    for (let round = 0; round < 6; round++) {
      const start = RAM + 0x8000;
      for (let i = 0; i < 256; i++) ram[0x4000 + i] = before[i] = random();
      for (let i = 0; i < 15; i++) one.registers[i] = random() & 3 ? RAM + 0x4000 + (random() & 63) * 4 : random() & 1 ? EDGES[random() % 5] : random() & 0x1ff;
      one.registers[13] = RAM + 0x4040; one.registers[15] = start;
      if (op >> 9 === 0b0101 && random() & 1) one.registers[op >> 6 & 7] = random() & 60;
      for (const flag of 'NZCV') { one[flag] = two[flag] = !!(random() & 1); }
      two.registers.set(one.registers); view.setUint16(0x8000, op, true); view.setUint16(0x8002, op >> 11 === 0b11110 ? random() | 0xd000 : 0xbf00, true);
      const cycles = two.executeInstruction(), want = `${state(two, start)} ${cycles} ${[...ram.subarray(0x4000, 0x4100)]}`;
      ram.set(before, 0x4000); view.setUint16(0x8000, op, true);
      const original = CortexM0Core.prototype.executeInstruction; let used = false;
      CortexM0Core.prototype.executeInstruction = function () { used = true; return original.call(this); };
      const spent = one.executeInstruction(), got = `${state(one, start)} ${spent} ${[...ram.subarray(0x4000, 0x4100)]}`;
      CortexM0Core.prototype.executeInstruction = original;
      tried++; if (!used) ownWay++;
      if (got !== want && wrong++ < 10) console.log(`FAIL  ${op.toString(2).padStart(16, '0')}\n  ${got.slice(0, 200)}\n  ${want.slice(0, 200)}`);
    }
  }
  console.log(`${wrong ? `${wrong} WRONG` : 'ok'}: ${tried} instructions, ${(100 * ownWay / tried).toFixed(0)}% on the fast path`);
  process.exit(wrong ? 1 : 0);
}
