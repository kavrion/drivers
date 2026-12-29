//! USB HID report descriptor parser and report decoder (keyboard, mouse,
//! tablet and consumer controls).
//!
//! [`HidDescriptor::parse`] walks the HID item stream (short and long items,
//! global/local state, push/pop stacks, usage ranges and report IDs) and
//! produces input/output/feature [`HidField`] layouts plus collection
//! metadata. [`HidDecoder`] extracts bit-packed fields from input reports,
//! translates HID usages to the neutral `kernel_gfx::input` model and emits
//! key edges, relative motion and absolute coordinates. Key presses are
//! diffed across reports so held keys and buttons only produce one
//! press/release edge.
//!
//! Limits: fields with report counts above [`MAX_FIELD_COUNT`] are clamped for
//! decoding purposes, only 16-bit usages, no delimiters (alternate usages) or
//! multi-axis hat beyond 8 directions, and no output/feature report decoding.

use alloc::vec::Vec;

use super::UsbError;
use kernel_gfx::input::{EventType, InputEvent, button, key_state, syn};

use crate::input::{
    button_usage_to_code, consumer_usage_to_keycode, hat, hid_axis_usage, hid_usage_to_keycode,
};

/// HID item prefix: long item marker.
pub const HID_LONG_ITEM: u8 = 0xfe;
/// Maximum report fields retained in one descriptor.
pub const MAX_HID_FIELDS: usize = 128;
/// Maximum report count decoded per field.
pub const MAX_FIELD_COUNT: u32 = 64;
/// Maximum collections retained.
pub const MAX_COLLECTIONS: usize = 32;

/// HID field flag bits decoded from the main item flags.
pub mod field_flags {
    pub const CONSTANT: u32 = 1 << 0;
    pub const VARIABLE: u32 = 1 << 1;
    pub const RELATIVE: u32 = 1 << 2;
    pub const WRAP: u32 = 1 << 3;
    pub const NONLINEAR: u32 = 1 << 4;
    pub const NO_PREFERRED: u32 = 1 << 5;
    pub const NULL_STATE: u32 = 1 << 6;
    pub const VOLATILE: u32 = 1 << 7;
    pub const BUFFERED_BYTES: u32 = 1 << 8;
}

/// Raw flag bits of one main item.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HidFieldFlags(pub u32);

impl HidFieldFlags {
    pub const fn is_constant(self) -> bool {
        self.0 & field_flags::CONSTANT != 0
    }
    pub const fn is_variable(self) -> bool {
        self.0 & field_flags::VARIABLE != 0
    }
    pub const fn is_relative(self) -> bool {
        self.0 & field_flags::RELATIVE != 0
    }
    pub const fn is_array(self) -> bool {
        !self.is_constant() && !self.is_variable()
    }
}

/// Report kind for a field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidReportType {
    Input,
    Output,
    Feature,
}

/// Full 32-bit HID usage (page and usage ID).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct HidUsage {
    pub page: u16,
    pub usage: u16,
}

impl HidUsage {
    pub const fn new(page: u16, usage: u16) -> Self {
        Self { page, usage }
    }
}

/// One decoded report field.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidField {
    pub report_type: HidReportType,
    pub report_id: u8,
    pub bit_offset: u32,
    pub report_size: u32,
    pub report_count: u32,
    pub logical_min: i32,
    pub logical_max: i32,
    pub usage_page: u16,
    pub usage_min: u32,
    pub usage_max: u32,
    pub flags: HidFieldFlags,
    /// Explicit usage list from separate local `Usage` items (may be empty).
    pub usages: Vec<HidUsage>,
}

impl HidField {
    /// Usage for the `index`-th element of the field.
    pub fn usage_at(&self, index: u32) -> HidUsage {
        if !self.usages.is_empty() {
            let position = (index as usize).min(self.usages.len() - 1);
            return self.usages[position];
        }
        let usage = if self.usage_max > self.usage_min
            && (self.logical_max > 1 || self.flags.is_variable())
        {
            self.usage_min.saturating_add(index)
        } else {
            self.usage_min
        };
        let usage = usage.min(self.usage_max.max(self.usage_min));
        HidUsage::new(self.usage_page, usage as u16)
    }
}

