//! PS/2 controller (i8042), scancode set 1 keyboard and PS/2 mouse decoding.
//!
//! [`I8042`] drives the legacy controller through [`PortIo`] ports `0x60`
//! (data) and `0x64` (status/command): bounded waits on the input/output buffer
//! flags, controller self-test, port tests, configuration byte update and
//! keyboard/mouse enabling. [`Ps2Keyboard`] translates scancode set 1
//! (including `0xE0` extended and `0xE1` pause prefixes) into neutral key
//! press/release edges. [`Ps2Mouse`] decodes 3-byte (or IntelliMouse 4-byte
//! wheel) packets into button edges and relative motion events using the
//! neutral `kernel_gfx::input` code space.
//!
//! The kernel adapter publishes the generated events through the neutral input
//! queue; this module has no dependency on `kernel` and only uses the neutral
//! input code vocabulary from `kernel-gfx`.

use crate::driver::PortIo;
use crate::input::extra_key;
use kernel_gfx::input::{EventType, button, key, rel};

/// PS/2 data port.
pub const PS2_DATA_PORT: u16 = 0x60;
/// PS/2 status/command port.
pub const PS2_STATUS_PORT: u16 = 0x64;
/// Maximum status polls for one controller transfer.
pub const PS2_TIMEOUT_POLLS: u32 = 100_000;

/// Controller status register bits.
pub mod status {
    pub const OUTPUT_FULL: u8 = 1 << 0;
    pub const INPUT_FULL: u8 = 1 << 1;
    pub const SYSTEM_FLAG: u8 = 1 << 2;
    pub const COMMAND: u8 = 1 << 3;
    pub const INHIBIT: u8 = 1 << 4;
    pub const AUX_DATA: u8 = 1 << 5;
    pub const TIMEOUT: u8 = 1 << 6;
    pub const PARITY: u8 = 1 << 7;
}

/// Controller commands written to [`PS2_STATUS_PORT`].
pub mod command {
    pub const READ_CONFIG: u8 = 0x20;
    pub const WRITE_CONFIG: u8 = 0x60;
    pub const DISABLE_AUX: u8 = 0xa7;
    pub const ENABLE_AUX: u8 = 0xa8;
    pub const SELF_TEST: u8 = 0xaa;
    pub const TEST_AUX: u8 = 0xa9;
    pub const TEST_PORT1: u8 = 0xab;
    pub const DISABLE_PORT1: u8 = 0xad;
    pub const ENABLE_PORT1: u8 = 0xae;
    pub const WRITE_AUX: u8 = 0xd4;
}

/// Configuration byte bits.
pub mod config {
    pub const PORT1_IRQ: u8 = 1 << 0;
    pub const PORT2_IRQ: u8 = 1 << 1;
    pub const SYSTEM_POST: u8 = 1 << 2;
    pub const PORT1_CLOCK_DISABLE: u8 = 1 << 4;
    pub const PORT2_CLOCK_DISABLE: u8 = 1 << 5;
    pub const TRANSLATE: u8 = 1 << 6;
}

/// Controller self-test success byte.
pub const SELF_TEST_OK: u8 = 0x55;
/// Device commands.
pub const DEVICE_ENABLE_STREAMING: u8 = 0xf4;
pub const DEVICE_DISABLE_STREAMING: u8 = 0xf5;
pub const DEVICE_RESET: u8 = 0xff;
pub const DEVICE_SET_SAMPLE_RATE: u8 = 0xf3;
pub const DEVICE_GET_DEVICE_ID: u8 = 0xf2;

/// Errors reported by the i8042 driver.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ps2Error {
    /// Controller buffer handshake timed out.
    Timeout,
    /// Controller self-test or port test failed.
    SelfTestFailed,
    /// Unexpected status flag (timeout/parity) or invalid response.
    Protocol,
}

impl From<Ps2Error> for kernel_core::KernelError {
    fn from(error: Ps2Error) -> Self {
        match error {
            Ps2Error::Timeout => kernel_core::KernelError::Timeout,
            Ps2Error::SelfTestFailed => kernel_core::KernelError::Io,
            Ps2Error::Protocol => kernel_core::KernelError::Io,
        }
    }
}

