//! One USB device with a serial console and a MIDI port. Descriptors, buffer sizes and flow
//! control are those of the C++ firmware, so the PC sees the same device.
use core::fmt;

use rp2040_hal::{clocks::UsbClock, pac, usb::UsbBus};
use usb_device::{
    bus::{StringIndex, UsbBusAllocator},
    class::{ControlIn, ControlOut, UsbClass},
    control::{Recipient, Request, RequestType},
    descriptor::lang_id::LangID,
    device::{StringDescriptors, UsbDevice, UsbDeviceBuilder, UsbDeviceState, UsbRev, UsbVidPid},
    endpoint::{Endpoint, EndpointAddress, EndpointDirection, EndpointType, In, Out},
};

use crate::{TakeOnce, time};

type Packet = [u8; 4];
const PACKET_BYTES: usize = 64;

// pid.codes test ID: fine for a one-off instrument, not for distribution.
const IDENTITY: UsbVidPid = UsbVidPid(0x1209, 0x0001);
const MAKER: &str = "pico-piano";
const PRODUCT: &str = "MT-68 Piano";
const CONSOLE: &str = "MT-68 Console";
const PRODUCT_STRING: u8 = 2; // numbered by usb-device
const CONSOLE_STRING: u8 = 4; // the first number after its own

const NOTIFY_IN: u8 = 0x81;
const CONSOLE_OUT: u8 = 0x02;
const CONSOLE_IN: u8 = 0x82;
const MIDI_OUT: u8 = 0x03;
const MIDI_IN: u8 = 0x83;

const CONFIGURATION_BYTES: usize = 167;
#[rustfmt::skip]
static CONFIGURATION: [u8; CONFIGURATION_BYTES] = [
    // Configuration: 4 interfaces, powered by the bus, 250 mA
    9, 2, CONFIGURATION_BYTES as u8, 0, 4, 1, 0, 0x80, 125,
    // Interfaces 0 and 1 belong together: a serial port
    8, 11, 0, 2, 2, 2, 0, 0,
    9, 4, 0, 0, 1, 2, 2, 0, CONSOLE_STRING,
    5, 0x24, 0, 0x20, 0x01,
    5, 0x24, 1, 0, 1,
    4, 0x24, 2, 6,
    5, 0x24, 6, 0, 1,
    7, 5, NOTIFY_IN, 3, 8, 0, 16,
    9, 4, 1, 0, 2, 10, 0, 0, 0,
    7, 5, CONSOLE_OUT, 2, 64, 0, 0,
    7, 5, CONSOLE_IN, 2, 64, 0, 0,
    // Interface 2: audio control, which MIDI requires
    9, 4, 2, 0, 0, 1, 1, 0, PRODUCT_STRING,
    9, 0x24, 1, 0x00, 0x01, 9, 0, 1, 3,
    // Interface 3: MIDI, one cable each way, with its four "jacks"
    9, 4, 3, 0, 2, 1, 3, 0, 0,
    7, 0x24, 1, 0x00, 0x01, 65, 0,
    6, 0x24, 2, 1, 1, 0,
    6, 0x24, 2, 2, 2, 0,
    9, 0x24, 3, 1, 3, 1, 2, 1, 0,
    9, 0x24, 3, 2, 4, 1, 1, 1, 0,
    9, 5, MIDI_OUT, 2, 64, 0, 0, 0, 0,
    5, 0x25, 1, 1, 1,
    9, 5, MIDI_IN, 2, 64, 0, 0, 0, 0,
    5, 0x25, 1, 1, 3,
];

pub struct UsbParts {
    pub(crate) registers: pac::USBCTRL_REGS,
    pub(crate) memory: pac::USBCTRL_DPRAM,
    pub(crate) clock: UsbClock,
    pub(crate) resets: pac::RESETS,
}

pub struct Usb {
    device: UsbDevice<'static, UsbBus>,
    port: Port,
}

