//! Neutral firmware blob request service, configurable search paths and uevent plumbing.
//!
//! Drivers ask for firmware by a relative name (for example
//! `iwlwifi-cc-a0-72.ucode`). [`FirmwareLoader`] tracks bounded request state
//! (idle, requested, loading, done/failed), produces the NUL-separated kernel
//! uevent message (`ACTION`, `SUBSYSTEM=firmware`, `FIRMWARE=...`,
//! `MODALIAS=...`) and exposes configurable sysfs fallback paths.
//!
//! Search roots and directory order are policy, not driver assumptions: the
//! neutral default [`FirmwarePaths::default`] has no roots (an unconfigured
//! profile loads nothing). A personality or platform hook installs its policy
//! with [`set_firmware_paths`]; the Linux profile configures its standard
//! firmware root and search order from `abi-linux`.
//!
//! File-system access is abstracted by [`FirmwareSource`]: the kernel adapter
//! reads through VFS and host tests supply an in-memory map. No Wi-Fi/Bluetooth
//! radio protocol is implemented here; this module is the shared foundation
//! those drivers need.

use alloc::string::String;
use alloc::vec::Vec;
use core::fmt;

use kernel_core::KernelError;

/// Maximum firmware name length accepted from a driver.
pub const MAX_FIRMWARE_NAME: usize = 128;
/// Maximum size of one firmware blob kept in memory.
pub const MAX_FIRMWARE_BYTES: usize = 8 * 1024 * 1024;
/// Maximum number of concurrent requests tracked.
pub const MAX_FIRMWARE_REQUESTS: usize = 16;
/// Maximum number of search-path candidates returned.
pub const MAX_FIRMWARE_PATHS: usize = 8;
/// Maximum number of configured firmware roots.
pub const MAX_FIRMWARE_ROOTS: usize = 4;
/// Default timeout for a userspace/sysfs fallback request in milliseconds.
pub const DEFAULT_FIRMWARE_TIMEOUT_MS: u32 = 60_000;

/// Firmware request errors.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareError {
    /// Name is empty, absolute, too long or contains `..`/control bytes.
    InvalidName,
    /// Blob exceeds [`MAX_FIRMWARE_BYTES`].
    TooLarge,
    /// No candidate path exists in the source.
    NotFound,
    /// Userspace did not provide the blob before the deadline.
    Timeout,
    /// Request was cancelled.
    Cancelled,
    /// The source returned an I/O error.
    Io,
    /// Request table is full or memory is exhausted.
    NoMemory,
}

impl From<FirmwareError> for KernelError {
    fn from(error: FirmwareError) -> Self {
        match error {
            FirmwareError::InvalidName => KernelError::InvalidArgument,
            FirmwareError::TooLarge => KernelError::InvalidArgument,
            FirmwareError::NotFound => KernelError::NotFound,
            FirmwareError::Timeout => KernelError::Timeout,
            FirmwareError::Cancelled => KernelError::Interrupted,
            FirmwareError::Io => KernelError::Io,
            FirmwareError::NoMemory => KernelError::NoMemory,
        }
    }
}

impl fmt::Display for FirmwareError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Self::InvalidName => "invalid firmware name",
            Self::TooLarge => "firmware blob too large",
            Self::NotFound => "firmware not found",
            Self::Timeout => "firmware request timed out",
            Self::Cancelled => "firmware request cancelled",
            Self::Io => "firmware source I/O error",
            Self::NoMemory => "firmware request table full",
        };
        f.write_str(text)
    }
}

/// Validate a relative firmware name.
///
/// Rejects empty names, absolute paths, `..` components, duplicate slashes,
/// backslashes, NUL and control bytes, and names longer than
/// [`MAX_FIRMWARE_NAME`].
pub fn validate_name(name: &str) -> Result<(), FirmwareError> {
    if name.is_empty() || name.len() > MAX_FIRMWARE_NAME {
        return Err(FirmwareError::InvalidName);
    }
    if name.starts_with('/') || name.ends_with('/') {
        return Err(FirmwareError::InvalidName);
    }
    for byte in name.bytes() {
        if byte == 0 || byte < 0x20 || byte == 0x7f || byte == b'\\' {
            return Err(FirmwareError::InvalidName);
        }
    }
    for part in name.split('/') {
        if part.is_empty() || part == "." || part == ".." {
            return Err(FirmwareError::InvalidName);
        }
    }
    Ok(())
}

mod paths;

pub use paths::{
    FirmwareDir, FirmwarePaths, candidate_paths, candidate_paths_with, clear_firmware_paths,
    firmware_paths, set_firmware_paths, sysfs_data_path, sysfs_directory, sysfs_loading_path,
};

