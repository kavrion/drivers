//! HID boot-keyboard report decoding and the HID-usage to neutral key map.
//!
//! A boot keyboard sends eight-byte reports: one modifier bitmap, one reserved
//! byte and six simultaneous key usages. The driver keeps the previous report
//! and emits neutral key press/release edges for the keys that changed. Key
//! usages without a neutral translation (error roll-over, vendor usages) are
//! ignored.
//!
//! No LEDs, no repeat timer and no report-protocol descriptors are handled
//! here: the xHCI driver always uses the boot protocol, which every USB HID
//! boot keyboard must support.

use alloc::vec::Vec;

use kernel_gfx::input::{EventType, InputEvent, key_state, syn};

use crate::input::{hid_usage_to_keycode, modifier_usage_to_keycode};

/// Bytes in one boot-keyboard input report.
pub const REPORT_BYTES: usize = 8;

/// Translate one HID keyboard usage to a neutral key code.
pub const fn usage_to_keycode(usage: u8) -> Option<u16> {
    hid_usage_to_keycode(usage)
}

/// Fill a dynamically-sized key capability bitmap with every key the boot map
/// can emit.
pub fn fill_key_bitmap(bitmap: &mut Vec<u8>) {
    crate::input::fill_key_bitmap(bitmap);
}

/// One key edge produced by a report diff.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KeyEdge {
    pub code: u16,
    pub value: i32,
}

impl KeyEdge {
    /// Convert this edge into the neutral input model.
    pub const fn to_input(self) -> InputEvent {
        InputEvent::new(EventType::Key, self.code, self.value)
    }
}

/// Pending edges for one report (at most eight modifiers and eight keys).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReportEdges {
    edges: [KeyEdge; 16],
    count: usize,
}

impl ReportEdges {
    pub const fn count(&self) -> usize {
        self.count
    }

    pub fn as_slice(&self) -> &[KeyEdge] {
        &self.edges[..self.count]
    }

    fn push(&mut self, code: u16, value: i32) {
        if self.count < self.edges.len() {
            self.edges[self.count] = KeyEdge { code, value };
            self.count += 1;
        }
    }
}

/// Diff two boot-keyboard reports and return press/release edges.
///
/// A report with no changes yields zero edges, so idle reports (the common
/// case) never reach the input queue.
pub fn diff_reports(previous: &[u8; REPORT_BYTES], report: &[u8; REPORT_BYTES]) -> ReportEdges {
    let mut edges = ReportEdges::default();
    let previous_modifiers = previous[0];
    let modifiers = report[0];
    let changed = previous_modifiers ^ modifiers;
    if changed != 0 {
        for bit in 0..8u8 {
            if changed & (1 << bit) != 0
                && let Some(code) = modifier_usage_to_keycode(bit)
            {
                let value = if modifiers & (1 << bit) != 0 {
                    key_state::PRESS
                } else {
                    key_state::RELEASE
                };
                edges.push(code, value);
            }
        }
    }
    let previous_keys = &previous[2..REPORT_BYTES];
    let keys = &report[2..REPORT_BYTES];
    for usage in previous_keys {
        if *usage != 0
            && !keys.contains(usage)
            && let Some(code) = usage_to_keycode(*usage)
        {
            edges.push(code, key_state::RELEASE);
        }
    }
    for usage in keys {
        if *usage != 0
            && !previous_keys.contains(usage)
            && let Some(code) = usage_to_keycode(*usage)
        {
            edges.push(code, key_state::PRESS);
        }
    }
    edges
}

/// Boot-keyboard state machine: previous report plus decoded device identity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BootKeyboard {
    previous: [u8; REPORT_BYTES],
}

impl BootKeyboard {
    pub const fn new() -> Self {
        Self {
            previous: [0; REPORT_BYTES],
        }
    }

    pub const fn previous(&self) -> &[u8; REPORT_BYTES] {
        &self.previous
    }

    pub fn reset(&mut self) {
        self.previous = [0; REPORT_BYTES];
    }

    /// Diff `report` against the previous one and update the state.
    ///
    /// Returns the number of edges; the caller decides how to forward them,
    /// which keeps this type independent from the kernel event queue.
    pub fn update(&mut self, report: &[u8; REPORT_BYTES], edges: &mut ReportEdges) -> usize {
        *edges = diff_reports(&self.previous, report);
        self.previous = *report;
        edges.count()
    }
}