/// Collection type decoded from a Collection main item.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidCollectionType {
    Physical,
    Application,
    Logical,
    Report,
    NamedArray,
    UsageSwitch,
    UsageModifier,
    Other(u8),
}

impl HidCollectionType {
    pub const fn from_raw(value: u8) -> Self {
        match value {
            0x00 => Self::Physical,
            0x01 => Self::Application,
            0x02 => Self::Logical,
            0x03 => Self::Report,
            0x04 => Self::NamedArray,
            0x05 => Self::UsageSwitch,
            0x06 => Self::UsageModifier,
            other => Self::Other(other),
        }
    }
}

/// One HID collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HidCollection {
    pub collection_type: HidCollectionType,
    pub usage: Option<HidUsage>,
}

/// Logical device classification derived from collections and fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HidDeviceKind {
    Keyboard,
    Mouse,
    Tablet,
    Joystick,
    Consumer,
    Other,
}

/// Parsed HID report descriptor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HidDescriptor {
    pub fields: Vec<HidField>,
    pub collections: Vec<HidCollection>,
    /// Input report IDs (empty means no report IDs; one implicit report 0).
    pub input_report_ids: Vec<u8>,
    pub report_size_bits: Vec<(u8, u32)>,
}

impl HidDescriptor {
    /// Parse a HID report descriptor.
    pub fn parse(bytes: &[u8]) -> Result<Self, UsbError> {
        Parser::new(bytes).run()
    }

    /// Classify the device from its top-level application collection or
    /// fallback field usages.
    pub fn kind(&self) -> HidDeviceKind {
        for collection in &self.collections {
            if collection.collection_type == HidCollectionType::Application
                && let Some(usage) = collection.usage
            {
                match (usage.page, usage.usage) {
                    (0x01, 0x06) => return HidDeviceKind::Keyboard,
                    (0x01, 0x02) => return HidDeviceKind::Mouse,
                    (0x01, 0x04) | (0x01, 0x05) => return HidDeviceKind::Joystick,
                    (0x0d, _) => return HidDeviceKind::Tablet,
                    (0x0c, _) => return HidDeviceKind::Consumer,
                    _ => {}
                }
            }
        }
        let mut has_keyboard = false;
        let mut has_relative = false;
        let mut has_absolute = false;
        let mut has_buttons = false;
        for field in &self.fields {
            if field.report_type != HidReportType::Input || field.flags.is_constant() {
                continue;
            }
            if field.usage_page == 0x07 {
                has_keyboard = true;
            }
            if field.usage_page == 0x09 {
                has_buttons = true;
            }
            if field.usage_page == 0x01 {
                for index in 0..field.report_count.min(8) {
                    let usage = field.usage_at(index).usage;
                    if matches!(usage, 0x30 | 0x31 | 0x38) {
                        if field.flags.is_relative() {
                            has_relative = true;
                        } else {
                            has_absolute = true;
                        }
                    }
                }
            }
        }
        if has_keyboard {
            HidDeviceKind::Keyboard
        } else if has_buttons && has_relative {
            HidDeviceKind::Mouse
        } else if has_absolute {
            HidDeviceKind::Tablet
        } else {
            HidDeviceKind::Other
        }
    }

    /// Input report size in bits for `report_id` (0 for no IDs).
    pub fn input_bits(&self, report_id: u8) -> Option<u32> {
        self.report_size_bits
            .iter()
            .find(|(id, _)| *id == report_id)
            .map(|(_, bits)| *bits)
    }