/// Build the NUL-separated uevent environment for a firmware request.
///
/// Format matches the kernel kobject uevent stream:
/// `ACTION=add\0SUBSYSTEM=firmware\0FIRMWARE=<name>\0[MODALIAS=<alias>\0]`.
pub fn uevent_message(name: &str, modalias: Option<&str>) -> Result<Vec<u8>, FirmwareError> {
    validate_name(name)?;
    let mut message = Vec::new();
    message.extend_from_slice(b"ACTION=add");
    message.push(0);
    message.extend_from_slice(b"SUBSYSTEM=firmware");
    message.push(0);
    message.extend_from_slice(b"FIRMWARE=");
    message.extend_from_slice(name.as_bytes());
    message.push(0);
    if let Some(modalias) = modalias
        && !modalias.is_empty()
        && !modalias.bytes().any(|b| b == 0 || b < 0x20)
    {
        message.extend_from_slice(b"MODALIAS=");
        message.extend_from_slice(modalias.as_bytes());
        message.push(0);
    }
    Ok(message)
}

/// Read-only firmware backend.
pub trait FirmwareSource {
    /// Read `path` into `out`, refusing blobs larger than `max_bytes`.
    fn fetch(
        &mut self,
        path: &str,
        max_bytes: usize,
        out: &mut Vec<u8>,
    ) -> Result<usize, FirmwareError>;
}

/// Resolve `name` using an explicit policy and load the first existing blob.
pub fn load_from_source_with<S: FirmwareSource>(
    paths: &FirmwarePaths,
    source: &mut S,
    name: &str,
    release: &str,
    out: &mut Vec<u8>,
) -> Result<usize, FirmwareError> {
    let mut candidates: [String; MAX_FIRMWARE_PATHS] = core::array::from_fn(|_| String::new());
    let count = paths.candidate_paths(name, release, &mut candidates)?;
    let mut last_error = FirmwareError::NotFound;
    for path in &candidates[..count] {
        match source.fetch(path, MAX_FIRMWARE_BYTES, out) {
            Ok(size) => return Ok(size),
            Err(FirmwareError::NotFound) => continue,
            Err(FirmwareError::Io) => {
                last_error = FirmwareError::Io;
                continue;
            }
            Err(error) => return Err(error),
        }
    }
    Err(last_error)
}

/// Resolve `name` using the installed policy and load the first existing blob.
pub fn load_from_source<S: FirmwareSource>(
    source: &mut S,
    name: &str,
    release: &str,
    out: &mut Vec<u8>,
) -> Result<usize, FirmwareError> {
    let paths = firmware_paths();
    load_from_source_with(&paths, source, name, release, out)
}

/// State of one firmware request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareState {
    Requested,
    Loading,
    Complete,
    Failed,
    Cancelled,
}

/// One tracked firmware request.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwareRequest {
    pub name: String,
    pub state: FirmwareState,
    pub requested_at_ms: u64,
    pub timeout_ms: u32,
    pub size: usize,
    pub attempts: u32,
}

/// Bounded request table for firmware loading.
#[derive(Default)]
pub struct FirmwareLoader {
    entries: Vec<FirmwareRequest>,
    max_timeout_ms: u32,
}

