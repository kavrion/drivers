use super::*;
use std::collections::VecDeque;

struct Fake8042 {
    status: u8,
    output: VecDeque<u8>,
    config: u8,
    expect_config: bool,
    self_test_result: u8,
    log: Vec<(u8, u8)>,
}

impl Fake8042 {
    fn new() -> Self {
        Self {
            status: 0,
            output: VecDeque::new(),
            config: config::TRANSLATE | config::PORT2_CLOCK_DISABLE,
            expect_config: false,
            self_test_result: SELF_TEST_OK,
            log: Vec::new(),
        }
    }

    fn push_output(&mut self, byte: u8) {
        self.output.push_back(byte);
        self.status |= status::OUTPUT_FULL;
    }
}

impl PortIo for Fake8042 {
    fn inb(&mut self, port: u16) -> u8 {
        if port == PS2_STATUS_PORT {
            self.status
        } else if port == PS2_DATA_PORT {
            let byte = self.output.pop_front().unwrap_or(0);
            if self.output.is_empty() {
                self.status &= !status::OUTPUT_FULL;
            }
            byte
        } else {
            0xff
        }
    }
    fn inw(&mut self, _: u16) -> u16 {
        0
    }
    fn inl(&mut self, _: u16) -> u32 {
        0
    }
    fn outb(&mut self, port: u16, value: u8) {
        self.log.push((port as u8, value));
        if port == PS2_STATUS_PORT {
            match value {
                command::SELF_TEST => self.push_output(self.self_test_result),
                command::TEST_PORT1 => self.push_output(0x00),
                command::TEST_AUX => self.push_output(0x00),
                command::READ_CONFIG => self.push_output(self.config),
                command::WRITE_CONFIG => self.expect_config = true,
                _ => {}
            }
        } else if port == PS2_DATA_PORT && self.expect_config {
            self.config = value;
            self.expect_config = false;
        }
    }
    fn outw(&mut self, _: u16, _: u16) {}
    fn outl(&mut self, _: u16, _: u32) {}
}

#[test]
fn initializes_controller_and_both_ports() {
    let mut controller = I8042::new(Fake8042::new());
    let info = controller.initialize().unwrap();
    assert!(info.keyboard);
    assert!(info.mouse);
    assert_ne!(info.config & config::TRANSLATE, 0);
    assert_ne!(info.config & config::PORT1_IRQ, 0);
    assert_ne!(info.config & config::PORT2_IRQ, 0);
    assert_eq!(info.config & config::PORT1_CLOCK_DISABLE, 0);
    assert_eq!(info.config & config::PORT2_CLOCK_DISABLE, 0);
    let log = &controller.io().log;
    assert!(log.contains(&(PS2_STATUS_PORT as u8, command::SELF_TEST)));
    assert!(log.contains(&(PS2_STATUS_PORT as u8, command::ENABLE_PORT1)));
    assert!(log.contains(&(PS2_STATUS_PORT as u8, command::ENABLE_AUX)));
}

#[test]
fn self_test_failure_is_reported() {
    let mut io = Fake8042::new();
    io.self_test_result = 0x00;
    let mut controller = I8042::new(io).with_timeout(10);
    assert_eq!(controller.initialize(), Err(Ps2Error::SelfTestFailed));
}