    /// Whether the descriptor declares report IDs.
    pub const fn uses_report_ids(&self) -> bool {
        !self.input_report_ids.is_empty()
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Global {
    usage_page: u16,
    logical_min: i32,
    logical_max: i32,
    report_size: u32,
    report_count: u32,
    report_id: u8,
}

#[derive(Default)]
struct Local {
    usages: Vec<HidUsage>,
    usage_min: Option<u16>,
    usage_max: Option<u16>,
}

struct Parser<'a> {
    bytes: &'a [u8],
    offset: usize,
    global: Global,
    stack: Vec<Global>,
    local: Local,
    fields: Vec<HidField>,
    collections: Vec<HidCollection>,
    offsets: Vec<(HidReportType, u8, u32)>,
}

impl<'a> Parser<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            offset: 0,
            global: Global::default(),
            stack: Vec::new(),
            local: Local::default(),
            fields: Vec::new(),
            collections: Vec::new(),
            offsets: Vec::new(),
        }
    }

    fn run(mut self) -> Result<HidDescriptor, UsbError> {
        while self.offset < self.bytes.len() {
            let prefix = self.bytes[self.offset];
            self.offset += 1;
            if prefix == HID_LONG_ITEM {
                let size = *self.bytes.get(self.offset).ok_or(UsbError::Corrupted)? as usize;
                let _tag = *self.bytes.get(self.offset + 1).ok_or(UsbError::Corrupted)?;
                self.offset = self
                    .offset
                    .checked_add(2 + size)
                    .ok_or(UsbError::Corrupted)?;
                if self.offset > self.bytes.len() {
                    return Err(UsbError::Corrupted);
                }
                continue;
            }
            let size_code = prefix & 0x03;
            let size = match size_code {
                0 => 0usize,
                1 => 1,
                2 => 2,
                _ => 4,
            };
            let kind = (prefix >> 2) & 0x03;
            let tag = prefix >> 4;
            let end = self.offset.checked_add(size).ok_or(UsbError::Corrupted)?;
            let data = self
                .bytes
                .get(self.offset..end)
                .ok_or(UsbError::Corrupted)?;
            self.offset = end;
            let unsigned = read_unsigned(data);
            let signed = read_signed(data);
            match kind {
                0 => self.main_item(tag, unsigned)?,
                1 => self.global_item(tag, unsigned, signed)?,
                2 => self.local_item(tag, unsigned)?,
                _ => return Err(UsbError::NotSupported),
            }
        }
        if !self.local.usages.is_empty()
            || self.local.usage_min.is_some()
            || self.local.usage_max.is_some()
        {
            // Trailing locals without a main item are malformed but harmless.
        }
        let mut input_report_ids: Vec<u8> = Vec::new();
        let mut report_size_bits: Vec<(u8, u32)> = Vec::new();
        for field in &self.fields {
            if field.report_type != HidReportType::Input {
                continue;
            }
            if !input_report_ids.contains(&field.report_id) {
                input_report_ids.push(field.report_id);
            }
            let bits = field.bit_offset + field.report_size.saturating_mul(field.report_count);
            match report_size_bits
                .iter_mut()
                .find(|(id, _)| *id == field.report_id)
            {
                Some((_, current)) => *current = (*current).max(bits),
                None => report_size_bits.push((field.report_id, bits)),
            }
        }
        input_report_ids.sort_unstable();
        let has_report_ids =
            input_report_ids.iter().any(|id| *id != 0) || input_report_ids.len() > 1;
        if !has_report_ids {
            input_report_ids.clear();
        }
        report_size_bits.sort_unstable_by_key(|(id, _)| *id);
        Ok(HidDescriptor {
            fields: self.fields,
            collections: self.collections,
            input_report_ids,
            report_size_bits,
        })
    }

    fn global_item(&mut self, tag: u8, unsigned: u32, signed: i32) -> Result<(), UsbError> {
        match tag {
            0x0 => self.global.usage_page = unsigned as u16,
            0x1 => self.global.logical_min = signed,
            0x2 => self.global.logical_max = signed,
            0x3..=0x6 => {}
            0x7 => self.global.report_size = unsigned,
            0x8 => {
                if unsigned == 0 || unsigned > 255 {
                    return Err(UsbError::Corrupted);
                }
                self.global.report_id = unsigned as u8;
            }
            0x9 => self.global.report_count = unsigned,
            0xa => {
                if self.stack.len() >= 4 {
                    return Err(UsbError::NoMemory);
                }
                self.stack.push(self.global);
            }
            0xb => {
                self.global = self.stack.pop().ok_or(UsbError::Corrupted)?;
            }
            _ => {}
        }
        Ok(())
    }

    fn local_item(&mut self, tag: u8, unsigned: u32) -> Result<(), UsbError> {
        match tag {
            0x0 => {
                let usage = decode_usage(unsigned, self.global.usage_page);
                if self.local.usages.len() >= MAX_FIELD_COUNT as usize {
                    return Err(UsbError::NoMemory);
                }
                self.local.usages.push(usage);
            }
            0x1 => self.local.usage_min = Some(usage_low16(unsigned)),
            0x2 => self.local.usage_max = Some(usage_low16(unsigned)),
            _ => {}
        }
        Ok(())
    }

    fn main_item(&mut self, tag: u8, flags: u32) -> Result<(), UsbError> {
        match tag {
            0x8 | 0x9 | 0xb => {
                let report_type = match tag {
                    0x8 => HidReportType::Input,
                    0x9 => HidReportType::Output,
                    _ => HidReportType::Feature,
                };
                self.push_field(report_type, flags)?;
            }
            0xa => {
                if self.collections.len() >= MAX_COLLECTIONS {
                    return Err(UsbError::NoMemory);
                }
                let collection_type = HidCollectionType::from_raw((flags & 0xff) as u8);
                let usage = self.local_usages().into_iter().next();
                self.collections.push(HidCollection {
                    collection_type,
                    usage,
                });
                self.reset_local();
            }
            0xc => {
                self.reset_local();
            }
            _ => {}
        }
        Ok(())
    }

    fn local_usages(&mut self) -> Vec<HidUsage> {
        let mut usages = core::mem::take(&mut self.local.usages);
        if usages.is_empty()
            && let (Some(min), Some(max)) = (self.local.usage_min, self.local.usage_max)
            && max >= min
        {
            for usage in min..=max {
                usages.push(HidUsage::new(self.global.usage_page, usage));
                if usages.len() >= MAX_FIELD_COUNT as usize {
                    break;
                }
            }
        }
        usages
    }

    fn reset_local(&mut self) {
        self.local = Local::default();
    }

    fn push_field(&mut self, report_type: HidReportType, flags: u32) -> Result<(), UsbError> {
        if self.fields.len() >= MAX_HID_FIELDS {
            return Err(UsbError::NoMemory);
        }
        let local_usages = self.local_usages();
        let usage_min = self
            .local
            .usage_min
            .map(u32::from)
            .or_else(|| local_usages.first().map(|usage| u32::from(usage.usage)))
            .unwrap_or(0);
        let usage_max = self
            .local
            .usage_max
            .map(u32::from)
            .or_else(|| local_usages.last().map(|usage| u32::from(usage.usage)))
            .unwrap_or(usage_min);
        let report_id = self.global.report_id;
        let bit_offset = {
            let entry = self
                .offsets
                .iter_mut()
                .find(|(kind, id, _)| *kind == report_type && *id == report_id);
            match entry {
                Some((_, _, offset)) => {
                    let current = *offset;
                    *offset = current.saturating_add(
                        self.global
                            .report_size
                            .saturating_mul(self.global.report_count),
                    );
                    current
                }
                None => {
                    self.offsets.push((report_type, report_id, 0));
                    let last = self.offsets.last_mut().ok_or(UsbError::NoMemory)?;
                    let next = self
                        .global
                        .report_size
                        .saturating_mul(self.global.report_count);
                    last.2 = next;
                    0
                }
            }
        };
        let field = HidField {
            report_type,
            report_id,
            bit_offset,
            report_size: self.global.report_size,
            report_count: self.global.report_count,
            logical_min: self.global.logical_min,
            logical_max: self.global.logical_max,
            usage_page: self.global.usage_page,
            usage_min,
            usage_max,
            flags: HidFieldFlags(flags),
            usages: local_usages,
        };
        self.fields.push(field);
        self.reset_local();
        Ok(())
    }
}