/// Discovered controller state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct I8042Info {
    pub config: u8,
    pub keyboard: bool,
    pub mouse: bool,
}

/// Legacy i8042 controller driver.
pub struct I8042<P: PortIo> {
    io: P,
    timeout_polls: u32,
}

impl<P: PortIo> I8042<P> {
    /// Bind the controller driver to a port backend.
    pub const fn new(io: P) -> Self {
        Self {
            io,
            timeout_polls: PS2_TIMEOUT_POLLS,
        }
    }

    /// Override the handshake poll budget (host tests use a small bound).
    pub const fn with_timeout(mut self, polls: u32) -> Self {
        self.timeout_polls = polls;
        self
    }

    /// Borrow the underlying port backend.
    pub const fn io(&self) -> &P {
        &self.io
    }

    /// Release the port backend.
    pub fn into_io(self) -> P {
        self.io
    }

    /// Read the controller status byte.
    pub fn status(&mut self) -> u8 {
        self.io.inb(PS2_STATUS_PORT)
    }

    fn wait_input_empty(&mut self) -> Result<(), Ps2Error> {
        for _ in 0..self.timeout_polls {
            if self.status() & status::INPUT_FULL == 0 {
                return Ok(());
            }
        }
        Err(Ps2Error::Timeout)
    }

    fn wait_output_full(&mut self) -> Result<u8, Ps2Error> {
        for _ in 0..self.timeout_polls {
            let status = self.status();
            if status & (status::TIMEOUT | status::PARITY) != 0 {
                return Err(Ps2Error::Protocol);
            }
            if status & status::OUTPUT_FULL != 0 {
                return Ok(self.io.inb(PS2_DATA_PORT));
            }
        }
        Err(Ps2Error::Timeout)
    }

    fn write_command(&mut self, byte: u8) -> Result<(), Ps2Error> {
        self.wait_input_empty()?;
        self.io.outb(PS2_STATUS_PORT, byte);
        Ok(())
    }

    fn write_data(&mut self, byte: u8) -> Result<(), Ps2Error> {
        self.wait_input_empty()?;
        self.io.outb(PS2_DATA_PORT, byte);
        Ok(())
    }

    /// Discard any pending controller output bytes.
    pub fn flush_output(&mut self) -> u8 {
        let mut count = 0u8;
        while self.status() & status::OUTPUT_FULL != 0 && count < 32 {
            let _ = self.io.inb(PS2_DATA_PORT);
            count += 1;
        }
        count
    }

    /// Pop one completed controller output byte if present.
    ///
    /// Returns `(from_aux_port, byte)`. Timed-out or parity-errored bytes are
    /// discarded. Used by the kernel polling adapter for keyboard and mouse.
    pub fn read_output(&mut self) -> Option<(bool, u8)> {
        let status = self.status();
        if status & status::OUTPUT_FULL == 0 {
            return None;
        }
        let aux = status & status::AUX_DATA != 0;
        let bad = status & (status::TIMEOUT | status::PARITY) != 0;
        let byte = self.io.inb(PS2_DATA_PORT);
        if bad { None } else { Some((aux, byte)) }
    }

    /// Send one byte to the auxiliary (mouse) device.
    pub fn write_aux(&mut self, byte: u8) -> Result<(), Ps2Error> {
        self.write_command(command::WRITE_AUX)?;
        self.write_data(byte)
    }

    /// Send one byte to the keyboard device.
    pub fn write_keyboard(&mut self, byte: u8) -> Result<(), Ps2Error> {
        self.write_data(byte)
    }

    /// Read the controller configuration byte.
    pub fn read_config(&mut self) -> Result<u8, Ps2Error> {
        self.write_command(command::READ_CONFIG)?;
        self.wait_output_full()
    }

    /// Write the controller configuration byte.
    pub fn write_config(&mut self, value: u8) -> Result<(), Ps2Error> {
        self.write_command(command::WRITE_CONFIG)?;
        self.write_data(value)
    }

