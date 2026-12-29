//! Configurable firmware search-path policy and global hook.

use alloc::string::String;
use alloc::vec::Vec;

use kernel_core::sync::SpinLock;

use super::{FirmwareError, MAX_FIRMWARE_PATHS, MAX_FIRMWARE_ROOTS, validate_name};

fn validate_component(value: &str) -> Result<(), FirmwareError> {
    if value.is_empty()
        || value
            .bytes()
            .any(|byte| byte == 0 || byte < 0x20 || byte == 0x7f)
    {
        return Err(FirmwareError::InvalidName);
    }
    Ok(())
}

fn validate_release(release: &str) -> Result<(), FirmwareError> {
    if release
        .bytes()
        .any(|byte| byte == b'/' || byte == 0 || byte < 0x20 || byte == 0x7f)
    {
        return Err(FirmwareError::InvalidName);
    }
    Ok(())
}

fn build_path(root: &str, dirs: &[&str], name: &str) -> String {
    let mut path = String::new();
    let trimmed = root.trim_end_matches('/');
    if trimmed.is_empty() {
        path.push('/');
    } else {
        path.push_str(trimmed);
        path.push('/');
    }
    for dir in dirs {
        if !dir.is_empty() {
            path.push_str(dir);
            path.push('/');
        }
    }
    path.push_str(name);
    path
}

/// Relative directory selector used by one search-policy entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FirmwareDir {
    /// `<root>/<name>`.
    Base,
    /// `<root>/<release>/<name>` (skipped when release is empty).
    Release,
    /// `<root>/<updates>/<name>` (requires a configured updates directory).
    Updates,
    /// `<root>/<updates>/<release>/<name>` (requires updates and release).
    UpdatesRelease,
}

/// Configurable firmware search policy.
///
/// `roots` are searched in priority order; for each root the `order` entries
/// are expanded in order. The default (`neutral`) policy has no roots and no
/// sysfs root, so a native profile does not assume Linux paths until it
/// installs its own policy (or the Linux personality installs its profile).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FirmwarePaths {
    roots: Vec<String>,
    updates_dir: Option<String>,
    order: Vec<FirmwareDir>,
    sysfs_root: Option<String>,
}

impl Default for FirmwarePaths {
    fn default() -> Self {
        Self::neutral()
    }
}

impl FirmwarePaths {
    /// Empty policy with no roots and no candidate order.
    pub const fn empty() -> Self {
        Self {
            roots: Vec::new(),
            updates_dir: None,
            order: Vec::new(),
            sysfs_root: None,
        }
    }

    /// Neutral default policy: no roots, base filename order, no sysfs root.
    pub fn new() -> Self {
        Self::neutral()
    }

    /// Neutral default policy: no roots, base filename order, no sysfs root.
    pub fn neutral() -> Self {
        Self {
            roots: Vec::new(),
            updates_dir: None,
            order: alloc::vec![FirmwareDir::Base],
            sysfs_root: None,
        }
    }

    /// Append a search root; later roots have lower priority.
    pub fn push_root(&mut self, root: &str) {
        self.roots.push(String::from(root));
    }

    /// Configure the updates subdirectory name (for example `updates`).
    pub fn set_updates_dir(&mut self, dir: &str) {
        self.updates_dir = Some(String::from(dir));
    }

    /// Configure the candidate expansion order inside every root.
    pub fn set_order(&mut self, order: &[FirmwareDir]) {
        self.order = order.to_vec();
    }

    /// Configure the optional sysfs fallback root.
    pub fn set_sysfs_root(&mut self, root: &str) {
        self.sysfs_root = Some(String::from(root));
    }

    pub fn roots(&self) -> &[String] {
        &self.roots
    }

    pub fn order(&self) -> &[FirmwareDir] {
        &self.order
    }

    pub fn updates_dir(&self) -> Option<&str> {
        self.updates_dir.as_deref()
    }

    pub fn sysfs_root(&self) -> Option<&str> {
        self.sysfs_root.as_deref()
    }