fn usage_low16(value: u32) -> u16 {
    if value > 0xffff {
        (value & 0xffff) as u16
    } else {
        value as u16
    }
}

fn decode_usage(value: u32, usage_page: u16) -> HidUsage {
    if value > 0xffff {
        HidUsage::new((value >> 16) as u16, (value & 0xffff) as u16)
    } else {
        HidUsage::new(usage_page, value as u16)
    }
}

fn read_unsigned(data: &[u8]) -> u32 {
    let mut value = 0u32;
    for (index, byte) in data.iter().enumerate().take(4) {
        value |= u32::from(*byte) << (8 * index);
    }
    value
}

fn read_signed(data: &[u8]) -> i32 {
    let value = read_unsigned(data);
    let bits = data.len() * 8;
    if bits == 0 || bits >= 32 {
        return value as i32;
    }
    let sign = 1u32 << (bits - 1);
    if value & sign != 0 {
        (value | !((1u32 << bits) - 1)) as i32
    } else {
        value as i32
    }
}

/// Neutral input event produced by the HID decoder.
pub type HidEvent = InputEvent;

/// Decode one HID usage to a neutral event kind and code.
pub fn decode_hid_usage(usage: HidUsage, relative: bool) -> Option<(EventType, u16)> {
    match usage.page {
        0x07 => hid_usage_to_keycode(usage.usage as u8).map(|code| (EventType::Key, code)),
        0x09 => button_usage_to_code(usage.usage).map(|code| (EventType::Button, code)),
        0x01 => {
            let (is_relative, code) = hid_axis_usage(usage.usage, relative)?;
            Some((
                if is_relative {
                    EventType::Rel
                } else {
                    EventType::Abs
                },
                code,
            ))
        }
        0x0c => consumer_usage_to_keycode(usage.usage).map(|code| (EventType::Key, code)),
        0x0d => match usage.usage {
            0x42 => Some((EventType::Button, button::TOUCH)),
            _ => None,
        },
        _ => None,
    }
}