impl Usb {
    /// Appears on the bus. From then on `poll` must be called often. The serial number is shown
    /// in hexadecimal.
    pub fn start(parts: UsbParts, serial_number: [u8; 8]) -> Self {
        static BUS: TakeOnce<Option<UsbBusAllocator<UsbBus>>> = TakeOnce::new(None);
        static SERIAL: TakeOnce<[u8; 16]> = TakeOnce::new([0; 16]);

        let UsbParts { registers, memory, clock, mut resets } = parts;
        // The board has no wire to sense the cable, but it has no other power either.
        let bus =
            BUS.take().insert(UsbBusAllocator::new(UsbBus::new(registers, memory, clock, true, &mut resets)));
        let digits = SERIAL.take();
        for (pair, byte) in digits.as_chunks_mut::<2>().0.iter_mut().zip(serial_number) {
            pair[0] = b"0123456789ABCDEF"[usize::from(byte >> 4)];
            pair[1] = b"0123456789ABCDEF"[usize::from(byte & 15)];
        }
        let serial = core::str::from_utf8(digits).expect("hexadecimal digits");

        let port = Port::new(bus);
        let device = UsbDeviceBuilder::new(bus, IDENTITY)
            .strings(&[StringDescriptors::new(LangID::EN_US)
                .manufacturer(MAKER)
                .product(PRODUCT)
                .serial_number(serial)])
            .expect("one language")
            .composite_with_iads()
            .usb_rev(UsbRev::Usb200)
            .device_release(0x0100)
            .max_packet_size_0(64)
            .expect("a valid size")
            .build();
        Self { device, port }
    }

    /// Does all the work of the port. Call from the main loop.
    pub fn poll(&mut self) {
        self.port.frame.watch();
        self.device.poll(&mut [&mut self.port]);
        match self.device.state() {
            UsbDeviceState::Configured => self.port.configured = true,
            UsbDeviceState::Suspend => {} // the PC sleeps, and nothing else has changed
            UsbDeviceState::Default | UsbDeviceState::Addressed => self.port.configured = false,
        }
        self.port.send_console();
        self.port.send_midi();
        if self.port.bootloader_at.is_some_and(|at| time::now_us().wrapping_sub(at) as i32 >= 0) {
            crate::bootloader();
        }
    }

    /// True once the PC has set the device up.
    pub fn mounted(&self) -> bool {
        self.port.configured
    }

    /// True while the PC has the device set up and is not asleep.
    pub fn awake(&self) -> bool {
        self.port.configured && self.device.state() == UsbDeviceState::Configured
    }

    /// True if a program on the PC has the console open.
    pub fn console_open(&self) -> bool {
        self.port.configured && self.port.open
    }

    /// Bytes typed into the console, up to 64 at a time. The PC waits while none are taken.
    pub fn read_console<'a>(&mut self, buffer: &'a mut [u8; PACKET_BYTES]) -> &'a [u8] {
        let count = if self.port.configured { self.port.console_out.read(buffer).unwrap_or(0) } else { 0 };
        &buffer[..count]
    }

    /// Writes to the console without waiting. What does not fit is lost.
    pub fn print(&mut self, text: fmt::Arguments) {
        let _ = fmt::write(&mut self.port.console_waiting, text); // it never fails
        self.port.send_console();
    }

    /// Room for this many more bytes of console output.
    pub fn console_room(&self) -> usize {
        ConsoleQueue::SIZE - self.port.console_waiting.count
    }

    /// MIDI messages handed to the PC so far.
    pub fn midi_sent(&self) -> u32 {
        self.port.midi_sent
    }

    /// The next MIDI message from the PC, as a USB-MIDI packet.
    pub fn read_midi(&mut self) -> Option<Packet> {
        self.port.read_midi()
    }

    /// Queues a MIDI message for the PC. False if there is no room now.
    pub fn send_midi(&mut self, packet: Packet) -> bool {
        self.port.queue_midi(packet)
    }
}