impl FirmwareLoader {
    /// Create an empty loader with [`DEFAULT_FIRMWARE_TIMEOUT_MS`] fallback.
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            max_timeout_ms: DEFAULT_FIRMWARE_TIMEOUT_MS,
        }
    }

    /// Number of tracked requests.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the request table is empty.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Borrow all requests in request order.
    pub fn requests(&self) -> &[FirmwareRequest] {
        &self.entries
    }

    /// Find a request by name.
    pub fn find(&self, name: &str) -> Option<&FirmwareRequest> {
        self.entries.iter().find(|entry| entry.name == name)
    }

    /// Request a firmware blob at `now_ms`.
    ///
    /// Duplicate requests for the same name reuse the existing entry; a
    /// completed entry is reset to `Requested` if requested again after a
    /// failure, while an in-flight/completed request is returned unchanged.
    pub fn request(
        &mut self,
        name: &str,
        now_ms: u64,
        timeout_ms: Option<u32>,
    ) -> Result<&FirmwareRequest, FirmwareError> {
        validate_name(name)?;
        if let Some(index) = self.entries.iter().position(|entry| entry.name == name) {
            let entry = &mut self.entries[index];
            if matches!(
                entry.state,
                FirmwareState::Failed | FirmwareState::Cancelled
            ) {
                entry.state = FirmwareState::Requested;
                entry.requested_at_ms = now_ms;
                entry.timeout_ms = timeout_ms.unwrap_or(self.max_timeout_ms);
                entry.attempts = entry.attempts.saturating_add(1);
            }
            return Ok(entry);
        }
        if self.entries.len() >= MAX_FIRMWARE_REQUESTS {
            return Err(FirmwareError::NoMemory);
        }
        self.entries.push(FirmwareRequest {
            name: String::from(name),
            state: FirmwareState::Requested,
            requested_at_ms: now_ms,
            timeout_ms: timeout_ms.unwrap_or(self.max_timeout_ms),
            size: 0,
            attempts: 1,
        });
        self.entries.last().ok_or(FirmwareError::NoMemory)
    }

    fn entry_mut(&mut self, name: &str) -> Option<&mut FirmwareRequest> {
        self.entries.iter_mut().find(|entry| entry.name == name)
    }

    /// Mark a requested firmware as being loaded by userspace/sysfs.
    pub fn begin_loading(&mut self, name: &str) -> Result<(), FirmwareError> {
        let entry = self.entry_mut(name).ok_or(FirmwareError::NotFound)?;
        if entry.state != FirmwareState::Requested {
            return Err(FirmwareError::InvalidName);
        }
        entry.state = FirmwareState::Loading;
        Ok(())
    }

    /// Complete a request with a blob of `size` bytes.
    pub fn complete(&mut self, name: &str, size: usize) -> Result<(), FirmwareError> {
        if size > MAX_FIRMWARE_BYTES {
            self.fail(name, FirmwareError::TooLarge)?;
            return Err(FirmwareError::TooLarge);
        }
        let entry = self.entry_mut(name).ok_or(FirmwareError::NotFound)?;
        if matches!(entry.state, FirmwareState::Complete) {
            return Ok(());
        }
        entry.size = size;
        entry.state = FirmwareState::Complete;
        Ok(())
    }

    /// Mark a request as failed with `error`.
    pub fn fail(&mut self, name: &str, _error: FirmwareError) -> Result<(), FirmwareError> {
        let entry = self.entry_mut(name).ok_or(FirmwareError::NotFound)?;
        entry.state = FirmwareState::Failed;
        entry.size = 0;
        Ok(())
    }

    /// Cancel a request.
    pub fn cancel(&mut self, name: &str) -> Result<(), FirmwareError> {
        let entry = self.entry_mut(name).ok_or(FirmwareError::NotFound)?;
        entry.state = FirmwareState::Cancelled;
        entry.size = 0;
        Ok(())
    }

    /// Drop completed/failed/cancelled entries, keeping in-flight requests.
    pub fn reap(&mut self) -> usize {
        let before = self.entries.len();
        self.entries.retain(|entry| {
            matches!(
                entry.state,
                FirmwareState::Requested | FirmwareState::Loading
            )
        });
        before - self.entries.len()
    }

    /// Expire requests whose timeout elapsed at `now_ms`.
    ///
    /// Returns the number of timed-out requests. Timeouts are only applied to
    /// `Requested` and `Loading` entries; completed requests are untouched.
    pub fn expire(&mut self, now_ms: u64) -> usize {
        let mut expired = 0usize;
        for entry in &mut self.entries {
            if matches!(
                entry.state,
                FirmwareState::Requested | FirmwareState::Loading
            ) && now_ms.saturating_sub(entry.requested_at_ms) >= u64::from(entry.timeout_ms)
            {
                entry.state = FirmwareState::Failed;
                entry.size = 0;
                expired += 1;
            }
        }
        expired
    }

    /// Whether the request for `name` timed out at `now_ms`.
    pub fn is_timed_out(&self, name: &str, now_ms: u64) -> bool {
        self.find(name).is_some_and(|entry| {
            matches!(
                entry.state,
                FirmwareState::Requested | FirmwareState::Loading
            ) && now_ms.saturating_sub(entry.requested_at_ms) >= u64::from(entry.timeout_ms)
        })
    }
}

/// Load a firmware blob from a source and record it in a loader.
pub fn request_and_load<S: FirmwareSource>(
    loader: &mut FirmwareLoader,
    source: &mut S,
    name: &str,
    release: &str,
    now_ms: u64,
) -> Result<usize, FirmwareError> {
    loader.request(name, now_ms, None)?;
    loader.begin_loading(name)?;
    let mut data = Vec::new();
    match load_from_source(source, name, release, &mut data) {
        Ok(size) => {
            loader.complete(name, size)?;
            Ok(size)
        }
        Err(error) => {
            loader.fail(name, error)?;
            Err(error)
        }
    }
}

#[cfg(test)]
mod tests;