    /// Initialize the controller and both PS/2 ports.
    ///
    /// Follows the conventional bring-up sequence: disable ports, flush the
    /// output buffer, run the controller self-test (`0x55`), test port 1,
    /// write a configuration byte with translation and IRQs enabled for the
    /// detected ports, then enable them. A missing port 1 is reported but not
    /// fatal when the auxiliary port responds.
    pub fn initialize(&mut self) -> Result<I8042Info, Ps2Error> {
        self.write_command(command::DISABLE_PORT1)?;
        self.write_command(command::DISABLE_AUX)?;
        self.flush_output();

        self.write_command(command::SELF_TEST)?;
        if self.wait_output_full()? != SELF_TEST_OK {
            return Err(Ps2Error::SelfTestFailed);
        }

        self.write_command(command::TEST_PORT1)?;
        let keyboard = self.wait_output_full()? == 0x00;

        self.write_command(command::TEST_AUX)?;
        let aux_test = self.wait_output_full().ok();
        let mouse =
            matches!(aux_test, Some(value) if value == 0x00 || value == 0x01 || value == 0x03);

        let mut cfg = self.read_config()?;
        cfg &= !(config::PORT1_CLOCK_DISABLE
            | config::PORT2_CLOCK_DISABLE
            | config::PORT1_IRQ
            | config::PORT2_IRQ);
        cfg |= config::TRANSLATE;
        if keyboard {
            cfg |= config::PORT1_IRQ;
        }
        if mouse {
            cfg |= config::PORT2_IRQ;
        } else {
            cfg |= config::PORT2_CLOCK_DISABLE;
        }
        self.write_config(cfg)?;
        if keyboard {
            self.write_command(command::ENABLE_PORT1)?;
        }
        if mouse {
            self.write_command(command::ENABLE_AUX)?;
        }
        Ok(I8042Info {
            config: cfg,
            keyboard,
            mouse,
        })
    }

    /// Enable mouse data reporting (stream mode) and 3-byte packets.
    pub fn enable_mouse(&mut self) -> Result<(), Ps2Error> {
        self.write_aux(DEVICE_ENABLE_STREAMING)
    }
}

/// Neutral key/button/relative event produced by PS/2 decoding.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ps2Event {
    pub kind: EventType,
    pub code: u16,
    pub value: i32,
}

/// Small fixed-capacity event buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Ps2Events {
    events: [Option<Ps2Event>; 8],
    len: usize,
}

impl Ps2Events {
    pub const fn new() -> Self {
        Self {
            events: [None; 8],
            len: 0,
        }
    }

    pub const fn len(&self) -> usize {
        self.len
    }

    pub const fn is_empty(&self) -> bool {
        self.len == 0
    }

    pub fn as_slice(&self) -> &[Option<Ps2Event>] {
        &self.events[..self.len]
    }

    fn push(&mut self, event: Ps2Event) {
        if self.len < self.events.len() {
            self.events[self.len] = Some(event);
            self.len += 1;
        }
    }

    fn button(&mut self, code: u16, pressed: bool) {
        self.push(Ps2Event {
            kind: EventType::Button,
            code,
            value: i32::from(pressed),
        });
    }

    fn rel(&mut self, code: u16, value: i32) {
        if value != 0 {
            self.push(Ps2Event {
                kind: EventType::Rel,
                code,
                value,
            });
        }
    }
}