/// Console output on its way to the PC.
struct ConsoleQueue {
    bytes: [u8; Self::SIZE],
    first: usize,
    count: usize,
    /// Nobody listens: keep the newest text instead of the oldest.
    overwrite: bool,
}

impl ConsoleQueue {
    const SIZE: usize = 1024;

    fn clear(&mut self) {
        (self.first, self.count, self.overwrite) = (0, 0, true);
    }
    /// The next stretch to send.
    fn front(&self) -> &[u8] {
        let end = (self.first + self.count.min(PACKET_BYTES)).min(Self::SIZE);
        &self.bytes[self.first..end]
    }
    fn remove(&mut self, count: usize) {
        self.first = (self.first + count) % Self::SIZE;
        self.count -= count;
    }
}

impl fmt::Write for ConsoleQueue {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        for &byte in text.as_bytes() {
            if self.count == Self::SIZE {
                if !self.overwrite {
                    break;
                }
                self.remove(1);
            }
            self.bytes[(self.first + self.count) % Self::SIZE] = byte;
            self.count += 1;
        }
        Ok(())
    }
}

/// Where we are in the PC's one-millisecond frames.
///
/// Fault E15 of the chip: behind some hubs, a packet fetched at the very end of a frame can leave the
/// USB side stuck for good. So nothing new is offered then, as in the Pico SDK.
struct Frame {
    number: u16,
    /// The frame began between these two times.
    after_us: u32,
    before_us: u32,
    looked_us: u32,
}

impl Frame {
    fn watch(&mut self) {
        // SAFETY: a register that only tells the frame number.
        let number = unsafe { &*pac::USBCTRL_REGS::ptr() }.sof_rd().read().count().bits();
        let now_us = time::now_us();
        if number != self.number {
            self.number = number;
            self.after_us = self.looked_us;
            self.before_us = now_us;
        }
        self.looked_us = now_us;
    }
    /// Too late in this frame to offer a packet. Without frames, as when the PC sleeps, never.
    fn ending(&mut self) -> bool {
        self.watch();
        let now_us = self.looked_us;
        now_us.wrapping_sub(self.after_us) >= 800 && now_us.wrapping_sub(self.before_us) <= 998
    }
}

/// The endpoints and their buffers.
struct Port {
    _notify: Endpoint<'static, UsbBus, In>, // required, never used
    console_out: Endpoint<'static, UsbBus, Out>,
    console_in: Endpoint<'static, UsbBus, In>,
    midi_out: Endpoint<'static, UsbBus, Out>,
    midi_in: Endpoint<'static, UsbBus, In>,
    configured: bool,
    /// The program on the PC is there (it "raised DTR").
    open: bool,
    line_coding: [u8; 7],
    bootloader_at: Option<u32>,
    console_waiting: ConsoleQueue,
    /// The last packet was full, so the PC may still expect more.
    unfinished: bool,
    midi_unfinished: bool,
    /// When the PC last took a packet, or could have.
    midi_taken_us: u32,
    /// No program listens. Taking no more lets `MidiOut` send just the difference once one does.
    midi_ignored: bool,
    frame: Frame,
    midi_waiting: [Packet; Self::MIDI_QUEUE],
    midi_count: usize,
    midi_sent: u32,
    midi_read: [u8; PACKET_BYTES],
    midi_read_at: usize,
    midi_read_end: usize,
}

impl Port {
    const MIDI_QUEUE: usize = 32;
    const LINE_CODING: [u8; 7] = [0x00, 0xC2, 0x01, 0x00, 0, 0, 8]; // 115200 baud, 8N1