/// Stateful input report decoder.
pub struct HidDecoder {
    descriptor: HidDescriptor,
    pressed_keys: Vec<u16>,
}

impl HidDecoder {
    /// Build a decoder from a parsed descriptor.
    pub fn new(descriptor: HidDescriptor) -> Self {
        Self {
            descriptor,
            pressed_keys: Vec::new(),
        }
    }

    /// Borrow the parsed descriptor.
    pub const fn descriptor(&self) -> &HidDescriptor {
        &self.descriptor
    }

    /// Device classification.
    pub fn kind(&self) -> HidDeviceKind {
        self.descriptor.kind()
    }

    /// Reset held-key state (for example after a reconnect).
    pub fn reset(&mut self) {
        self.pressed_keys.clear();
    }

    /// Decode one input report into neutral events.
    pub fn decode(&mut self, report: &[u8], out: &mut Vec<HidEvent>) {
        let (report_id, payload) = if self.descriptor.uses_report_ids() {
            match report.split_first() {
                Some((id, rest)) => (*id, rest),
                None => return,
            }
        } else {
            (0u8, report)
        };
        let mut current_keys: Vec<u16> = Vec::new();
        let mut events: Vec<HidEvent> = Vec::new();
        for field in &self.descriptor.fields {
            if field.report_type != HidReportType::Input
                || field.report_id != report_id
                || field.flags.is_constant()
                || field.report_size == 0
                || field.report_size > 32
            {
                continue;
            }
            let count = field.report_count.min(MAX_FIELD_COUNT);
            for index in 0..count {
                let bit_offset = field
                    .bit_offset
                    .saturating_add(field.report_size.saturating_mul(index));
                let Some(raw) = read_bits(payload, bit_offset, field.report_size) else {
                    continue;
                };
                let usage = field.usage_at(index);
                let signed = field.logical_min < 0;
                let value = if signed {
                    sign_extend(raw, field.report_size)
                } else {
                    raw as i32
                };
                if field.flags.is_array() && field.usage_page == 0x07
                    || field.flags.is_array() && field.usage_page == 0x0c
                {
                    // Usage-array field: the value is a usage index.
                    if raw == 0 && field.logical_min == 0 {
                        continue;
                    }
                    let usage = HidUsage::new(field.usage_page, raw as u16);
                    if let Some((EventType::Key, code)) = decode_hid_usage(usage, false)
                        && !current_keys.contains(&code)
                    {
                        current_keys.push(code);
                    }
                    continue;
                }
                if let Some((kind, code)) = decode_hid_usage(usage, field.flags.is_relative()) {
                    match kind {
                        EventType::Key | EventType::Button => {
                            let logical_min = field.logical_min;
                            let logical_max = field.logical_max;
                            let pressed = if logical_max > logical_min {
                                value != logical_min
                            } else {
                                value != 0
                            };
                            if pressed && !current_keys.contains(&code) {
                                current_keys.push(code);
                            }
                        }
                        EventType::Rel | EventType::Abs => {
                            if usage.page == 0x01 && usage.usage == 0x39 {
                                push_hat(value, field.logical_max, &mut events);
                                continue;
                            }
                            events.push(InputEvent::new(kind, code, value));
                        }
                        _ => {}
                    }
                }
            }
        }
        diff_keys(&self.pressed_keys, &current_keys, &mut events);
        self.pressed_keys = current_keys;
        if !events.is_empty() || !payload.is_empty() {
            events.push(InputEvent::new(EventType::Syn, syn::SYN_REPORT, 0));
        }
        out.extend_from_slice(&events);
    }
}