/// Translate a set 1 make code (without break bit) to a neutral key code.
pub const fn set1_keycode(code: u8, extended: bool) -> Option<u16> {
    if extended {
        return match code {
            0x1c => Some(key::KP_ENTER),
            0x1d => Some(key::CTRL_RIGHT),
            0x35 => Some(key::KP_SLASH),
            0x38 => Some(key::ALT_RIGHT),
            0x47 => Some(key::HOME),
            0x48 => Some(key::UP),
            0x49 => Some(key::PAGE_UP),
            0x4b => Some(key::LEFT),
            0x4d => Some(key::RIGHT),
            0x4f => Some(key::END),
            0x50 => Some(key::DOWN),
            0x51 => Some(key::PAGE_DOWN),
            0x52 => Some(key::INSERT),
            0x53 => Some(key::DELETE),
            0x5b => Some(extra_key::META_LEFT),
            0x5c => Some(extra_key::META_RIGHT),
            0x5d => Some(extra_key::COMPOSE),
            _ => None,
        };
    }
    match code {
        0x01 => Some(key::ESC),
        0x02 => Some(key::DIGIT_1),
        0x03 => Some(3),
        0x04 => Some(4),
        0x05 => Some(5),
        0x06 => Some(6),
        0x07 => Some(7),
        0x08 => Some(8),
        0x09 => Some(9),
        0x0a => Some(key::DIGIT_9),
        0x0b => Some(key::DIGIT_0),
        0x0c => Some(key::MINUS),
        0x0d => Some(key::EQUAL),
        0x0e => Some(key::BACKSPACE),
        0x0f => Some(key::TAB),
        0x10 => Some(key::Q),
        0x11 => Some(key::W),
        0x12 => Some(key::E),
        0x13 => Some(key::R),
        0x14 => Some(key::T),
        0x15 => Some(key::Y),
        0x16 => Some(key::U),
        0x17 => Some(key::I),
        0x18 => Some(key::O),
        0x19 => Some(key::P),
        0x1a => Some(key::LEFT_BRACKET),
        0x1b => Some(key::RIGHT_BRACKET),
        0x1c => Some(key::ENTER),
        0x1d => Some(key::CTRL_LEFT),
        0x1e => Some(key::A),
        0x1f => Some(key::S),
        0x20 => Some(key::D),
        0x21 => Some(key::F),
        0x22 => Some(key::G),
        0x23 => Some(key::H),
        0x24 => Some(key::J),
        0x25 => Some(key::K),
        0x26 => Some(key::L),
        0x27 => Some(key::SEMICOLON),
        0x28 => Some(key::APOSTROPHE),
        0x29 => Some(key::GRAVE),
        0x2a => Some(key::SHIFT_LEFT),
        0x2b => Some(key::BACKSLASH),
        0x2c => Some(key::Z),
        0x2d => Some(key::X),
        0x2e => Some(key::C),
        0x2f => Some(key::V),
        0x30 => Some(key::B),
        0x31 => Some(key::N),
        0x32 => Some(key::M),
        0x33 => Some(key::COMMA),
        0x34 => Some(key::DOT),
        0x35 => Some(key::SLASH),
        0x36 => Some(key::SHIFT_RIGHT),
        0x37 => Some(key::KP_MULTIPLY),
        0x38 => Some(key::ALT_LEFT),
        0x39 => Some(key::SPACE),
        0x3a => Some(key::CAPS_LOCK),
        0x3b => Some(key::F1),
        0x3c => Some(key::F2),
        0x3d => Some(key::F3),
        0x3e => Some(key::F4),
        0x3f => Some(key::F5),
        0x40 => Some(key::F6),
        0x41 => Some(key::F7),
        0x42 => Some(key::F8),
        0x43 => Some(key::F9),
        0x44 => Some(key::F10),
        0x45 => Some(key::NUM_LOCK),
        0x46 => Some(key::SCROLL_LOCK),
        0x47 => Some(key::KP_7),
        0x48 => Some(key::KP_8),
        0x49 => Some(key::KP_9),
        0x4a => Some(key::KP_MINUS),
        0x4b => Some(key::KP_4),
        0x4c => Some(key::KP_5),
        0x4d => Some(key::KP_6),
        0x4e => Some(key::KP_PLUS),
        0x4f => Some(key::KP_1),
        0x50 => Some(key::KP_2),
        0x51 => Some(key::KP_3),
        0x52 => Some(key::KP_0),
        0x53 => Some(key::KP_DOT),
        0x56 => Some(86),
        0x57 => Some(key::F11),
        0x58 => Some(key::F12),
        _ => None,
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Prefix {
    None,
    Extended,
    Pause(u8),
}

/// PS/2 keyboard scancode set 1 decoder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ps2Keyboard {
    prefix: Prefix,
}

impl Ps2Keyboard {
    pub const fn new() -> Self {
        Self {
            prefix: Prefix::None,
        }
    }

    /// Decode one scancode byte into an optional key event.
    pub fn decode(&mut self, byte: u8) -> Option<Ps2Event> {
        match self.prefix {
            Prefix::Pause(remaining) => {
                if remaining <= 1 {
                    self.prefix = Prefix::None;
                } else {
                    self.prefix = Prefix::Pause(remaining - 1);
                }
                return None;
            }
            Prefix::Extended => {
                self.prefix = Prefix::None;
                if byte == 0xe0 {
                    self.prefix = Prefix::Extended;
                    return None;
                }
                if byte == 0xf0 {
                    // Set 2 prefix leaked despite translation; ignore.
                    return None;
                }
                let pressed = byte & 0x80 == 0;
                let code = byte & 0x7f;
                let key = set1_keycode(code, true)?;
                return Some(Ps2Event {
                    kind: EventType::Key,
                    code: key,
                    value: i32::from(pressed),
                });
            }
            Prefix::None => {}
        }
        match byte {
            0xe0 => {
                self.prefix = Prefix::Extended;
                None
            }
            0xe1 => {
                self.prefix = Prefix::Pause(2);
                None
            }
            0x80..=0xff => {
                let key = set1_keycode(byte & 0x7f, false)?;
                Some(Ps2Event {
                    kind: EventType::Key,
                    code: key,
                    value: 0,
                })
            }
            _ => {
                if byte == 0x00 || byte == 0xff || byte == 0xaa || byte == 0xee {
                    return None;
                }
                let key = set1_keycode(byte, false)?;
                Some(Ps2Event {
                    kind: EventType::Key,
                    code: key,
                    value: 1,
                })
            }
        }
    }
}

impl Default for Ps2Keyboard {
    fn default() -> Self {
        Self::new()
    }
}

/// One decoded PS/2 mouse packet.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MouseReport {
    pub buttons: u8,
    pub dx: i16,
    pub dy: i16,
    pub wheel: i8,
    pub x_overflow: bool,
    pub y_overflow: bool,
}