    fn new(bus: &'static UsbBusAllocator<UsbBus>) -> Self {
        fn endpoint<D: EndpointDirection>(
            bus: &'static UsbBusAllocator<UsbBus>,
            address: u8,
            kind: EndpointType,
            size: u16,
        ) -> Endpoint<'static, UsbBus, D> {
            bus.alloc(Some(address.into()), kind, size, 0).expect("a free endpoint")
        }
        let console_string: u8 = bus.string().into();
        assert!(console_string == CONSOLE_STRING);
        Self {
            _notify: endpoint(bus, NOTIFY_IN, EndpointType::Interrupt, 8),
            console_out: endpoint(bus, CONSOLE_OUT, EndpointType::Bulk, 64),
            console_in: endpoint(bus, CONSOLE_IN, EndpointType::Bulk, 64),
            midi_out: endpoint(bus, MIDI_OUT, EndpointType::Bulk, 64),
            midi_in: endpoint(bus, MIDI_IN, EndpointType::Bulk, 64),
            configured: false,
            open: false,
            line_coding: Self::LINE_CODING,
            bootloader_at: None,
            console_waiting: ConsoleQueue {
                bytes: [0; ConsoleQueue::SIZE],
                first: 0,
                count: 0,
                overwrite: true,
            },
            unfinished: false,
            midi_unfinished: false,
            midi_taken_us: 0,
            midi_ignored: false,
            frame: Frame { number: 0, after_us: 0, before_us: 0, looked_us: 0 },
            midi_waiting: [[0; 4]; Self::MIDI_QUEUE],
            midi_count: 0,
            midi_sent: 0,
            midi_read: [0; PACKET_BYTES],
            midi_read_at: 0,
            midi_read_end: 0,
        }
    }

    // Writing fails while the previous packet has not been fetched. Then the next poll tries again.
    fn send_console(&mut self) {
        let nothing = self.console_waiting.count == 0 && !self.unfinished;
        if !self.configured || nothing || self.frame.ending() {
            return;
        }
        let text = self.console_waiting.front();
        if text.is_empty() {
            if self.console_in.write(&[]).is_ok() {
                self.unfinished = false;
            }
        } else if let Ok(sent) = self.console_in.write(text) {
            self.unfinished = sent == PACKET_BYTES;
            self.console_waiting.remove(sent);
        }
    }

    fn queue_midi(&mut self, packet: Packet) -> bool {
        if !self.configured || self.midi_ignored || self.midi_count == Self::MIDI_QUEUE {
            return false;
        }
        self.midi_waiting[self.midi_count] = packet;
        self.midi_count += 1;
        self.send_midi();
        true
    }

    fn send_midi(&mut self) {
        const PATIENCE_US: u32 = 50_000;
        let count = self.midi_count.min(PACKET_BYTES / 4);
        let nothing = count == 0 && !self.midi_unfinished;
        let now_us = time::now_us();
        if nothing {
            self.midi_taken_us = now_us;
        }
        if !self.configured || nothing || self.frame.ending() {
            return;
        }
        if self.midi_in.write(self.midi_waiting[..count].as_flattened()).is_err() {
            self.midi_ignored |= now_us.wrapping_sub(self.midi_taken_us) > PATIENCE_US;
        } else {
            self.midi_taken_us = now_us;
            self.midi_ignored = false;
            self.midi_unfinished = count == PACKET_BYTES / 4;
            self.midi_waiting.copy_within(count..self.midi_count, 0);
            self.midi_count -= count;
            self.midi_sent += count as u32;
        }
    }

    fn read_midi(&mut self) -> Option<Packet> {
        if self.midi_read_at + 4 > self.midi_read_end {
            if !self.configured {
                return None;
            }
            self.midi_read_at = 0;
            self.midi_read_end = self.midi_out.read(&mut self.midi_read).unwrap_or(0);
        }
        let packet = self.midi_read[self.midi_read_at..self.midi_read_end].first_chunk().copied()?;
        self.midi_read_at += 4;
        Some(packet)
    }
}

