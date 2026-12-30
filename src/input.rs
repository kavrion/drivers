//! Neutral hardware input tables and event helpers.
//!
//! HID usages, virtio-input wire selectors and PS/2 scancodes are translated
//! to the neutral hardware code space defined by `kernel_gfx::input`. The
//! numeric code space is shared with the hardware protocols; Linux userspace
//! ABI layouts, ioctl requests and code translation tables live in the
//! compatibility personality, which translates at its own boundary.

use alloc::vec::Vec;

use kernel_gfx::input::{abs, button, rel};

/// Additional neutral codes not present in the compact `kernel_gfx::input`
/// key/axis tables.
pub mod extra_key {
    /// Left meta/logo key.
    pub const META_LEFT: u16 = 125;
    /// Right meta/logo key.
    pub const META_RIGHT: u16 = 126;
    /// Context-menu/compose key.
    pub const COMPOSE: u16 = 127;
    /// Pause key.
    pub const PAUSE: u16 = 119;
    /// Mute key.
    pub const MUTE: u16 = 113;
    /// Volume down key.
    pub const VOLUME_DOWN: u16 = 114;
    /// Volume up key.
    pub const VOLUME_UP: u16 = 115;
    /// Next track key.
    pub const NEXT_TRACK: u16 = 163;
    /// Play/pause key.
    pub const PLAY_PAUSE: u16 = 164;
    /// Previous track key.
    pub const PREVIOUS_TRACK: u16 = 165;
}

/// Hat-switch absolute axis codes in the neutral code space.
pub mod hat {
    /// Horizontal hat switch.
    pub const X: u16 = 0x10;
    /// Vertical hat switch.
    pub const Y: u16 = 0x11;
}

/// HID keyboard usage page (`0x07`) -> neutral key code.
///
/// Index zero is reserved; indices 4..=0x77 cover the boot keyboard and
/// 0xe0..=0xe7 the modifiers. Unknown usages return `None`. The numeric
/// values are the neutral hardware code space declared by
/// `kernel_gfx::input::key`; codes not present in that compact table keep
/// their neutral numeric value.
const HID_KEYBOARD: [u16; 256] = [
    0, 0, 0, 0, 30, 48, 46, 32, 18, 33, 34, 35, 23, 36, 37, 38, //
    50, 49, 24, 25, 16, 19, 31, 20, 22, 47, 17, 45, 21, 44, 2, 3, //
    4, 5, 6, 7, 8, 9, 10, 11, 28, 1, 14, 15, 57, 12, 13, 26, //
    27, 43, 43, 39, 40, 41, 51, 52, 53, 58, 59, 60, 61, 62, 63, 64, //
    65, 66, 67, 68, 87, 88, 99, 70, 119, 110, 102, 104, 111, 107, 109, 106, //
    105, 108, 103, 69, 98, 55, 74, 78, 96, 79, 80, 81, 75, 76, 77, 71, //
    72, 73, 82, 83, 86, 127, 116, 117, 183, 184, 185, 186, 187, 188, 189, 190, //
    191, 192, 193, 194, 134, 138, 130, 132, 128, 129, 131, 137, 133, 135, 136, 113, //
    115, 114, 0, 0, 0, 121, 0, 89, 93, 124, 92, 94, 95, 0, 0, 0, //
    122, 123, 90, 91, 85, 0, 0, 0, 0, 0, 0, 0, 111, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 179, 180, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, //
    0, 0, 0, 0, 0, 0, 0, 0, 111, 0, 0, 0, 0, 0, 0, 0, //
    29, 42, 56, 125, 97, 54, 100, 126, 164, 166, 165, 163, 161, 115, 114, 113, //
    150, 158, 159, 128, 136, 177, 178, 176, 142, 152, 173, 140, 0, 0, 0, 0, //
];

/// Translate one HID keyboard usage to a neutral key code.
pub const fn hid_usage_to_keycode(usage: u8) -> Option<u16> {
    let code = HID_KEYBOARD[usage as usize];
    if code == 0 { None } else { Some(code) }
}

/// Fill a dynamically-sized key/button capability bitmap with every key the
/// boot map can emit.
///
/// The bitmap grows to cover the highest neutral code emitted and carries its
/// own length; no Linux uAPI bitmap size is assumed here.
pub fn fill_key_bitmap(bitmap: &mut Vec<u8>) {
    bitmap.clear();
    let mut usage = 0u16;
    while usage < 256 {
        if let Some(code) = hid_usage_to_keycode(usage as u8) {
            set_bitmap_bit(bitmap, code);
        }
        usage += 1;
    }
}

fn set_bitmap_bit(bitmap: &mut Vec<u8>, bit: u16) {
    let index = usize::from(bit / 8);
    if index >= bitmap.len() {
        bitmap.resize(index + 1, 0);
    }
    if let Some(byte) = bitmap.get_mut(index) {
        *byte |= 1 << (bit % 8);
    }
}