/// Report a neutral synchronization sentinel for one keyboard batch.
pub const REPORT_SYNC: InputEvent = InputEvent::new(EventType::Syn, syn::SYN_REPORT, 0);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::extra_key;
    use kernel_gfx::input::{key, key_state};

    fn report(modifiers: u8, keys: [u8; 6]) -> [u8; REPORT_BYTES] {
        let mut report = [0u8; REPORT_BYTES];
        report[0] = modifiers;
        report[2..].copy_from_slice(&keys);
        report
    }

    #[test]
    fn hid_usage_table_uses_neutral_key_codes() {
        assert_eq!(usage_to_keycode(4), Some(key::A));
        assert_eq!(usage_to_keycode(5), Some(key::B));
        assert_eq!(usage_to_keycode(0x1e), Some(key::DIGIT_1));
        assert_eq!(usage_to_keycode(0x27), Some(key::DIGIT_0));
        assert_eq!(usage_to_keycode(0x28), Some(key::ENTER));
        assert_eq!(usage_to_keycode(0x29), Some(key::ESC));
        assert_eq!(usage_to_keycode(0x2c), Some(key::SPACE));
        assert_eq!(usage_to_keycode(0x4f), Some(key::RIGHT));
        assert_eq!(usage_to_keycode(0x52), Some(key::UP));
        assert_eq!(usage_to_keycode(0xe0), Some(key::CTRL_LEFT));
        assert_eq!(usage_to_keycode(0xe7), Some(extra_key::META_RIGHT));
        assert_eq!(usage_to_keycode(0), None);
        assert_eq!(usage_to_keycode(1), None);
    }

    #[test]
    fn idle_report_has_no_edges() {
        let mut keyboard = BootKeyboard::new();
        let mut edges = ReportEdges::default();
        assert_eq!(keyboard.update(&[0; REPORT_BYTES], &mut edges), 0);
        assert_eq!(keyboard.update(&[0; REPORT_BYTES], &mut edges), 0);
        assert_eq!(edges.count(), 0);
    }

    #[test]
    fn press_and_release_of_a_single_key() {
        let mut keyboard = BootKeyboard::new();
        let mut edges = ReportEdges::default();

        let pressed = report(0, [4, 0, 0, 0, 0, 0]);
        assert_eq!(keyboard.update(&pressed, &mut edges), 1);
        assert_eq!(
            edges.as_slice(),
            &[KeyEdge {
                code: key::A,
                value: key_state::PRESS
            }]
        );

        assert_eq!(keyboard.update(&pressed, &mut edges), 0);

        let released = report(0, [0; 6]);
        assert_eq!(keyboard.update(&released, &mut edges), 1);
        assert_eq!(
            edges.as_slice(),
            &[KeyEdge {
                code: key::A,
                value: key_state::RELEASE
            }]
        );
        assert_eq!(
            edges.as_slice()[0].to_input(),
            InputEvent::new(EventType::Key, key::A, key_state::RELEASE)
        );
    }

    #[test]
    fn simultaneous_keys_and_modifiers_are_diffed() {
        let mut keyboard = BootKeyboard::new();
        let mut edges = ReportEdges::default();

        // Shift+A+B pressed at once.
        let next = report(0x02, [4, 5, 0, 0, 0, 0]);
        assert_eq!(keyboard.update(&next, &mut edges), 3);
        assert!(edges.as_slice().contains(&KeyEdge {
            code: key::SHIFT_LEFT,
            value: key_state::PRESS
        }));
        assert!(edges.as_slice().contains(&KeyEdge {
            code: key::A,
            value: key_state::PRESS
        }));
        assert!(edges.as_slice().contains(&KeyEdge {
            code: key::B,
            value: key_state::PRESS
        }));

        // Release A only; Shift and B stay pressed.
        let next = report(0x02, [5, 0, 0, 0, 0, 0]);
        assert_eq!(keyboard.update(&next, &mut edges), 1);
        assert_eq!(
            edges.as_slice(),
            &[KeyEdge {
                code: key::A,
                value: key_state::RELEASE
            }]
        );
    }

    #[test]
    fn rollover_and_unmapped_usages_are_ignored() {
        let mut keyboard = BootKeyboard::new();
        let mut edges = ReportEdges::default();
        let rollover = report(0, [1, 2, 3, 0, 0, 0]);
        assert_eq!(keyboard.update(&rollover, &mut edges), 0);
        assert_eq!(edges.count(), 0);
        // Usage 0x9a has no neutral key translation.
        let vendor = report(0, [0x9a, 0, 0, 0, 0, 0]);
        assert_eq!(keyboard.update(&vendor, &mut edges), 0);
    }

    #[test]
    fn key_bitmap_advertises_key_a_and_modifiers() {
        let mut bitmap = Vec::new();
        fill_key_bitmap(&mut bitmap);
        assert!(!bitmap.is_empty());
        assert_ne!(bitmap[key::A as usize / 8] & (1 << (key::A % 8)), 0);
        assert_ne!(
            bitmap[key::SHIFT_LEFT as usize / 8] & (1 << (key::SHIFT_LEFT % 8)),
            0
        );
        assert_ne!(
            bitmap[extra_key::META_RIGHT as usize / 8] & (1 << (extra_key::META_RIGHT % 8)),
            0
        );
        assert_eq!(bitmap[0] & 1, 0);
    }
}