/// Both ends number packets 0, 1, 0, 1... and drop a repeated number. When the PC starts again at
/// 0, so must we. The driver only does that when the whole bus is reset.
fn restart_numbering(address: EndpointAddress) {
    // SAFETY: called while handling a control request, when nothing else touches these.
    let memory = unsafe { &*pac::USBCTRL_DPRAM::ptr() };
    let control = memory.ep_buffer_control(address.index() * 2 + usize::from(address.is_out()));
    if control.read().available_0().bit_is_set() {
        // A packet that waits to be fetched, or room that waits for one: becomes number 0.
        control.modify(|_, w| w.available_0().clear_bit());
        control.modify(|_, w| w.pid_0().clear_bit());
        crate::cortex_m::asm::delay(12); // the USB side runs on a slower clock
        control.modify(|_, w| w.available_0().set_bit());
    } else {
        // Flipped before the next packet.
        control.modify(|_, w| w.pid_0().set_bit());
    }
}

impl UsbClass<UsbBus> for Port {
    fn reset(&mut self) {
        self.configured = false;
        self.open = false;
        self.console_waiting.clear();
        self.unfinished = false;
        self.midi_unfinished = false;
        self.midi_ignored = false;
        self.midi_count = 0;
        self.midi_read_at = 0;
        self.midi_read_end = 0;
    }

    fn get_string(&self, index: StringIndex, _: LangID) -> Option<&str> {
        (u8::from(index) == CONSOLE_STRING).then_some(CONSOLE)
    }

    fn control_in(&mut self, transfer: ControlIn<UsbBus>) {
        const CONFIGURATION_DESCRIPTOR: u8 = 2;
        const GET_LINE_CODING: u8 = 0x21;
        let request = *transfer.request();
        // An error here means that the PC gave up on the request, and it will ask again.
        let _ = match (request.request_type, request.recipient, request.request) {
            (RequestType::Standard, Recipient::Device, Request::GET_DESCRIPTOR)
                if request.descriptor_type_index().0 == CONFIGURATION_DESCRIPTOR =>
            {
                transfer.accept_with_static(&CONFIGURATION)
            }
            (RequestType::Class, Recipient::Interface, GET_LINE_CODING) if request.index == 0 => {
                transfer.accept_with(&self.line_coding)
            }
            _ => Ok(()), // not ours
        };
    }

    fn control_out(&mut self, transfer: ControlOut<UsbBus>) {
        const SET_LINE_CODING: u8 = 0x20;
        const SET_CONTROL_LINE_STATE: u8 = 0x22;
        const SEND_BREAK: u8 = 0x23;
        let request = *transfer.request();
        match (request.request_type, request.recipient, request.request) {
            (RequestType::Class, Recipient::Interface, SET_LINE_CODING) if request.index == 0 => {
                if let Ok(coding) = <[u8; 7]>::try_from(transfer.data()) {
                    self.line_coding = coding;
                    // Opening the port at 1200 baud asks for the bootloader (scripts/flash.ps1).
                    if coding[..4] == 1200u32.to_le_bytes() {
                        const TIME_TO_ANSWER_US: u32 = 2_000;
                        self.bootloader_at = Some(time::now_us().wrapping_add(TIME_TO_ANSWER_US));
                    }
                    let _ = transfer.accept();
                } else {
                    let _ = transfer.reject();
                }
            }
            (RequestType::Class, Recipient::Interface, SET_CONTROL_LINE_STATE) if request.index == 0 => {
                self.open = request.value & 1 != 0;
                self.console_waiting.overwrite = !self.open;
                let _ = transfer.accept();
            }
            (RequestType::Class, Recipient::Interface, SEND_BREAK) if request.index == 0 => {
                let _ = transfer.accept();
            }
            // For these two, usb-device does the rest.
            (RequestType::Standard, Recipient::Device, Request::SET_CONFIGURATION) => {
                for address in [NOTIFY_IN, CONSOLE_OUT, CONSOLE_IN, MIDI_OUT, MIDI_IN] {
                    restart_numbering(address.into());
                }
            }
            (RequestType::Standard, Recipient::Endpoint, Request::CLEAR_FEATURE) => {
                let address = request.index as u8;
                if [NOTIFY_IN, CONSOLE_OUT, CONSOLE_IN, MIDI_OUT, MIDI_IN].contains(&address) {
                    restart_numbering(address.into());
                }
            }
            _ => {}
        }
    }
}