    /// Build the candidate paths for `name` according to this policy.
    pub fn candidate_paths(
        &self,
        name: &str,
        release: &str,
        out: &mut [String; MAX_FIRMWARE_PATHS],
    ) -> Result<usize, FirmwareError> {
        validate_name(name)?;
        validate_release(release)?;
        if self.roots.len() > MAX_FIRMWARE_ROOTS {
            return Err(FirmwareError::NoMemory);
        }
        let updates = match self.updates_dir.as_deref() {
            Some(dir) => {
                validate_component(dir)?;
                Some(dir.trim_end_matches('/'))
            }
            None => None,
        };
        let mut count = 0usize;
        for root in &self.roots {
            validate_component(root)?;
            for entry in &self.order {
                let path = match entry {
                    FirmwareDir::Base => Some(build_path(root, &[], name)),
                    FirmwareDir::Release if !release.is_empty() => {
                        Some(build_path(root, &[release], name))
                    }
                    FirmwareDir::Release => None,
                    FirmwareDir::Updates => updates.map(|dir| build_path(root, &[dir], name)),
                    FirmwareDir::UpdatesRelease if !release.is_empty() => {
                        updates.map(|dir| build_path(root, &[dir, release], name))
                    }
                    FirmwareDir::UpdatesRelease => None,
                };
                let Some(path) = path else {
                    continue;
                };
                if count >= out.len() {
                    return Err(FirmwareError::NoMemory);
                }
                out[count] = path;
                count += 1;
            }
        }
        Ok(count)
    }

    pub fn sysfs_directory(&self, name: &str) -> Result<String, FirmwareError> {
        validate_name(name)?;
        let root = self.sysfs_root.as_deref().ok_or(FirmwareError::NotFound)?;
        validate_component(root)?;
        Ok(build_path(root, &[], name))
    }

    pub fn sysfs_loading_path(&self, name: &str) -> Result<String, FirmwareError> {
        Ok(alloc::format!("{}/loading", self.sysfs_directory(name)?))
    }

    pub fn sysfs_data_path(&self, name: &str) -> Result<String, FirmwareError> {
        Ok(alloc::format!("{}/data", self.sysfs_directory(name)?))
    }
}

static FIRMWARE_PATHS: SpinLock<Option<FirmwarePaths>> = SpinLock::new(None);

/// Install the active firmware search policy (hook called by the profile).
pub fn set_firmware_paths(paths: FirmwarePaths) {
    *FIRMWARE_PATHS.lock() = Some(paths);
}

/// Clear the active policy; tests and profile teardown use this.
pub fn clear_firmware_paths() {
    *FIRMWARE_PATHS.lock() = None;
}

/// Snapshot of the installed policy, or the neutral default.
pub fn firmware_paths() -> FirmwarePaths {
    FIRMWARE_PATHS
        .lock()
        .clone()
        .unwrap_or_else(FirmwarePaths::neutral)
}

/// Build candidate paths using the installed policy.
pub fn candidate_paths(
    name: &str,
    release: &str,
    out: &mut [String; MAX_FIRMWARE_PATHS],
) -> Result<usize, FirmwareError> {
    firmware_paths().candidate_paths(name, release, out)
}

/// Build candidate paths using an explicit policy.
pub fn candidate_paths_with(
    paths: &FirmwarePaths,
    name: &str,
    release: &str,
    out: &mut [String; MAX_FIRMWARE_PATHS],
) -> Result<usize, FirmwareError> {
    paths.candidate_paths(name, release, out)
}

/// Sysfs fallback directory for a firmware name using the installed policy.
pub fn sysfs_directory(name: &str) -> Result<String, FirmwareError> {
    firmware_paths().sysfs_directory(name)
}

/// Sysfs fallback `loading` attribute path.
pub fn sysfs_loading_path(name: &str) -> Result<String, FirmwareError> {
    firmware_paths().sysfs_loading_path(name)
}

/// Sysfs fallback `data` attribute path.
pub fn sysfs_data_path(name: &str) -> Result<String, FirmwareError> {
    firmware_paths().sysfs_data_path(name)
}