/// PS/2 mouse packet decoder and button-edge state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ps2Mouse {
    packet: [u8; 4],
    len: usize,
    wheel: bool,
    previous_buttons: u8,
}

impl Ps2Mouse {
    /// Create a mouse decoder; `wheel` enables 4-byte IntelliMouse packets.
    pub const fn new(wheel: bool) -> Self {
        Self {
            packet: [0; 4],
            len: 0,
            wheel,
            previous_buttons: 0,
        }
    }

    /// Reset partial packet state without clearing button state.
    pub fn reset_packet(&mut self) {
        self.len = 0;
    }

    /// Feed one byte; returns a full report when the packet completes.
    pub fn feed(&mut self, byte: u8) -> Option<MouseReport> {
        // Packet boundaries are delimited by bit 3 of the first byte.
        if self.len == 0 && byte & 0x08 == 0 {
            return None;
        }
        self.packet[self.len] = byte;
        self.len += 1;
        let needed = if self.wheel { 4 } else { 3 };
        if self.len < needed {
            return None;
        }
        self.len = 0;
        let first = self.packet[0];
        let dx = i16::from(self.packet[1]) - if first & 0x10 != 0 { 256 } else { 0 };
        let dy = i16::from(self.packet[2]) - if first & 0x20 != 0 { 256 } else { 0 };
        let wheel = if self.wheel {
            let raw = self.packet[3] & 0x0f;
            ((raw << 4) as i8) >> 4
        } else {
            0
        };
        Some(MouseReport {
            buttons: first & 0x07,
            dx,
            dy,
            wheel,
            x_overflow: first & 0x40 != 0,
            y_overflow: first & 0x80 != 0,
        })
    }

    /// Convert a report into button-edge and relative-motion events.
    pub fn events(&mut self, report: MouseReport) -> Ps2Events {
        let mut events = Ps2Events::new();
        let changed = self.previous_buttons ^ report.buttons;
        for (bit, code) in [(0u8, button::LEFT), (1, button::RIGHT), (2, button::MIDDLE)] {
            if changed & (1 << bit) != 0 {
                events.button(code, report.buttons & (1 << bit) != 0);
            }
        }
        self.previous_buttons = report.buttons;
        if !report.x_overflow {
            events.rel(rel::X, i32::from(report.dx));
        }
        if !report.y_overflow {
            // PS/2 Y grows upward; the neutral Y axis grows downward.
            events.rel(rel::Y, -i32::from(report.dy));
        }
        events.rel(rel::WHEEL, i32::from(report.wheel));
        events
    }
}

impl Default for Ps2Mouse {
    fn default() -> Self {
        Self::new(false)
    }
}

#[cfg(test)]
#[path = "i8042_tests.rs"]
mod tests;