/// Neutral key code for one HID keyboard modifier bit (`usage 0xe0 + bit`).
pub const fn modifier_usage_to_keycode(bit: u8) -> Option<u16> {
    if bit >= 8 {
        return None;
    }
    hid_usage_to_keycode(0xe0 + bit)
}

/// Map a neutral HID consumer usage (`0x0c` page) to a neutral key code.
pub const fn consumer_usage_to_keycode(usage: u16) -> Option<u16> {
    match usage {
        0x00cd => Some(extra_key::PLAY_PAUSE),
        0x00b5 => Some(extra_key::NEXT_TRACK),
        0x00b6 => Some(extra_key::PREVIOUS_TRACK),
        0x00e9 => Some(extra_key::VOLUME_UP),
        0x00ea => Some(extra_key::VOLUME_DOWN),
        0x00e2 => Some(extra_key::MUTE),
        _ => None,
    }
}

/// Map one HID pointer/relative/absolute usage to a neutral axis code.
pub const fn hid_axis_usage(usage: u16, relative: bool) -> Option<(bool, u16)> {
    match usage {
        0x30 => Some((relative, if relative { rel::X } else { abs::X })),
        0x31 => Some((relative, if relative { rel::Y } else { abs::Y })),
        0x38 => Some((true, rel::WHEEL)),
        0x39 => Some((false, hat::X)),
        _ => None,
    }
}

/// Neutral button code for a HID button usage (`0x09` page).
pub const fn button_usage_to_code(usage: u16) -> Option<u16> {
    match usage {
        1..=15 => Some(button::LEFT + (usage - 1)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use kernel_gfx::input::{EventType, InputEvent, key};

    #[test]
    fn hid_keyboard_map_uses_neutral_codes() {
        assert_eq!(hid_usage_to_keycode(4), Some(key::A));
        assert_eq!(hid_usage_to_keycode(5), Some(key::B));
        assert_eq!(hid_usage_to_keycode(0x1e), Some(key::DIGIT_1));
        assert_eq!(hid_usage_to_keycode(0x27), Some(key::DIGIT_0));
        assert_eq!(hid_usage_to_keycode(0x28), Some(key::ENTER));
        assert_eq!(hid_usage_to_keycode(0x29), Some(key::ESC));
        assert_eq!(hid_usage_to_keycode(0x2c), Some(key::SPACE));
        assert_eq!(hid_usage_to_keycode(0x4f), Some(key::RIGHT));
        assert_eq!(hid_usage_to_keycode(0x52), Some(key::UP));
        assert_eq!(hid_usage_to_keycode(0xe0), Some(key::CTRL_LEFT));
        assert_eq!(hid_usage_to_keycode(0xe7), Some(extra_key::META_RIGHT));
        assert_eq!(hid_usage_to_keycode(0), None);
        assert_eq!(hid_usage_to_keycode(1), None);
    }

    #[test]
    fn modifier_and_consumer_maps_are_neutral() {
        assert_eq!(modifier_usage_to_keycode(0), Some(key::CTRL_LEFT));
        assert_eq!(modifier_usage_to_keycode(1), Some(key::SHIFT_LEFT));
        assert_eq!(modifier_usage_to_keycode(8), None);
        assert_eq!(
            consumer_usage_to_keycode(0x00cd),
            Some(extra_key::PLAY_PAUSE)
        );
        assert_eq!(hid_axis_usage(0x30, true), Some((true, rel::X)));
        assert_eq!(hid_axis_usage(0x30, false), Some((false, abs::X)));
        assert_eq!(hid_axis_usage(0x39, false), Some((false, hat::X)));
        assert_eq!(button_usage_to_code(1), Some(button::LEFT));
        assert_eq!(button_usage_to_code(16), None);
    }

    #[test]
    fn neutral_event_uses_gfx_types() {
        let event = InputEvent::new(EventType::Key, key::A, 1);
        assert_eq!(event.kind, EventType::Key);
        assert_eq!(event.code, key::A);
    }

    #[test]
    fn key_bitmap_is_dynamic_and_covers_the_boot_map() {
        let mut bitmap = Vec::new();
        fill_key_bitmap(&mut bitmap);
        assert!(!bitmap.is_empty());
        assert!(bitmap.len() > usize::from(key::A) / 8);
        assert_ne!(bitmap[usize::from(key::A) / 8] & (1 << (key::A % 8)), 0);
        assert_ne!(
            bitmap[usize::from(extra_key::META_RIGHT) / 8] & (1 << (extra_key::META_RIGHT % 8)),
            0
        );
        assert_eq!(bitmap[0] & 1, 0);
        assert!(bitmap.len() > usize::from(extra_key::META_RIGHT) / 8);
    }
}
