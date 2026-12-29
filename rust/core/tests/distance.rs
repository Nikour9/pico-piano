//! The sensor driver against a pretend sensor that can be unplugged, jammed or go quiet.

use std::cell::RefCell;
use std::pin::Pin;

use pico_piano_core::vl53l0x::{Bus, BusState, DistanceReading, MAX_TRANSFER, Vl53l0x};

struct FakeSensor {
    regs: [[u8; 256]; 8],
    page: usize,
    plugged: bool,
    jammed: bool,
    quiet: bool,
    measuring: bool,
    longest: usize,
    now: u32,
    done_at: u32,
    next_result: u32,
    mm: u16,
    out: Vec<u8>,
    ins: usize,
    sent: Vec<Vec<u8>>,
    status: u8,
}

impl FakeSensor {
    fn put(&mut self, reg: u8, v: u8) {
        if reg == 0xFF {
            self.page = usize::from(v & 7);
            return;
        }
        self.regs[self.page][usize::from(reg)] = v;
        match (self.page, reg) {
            (0, 0x00) => {
                self.measuring = v == 2;
                if v & 1 != 0 {
                    self.regs[0][0x13] = 7;
                }
                self.next_result = self.now + 20_000;
            }
            (0, 0x0B) => self.regs[0][0x13] = 0,
            (0, 0xBF) if v == 0 => self.measuring = false,
            (7, 0x83) => self.regs[7][0x83] = 1,
            _ => {}
        }
    }
}

struct Wire<'a>(&'a RefCell<FakeSensor>);

impl Bus for Wire<'_> {
    fn start(&mut self, out: &[u8], in_count: usize) {
        let mut s = self.0.borrow_mut();
        s.longest = s.longest.max(out.len() + in_count);
        s.done_at = s.now + (out.len() + in_count + 1) as u32 * 90;
        s.out = out.to_vec();
        s.sent.push(out.to_vec());
        s.ins = in_count;
    }
    fn poll(&mut self, input: &mut [u8; MAX_TRANSFER]) -> BusState {
        let s = &mut *self.0.borrow_mut();
        if s.jammed || s.now < s.done_at {
            return BusState::Busy;
        }
        if !s.plugged {
            return BusState::Failed;
        }
        s.regs[0][0xC0] = 0xEE;
        s.regs[7][0x92] = 0x85; // five cells, from the second group
        if s.ins == 6 {
            s.regs[0][0xB0..0xB6].fill(0xFF);
        }
        if s.measuring && !s.quiet && s.now >= s.next_result {
            s.next_result = s.now + 20_000;
            s.regs[0][0x13] = 4;
            s.regs[0][0x14] = s.status << 3;
            s.regs[0][0x1E..0x20].copy_from_slice(&s.mm.to_be_bytes());
        }
        let out = std::mem::take(&mut s.out);
        for (i, byte) in input.iter_mut().take(s.ins).enumerate() {
            *byte = s.regs[s.page][usize::from(out[0]) + i];
        }
        for (i, &byte) in out[1..].iter().enumerate() {
            s.put(out[0].wrapping_add(i as u8), byte);
        }
        BusState::Done
    }
    fn unjam(&mut self) {}
}

struct Rig<'a> {
    sensor: &'a RefCell<FakeSensor>,
    driver: &'a Vl53l0x<Wire<'a>>,
    script: Pin<Box<dyn Future<Output = ()> + 'a>>,
    readings: u32,
    last: DistanceReading,
}

impl Rig<'static> {
    fn new() -> Self {
        let sensor = Box::leak(Box::new(RefCell::new(FakeSensor {
            regs: [[0; 256]; 8],
            page: 0,
            plugged: true,
            jammed: false,
            quiet: false,
            measuring: false,
            longest: 0,
            now: 0,
            done_at: 0,
            next_result: 0,
            mm: 250,
            out: Vec::new(),
            ins: 0,
            sent: Vec::new(),
            status: 11,
        })));
        sensor.borrow_mut().regs[1][0x91] = 0x3C; // each sensor has its own value here
        let driver = Box::leak(Box::new(Vl53l0x::new(Wire(sensor))));
        Self { sensor, driver, script: Box::pin(driver.script()), readings: 0, last: Default::default() }
    }
    fn run(&mut self, seconds: f64) {
        for _ in 0..(seconds * 1e6 / 50.0).round() as u32 {
            let now = self.sensor.borrow().now + 50;
            self.sensor.borrow_mut().now = now;
            self.driver.update(self.script.as_mut(), now);
            if let Some(reading) = self.driver.take() {
                self.last = reading;
                self.readings += 1;
            }
        }
    }
}