fn diff_keys(previous: &[u16], current: &[u16], events: &mut Vec<HidEvent>) {
    let kind = |code: u16| EventType::from_raw(EventType::Key.as_u16(), code);
    for &code in previous {
        if !current.contains(&code) {
            events.push(InputEvent::new(kind(code), code, key_state::RELEASE));
        }
    }
    for &code in current {
        if !previous.contains(&code) {
            events.push(InputEvent::new(kind(code), code, key_state::PRESS));
        }
    }
}

fn push_hat(value: i32, logical_max: i32, events: &mut Vec<HidEvent>) {
    if !(0..=7).contains(&value) || (logical_max >= 0 && value > logical_max) {
        events.push(InputEvent::new(EventType::Abs, hat::X, 0));
        events.push(InputEvent::new(EventType::Abs, hat::Y, 0));
        return;
    }
    let (x, y) = match value {
        0 => (0, -1),
        1 => (1, -1),
        2 => (1, 0),
        3 => (1, 1),
        4 => (0, 1),
        5 => (-1, 1),
        6 => (-1, 0),
        _ => (-1, -1),
    };
    events.push(InputEvent::new(EventType::Abs, hat::X, x));
    events.push(InputEvent::new(EventType::Abs, hat::Y, y));
}

fn read_bits(data: &[u8], bit_offset: u32, bit_size: u32) -> Option<u32> {
    if bit_size > 32 {
        return None;
    }
    let end = u64::from(bit_offset).checked_add(u64::from(bit_size))?;
    if end > (data.len() as u64) * 8 {
        return None;
    }
    let mut value = 0u32;
    for bit in 0..bit_size {
        let position = bit_offset + bit;
        let byte = data[(position / 8) as usize];
        let flag = (byte >> (position % 8)) & 1;
        value |= u32::from(flag) << bit;
    }
    Some(value)
}

fn sign_extend(value: u32, bits: u32) -> i32 {
    if bits == 0 || bits >= 32 {
        return value as i32;
    }
    let sign = 1u32 << (bits - 1);
    if value & sign != 0 {
        (value | !((1u32 << bits) - 1)) as i32
    } else {
        value as i32
    }
}