#[test]
fn keyboard_decodes_make_break_and_extended_keys() {
    let mut keyboard = Ps2Keyboard::new();
    assert_eq!(
        keyboard.decode(0x1e),
        Some(Ps2Event {
            kind: EventType::Key,
            code: 30,
            value: 1
        })
    );
    assert_eq!(
        keyboard.decode(0x9e),
        Some(Ps2Event {
            kind: EventType::Key,
            code: 30,
            value: 0
        })
    );
    assert_eq!(keyboard.decode(0xe0), None);
    assert_eq!(
        keyboard.decode(0x48),
        Some(Ps2Event {
            kind: EventType::Key,
            code: 103,
            value: 1
        })
    );
    assert_eq!(keyboard.decode(0xe0), None);
    assert_eq!(
        keyboard.decode(0xc8),
        Some(Ps2Event {
            kind: EventType::Key,
            code: 103,
            value: 0
        })
    );
    // Pause sequence prefix + bytes are ignored.
    assert_eq!(keyboard.decode(0xe1), None);
    assert_eq!(keyboard.decode(0x1d), None);
    assert_eq!(keyboard.decode(0x45), None);
    assert_eq!(
        keyboard.decode(0x1c),
        Some(Ps2Event {
            kind: EventType::Key,
            code: 28,
            value: 1
        })
    );
    assert_eq!(keyboard.decode(0x00), None);
    assert_eq!(keyboard.decode(0xff), None);
}

#[test]
fn mouse_decodes_buttons_motion_and_overflow() {
    let mut mouse = Ps2Mouse::new(false);
    // Left button, dx = +5, dy = +3 (up) -> neutral Y negative.
    assert_eq!(mouse.feed(0x09), None);
    assert_eq!(mouse.feed(0x05), None);
    let report = mouse.feed(0x03).unwrap();
    assert_eq!(
        report,
        MouseReport {
            buttons: 1,
            dx: 5,
            dy: 3,
            wheel: 0,
            x_overflow: false,
            y_overflow: false
        }
    );
    let events = mouse.events(report);
    assert_eq!(events.len(), 3);
    assert_eq!(
        events.as_slice()[0],
        Some(Ps2Event {
            kind: EventType::Button,
            code: button::LEFT,
            value: 1
        })
    );
    assert_eq!(
        events.as_slice()[1],
        Some(Ps2Event {
            kind: EventType::Rel,
            code: rel::X,
            value: 5
        })
    );
    assert_eq!(
        events.as_slice()[2],
        Some(Ps2Event {
            kind: EventType::Rel,
            code: rel::Y,
            value: -3
        })
    );

    // Negative deltas and release edge.
    assert_eq!(mouse.feed(0x08 | 0x10 | 0x20), None);
    assert_eq!(mouse.feed(0xfe), None); // -2 (sign extended from bit4)
    let report = mouse.feed(0xff).unwrap(); // dy = -1
    assert_eq!(report.dx, -2);
    assert_eq!(report.dy, -1);
    let events = mouse.events(report);
    assert_eq!(
        events.as_slice()[0],
        Some(Ps2Event {
            kind: EventType::Button,
            code: button::LEFT,
            value: 0
        })
    );
}

#[test]
fn intellimouse_wheel_is_sign_extended() {
    let mut mouse = Ps2Mouse::new(true);
    assert_eq!(mouse.feed(0x08), None);
    assert_eq!(mouse.feed(0), None);
    assert_eq!(mouse.feed(0), None);
    let report = mouse.feed(0xff).unwrap();
    assert_eq!(report.wheel, -1);
    let events = mouse.events(report);
    assert!(events.as_slice().contains(&Some(Ps2Event {
        kind: EventType::Rel,
        code: rel::WHEEL,
        value: -1
    })));
    // Overflow suppresses the affected axis.
    let mut mouse = Ps2Mouse::new(false);
    mouse.feed(0x08 | 0x40 | 0x80);
    mouse.feed(0x10);
    let report = mouse.feed(0x10).unwrap();
    assert!(report.x_overflow && report.y_overflow);
    let events = mouse.events(report);
    assert!(
        !events
            .as_slice()
            .iter()
            .any(|event| matches!(event, Some(e) if e.kind == EventType::Rel))
    );
}

#[test]
fn invalid_first_byte_is_resynchronized() {
    let mut mouse = Ps2Mouse::new(false);
    assert_eq!(mouse.feed(0x00), None);
    assert_eq!(mouse.feed(0x08), None);
    assert_eq!(mouse.feed(0), None);
    assert!(mouse.feed(0).is_some());
}