#[test]
fn starts_and_measures() {
    let mut r = Rig::new();
    r.run(0.5);
    assert!(r.driver.ready());
    assert_eq!((r.driver.errors(), r.driver.restarts()), (0, 0));
    assert!(r.last.valid && r.last.mm == 250);
    assert!(r.sensor.borrow().longest <= MAX_TRANSFER);
    assert_eq!(r.sensor.borrow().regs[0][0xB1..0xB3], [0xF0, 0x01]); // cells 12 to 16
    r.readings = 0;
    r.run(1.0);
    println!("{} readings in 1 s", r.readings);
    assert!(r.readings >= 40);
}

fn survives(set_fault: impl Fn(&mut FakeSensor, bool)) {
    let mut r = Rig::new();
    r.run(0.5);
    set_fault(&mut r.sensor.borrow_mut(), true);
    r.run(3.0);
    assert!(!r.driver.ready());
    r.readings = 0;
    r.run(1.0);
    assert_eq!(r.readings, 0);
    set_fault(&mut r.sensor.borrow_mut(), false);
    r.run(1.5);
    assert!(r.driver.ready());
    assert!(r.readings > 10 && r.last.mm == 250);
}

#[test]
fn survives_being_unplugged() {
    survives(|s, fault| s.plugged = !fault);
}
#[test]
fn survives_a_jammed_bus() {
    survives(|s, fault| s.jammed = fault);
}
#[test]
fn survives_silence() {
    survives(|s, fault| s.quiet = fault);
}

#[test]
fn starts_late() {
    let mut r = Rig::new();
    r.sensor.borrow_mut().plugged = false;
    r.run(3.0);
    assert!(!r.driver.ready() && r.driver.restarts() > 2);
    r.sensor.borrow_mut().plugged = true;
    r.run(1.5);
    assert!(r.driver.ready());
}

#[test]
fn one_bad_transfer_is_only_a_hiccup() {
    let mut r = Rig::new();
    r.run(0.5);
    for hiccup in 1..=10 {
        r.sensor.borrow_mut().plugged = false;
        while r.driver.errors() < hiccup {
            r.run(0.00005);
        }
        r.sensor.borrow_mut().plugged = true;
        r.run(0.1);
    }
    assert!(r.driver.errors() == 10 && r.driver.restarts() == 0 && r.driver.ready());
}

/// The set-up is a recipe by the sensor's maker that nobody can check by reading. This is the conversation
/// that works on the real sensor. If you change it on purpose, try it there and then put in the new sum.
#[test]
fn set_up_is_the_one_tried_on_the_real_sensor() {
    let mut r = Rig::new();
    while !r.sensor.borrow().measuring {
        r.run(0.0001);
    }
    let sent = std::mem::take(&mut r.sensor.borrow_mut().sent);
    let sum = sent
        .iter()
        .flatten()
        .fold(0u32, |sum, &b| sum.rotate_left(5) ^ u32::from(b).wrapping_mul(0x9E37_79B9));
    assert_eq!((sent.len(), sum), (158, 0xE52F_2C46));
}

#[test]
fn a_reading_without_a_target_is_marked() {
    let mut r = Rig::new();
    r.run(0.5);
    r.sensor.borrow_mut().status = 6; // "no target", with a distance all the same
    r.sensor.borrow_mut().regs[0][0x1A..0x1C].copy_from_slice(&300u16.to_be_bytes());
    r.run(0.1);
    assert_eq!((r.last.valid, r.last.status, r.last.signal), (false, 6, 300));
}

/// The wires fail for a moment, but not the power: whatever was switched over in the sensor stays so.
#[test]
fn a_fault_at_any_moment_of_the_set_up_is_survived() {
    for half_ms in 0..160 {
        let mut r = Rig::new();
        r.run(f64::from(half_ms) * 0.0005);
        r.sensor.borrow_mut().plugged = false;
        r.run(0.002);
        r.sensor.borrow_mut().plugged = true;
        r.run(1.5);
        assert!(r.driver.ready() && r.last.mm == 250, "dead after a fault at {half_ms} half milliseconds");
    }
}
