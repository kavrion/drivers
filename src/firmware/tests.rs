use super::*;
use std::collections::BTreeMap;

struct MockSource {
    files: BTreeMap<String, Vec<u8>>,
    fail_io: BTreeMap<String, bool>,
}

impl MockSource {
    fn new() -> Self {
        Self {
            files: BTreeMap::new(),
            fail_io: BTreeMap::new(),
        }
    }

    fn add(&mut self, path: &str, data: &[u8]) {
        self.files.insert(String::from(path), data.to_vec());
    }
}

impl FirmwareSource for MockSource {
    fn fetch(
        &mut self,
        path: &str,
        max_bytes: usize,
        out: &mut Vec<u8>,
    ) -> Result<usize, FirmwareError> {
        if self.fail_io.get(path).copied().unwrap_or(false) {
            return Err(FirmwareError::Io);
        }
        let data = self.files.get(path).ok_or(FirmwareError::NotFound)?;
        if data.len() > max_bytes {
            return Err(FirmwareError::TooLarge);
        }
        out.clear();
        out.extend_from_slice(data);
        Ok(data.len())
    }
}

fn sample_paths() -> FirmwarePaths {
    let mut paths = FirmwarePaths::new();
    paths.push_root("/fw");
    paths.set_updates_dir("updates");
    paths.set_order(&[
        FirmwareDir::UpdatesRelease,
        FirmwareDir::Updates,
        FirmwareDir::Release,
        FirmwareDir::Base,
    ]);
    paths.set_sysfs_root("/sys/fw");
    paths
}

fn empty_paths() -> [String; MAX_FIRMWARE_PATHS] {
    core::array::from_fn(|_| String::new())
}

#[test]
fn validates_firmware_names() {
    assert_eq!(validate_name("iwlwifi-cc-a0-72.ucode"), Ok(()));
    assert_eq!(validate_name("intel/ibt-20-1.sfi"), Ok(()));
    for bad in [
        "",
        "/firmware/x",
        "a//b",
        "../etc/passwd",
        "a/../b",
        "a/",
        "a\\b",
        "a\0b",
        "a\nb",
    ] {
        assert_eq!(
            validate_name(bad),
            Err(FirmwareError::InvalidName),
            "{bad:?}"
        );
    }
    let long = "x".repeat(MAX_FIRMWARE_NAME + 1);
    assert_eq!(validate_name(&long), Err(FirmwareError::InvalidName));
}

#[test]
fn default_policy_is_neutral_without_linux_paths() {
    let paths = FirmwarePaths::default();
    assert!(paths.roots().is_empty());
    assert_eq!(paths.sysfs_root(), None);
    let mut out = empty_paths();
    assert_eq!(
        paths.candidate_paths("firmware.bin", "6.1", &mut out),
        Ok(0)
    );
    assert_eq!(
        paths.sysfs_directory("firmware.bin"),
        Err(FirmwareError::NotFound)
    );
    assert_eq!(firmware_paths(), FirmwarePaths::default());
}

#[test]
fn builds_configured_search_order() {
    let paths = sample_paths();
    let mut out = empty_paths();
    let count = paths
        .candidate_paths("iwlwifi-cc-a0-72.ucode", "0.1.0-kavrion", &mut out)
        .unwrap();
    assert_eq!(count, 4);
    assert_eq!(out[0], "/fw/updates/0.1.0-kavrion/iwlwifi-cc-a0-72.ucode");
    assert_eq!(out[1], "/fw/updates/iwlwifi-cc-a0-72.ucode");
    assert_eq!(out[2], "/fw/0.1.0-kavrion/iwlwifi-cc-a0-72.ucode");
    assert_eq!(out[3], "/fw/iwlwifi-cc-a0-72.ucode");

    let count = paths
        .candidate_paths("rtl_nic/rtl8168h-2.fw", "", &mut out)
        .unwrap();
    assert_eq!(count, 2);
    assert_eq!(out[0], "/fw/updates/rtl_nic/rtl8168h-2.fw");
    assert_eq!(out[1], "/fw/rtl_nic/rtl8168h-2.fw");
    assert_eq!(
        paths.candidate_paths("../x", "", &mut out),
        Err(FirmwareError::InvalidName)
    );
}

#[test]
fn roots_and_order_are_configurable() {
    let mut paths = FirmwarePaths::new();
    paths.push_root("/a");
    paths.push_root("/b");
    paths.set_order(&[FirmwareDir::Base]);
    let mut out = empty_paths();
    assert_eq!(paths.candidate_paths("fw.bin", "", &mut out), Ok(2));
    assert_eq!(out[0], "/a/fw.bin");
    assert_eq!(out[1], "/b/fw.bin");

    let mut reversed = FirmwarePaths::empty();
    reversed.push_root("/b");
    reversed.push_root("/a");
    reversed.set_order(&[FirmwareDir::Base]);
    assert_eq!(reversed.candidate_paths("fw.bin", "", &mut out), Ok(2));
    assert_eq!(out[0], "/b/fw.bin");
    assert_eq!(out[1], "/a/fw.bin");
}

#[test]
fn candidate_capacity_is_bounded() {
    let mut paths = FirmwarePaths::empty();
    for _ in 0..MAX_FIRMWARE_ROOTS {
        paths.push_root("/fw");
    }
    paths.set_updates_dir("updates");
    paths.set_order(&[
        FirmwareDir::UpdatesRelease,
        FirmwareDir::Updates,
        FirmwareDir::Release,
        FirmwareDir::Base,
    ]);
    let mut out = empty_paths();
    assert_eq!(
        paths.candidate_paths("fw.bin", "6.1", &mut out),
        Err(FirmwareError::NoMemory)
    );
}

#[test]
fn resolves_first_existing_candidate() {
    let paths = sample_paths();
    let mut source = MockSource::new();
    source.add("/fw/updates/rtl_nic/rtl8168h-2.fw", &[1, 2, 3]);
    source.add("/fw/rtl_nic/rtl8168h-2.fw", &[9]);
    source
        .fail_io
        .insert("/fw/updates/rtl_nic/rtl8168h-2.fw".into(), true);
    let mut out = Vec::new();
    let size = load_from_source_with(
        &paths,
        &mut source,
        "rtl_nic/rtl8168h-2.fw",
        "6.1",
        &mut out,
    )
    .unwrap();
    assert_eq!(size, 1);
    assert_eq!(out, vec![9]);

    let error =
        load_from_source_with(&paths, &mut source, "missing.bin", "6.1", &mut out).unwrap_err();
    assert_eq!(error, FirmwareError::NotFound);
}

#[test]
fn installed_policy_is_used_by_global_helpers() {
    set_firmware_paths(sample_paths());
    let mut source = MockSource::new();
    source.add("/fw/fw.bin", &[7, 7]);
    let mut out = Vec::new();
    assert_eq!(load_from_source(&mut source, "fw.bin", "", &mut out), Ok(2));
    assert_eq!(
        sysfs_loading_path("fw.bin").unwrap(),
        "/sys/fw/fw.bin/loading"
    );
    clear_firmware_paths();
    assert_eq!(sysfs_loading_path("fw.bin"), Err(FirmwareError::NotFound));
    assert_eq!(
        load_from_source(&mut source, "fw.bin", "", &mut out),
        Err(FirmwareError::NotFound)
    );
}

#[test]
fn uevent_and_sysfs_paths() {
    let message = uevent_message("intel/ibt-20-1.sfi", Some("pci:v00008086d0000095E")).unwrap();
    let fields: Vec<&[u8]> = message
        .split(|byte| *byte == 0)
        .filter(|s| !s.is_empty())
        .collect();
    assert_eq!(fields[0], b"ACTION=add");
    assert_eq!(fields[1], b"SUBSYSTEM=firmware");
    assert_eq!(fields[2], b"FIRMWARE=intel/ibt-20-1.sfi");
    assert_eq!(fields[3], b"MODALIAS=pci:v00008086d0000095E");
    assert!(message.ends_with(&[0]));
    set_firmware_paths(sample_paths());
    assert_eq!(
        sysfs_loading_path("iwlwifi-cc-a0-72.ucode").unwrap(),
        "/sys/fw/iwlwifi-cc-a0-72.ucode/loading"
    );
    assert_eq!(
        sysfs_data_path("iwlwifi-cc-a0-72.ucode").unwrap(),
        "/sys/fw/iwlwifi-cc-a0-72.ucode/data"
    );
    clear_firmware_paths();
    assert_eq!(
        uevent_message("/abs", None),
        Err(FirmwareError::InvalidName)
    );
}

#[test]
fn loader_tracks_requests_and_timeouts() {
    let mut loader = FirmwareLoader::new();
    assert!(loader.is_empty());
    loader.request("wifi.bin", 1000, Some(500)).unwrap();
    assert_eq!(
        loader.find("wifi.bin").unwrap().state,
        FirmwareState::Requested
    );
    assert_eq!(loader.find("wifi.bin").unwrap().attempts, 1);
    // Duplicate request while in flight does not reset state or attempts.
    loader.request("wifi.bin", 2000, None).unwrap();
    assert_eq!(loader.find("wifi.bin").unwrap().requested_at_ms, 1000);

    loader.begin_loading("wifi.bin").unwrap();
    assert_eq!(
        loader.find("wifi.bin").unwrap().state,
        FirmwareState::Loading
    );
    assert!(!loader.is_timed_out("wifi.bin", 1499));
    assert!(loader.is_timed_out("wifi.bin", 1500));
    assert_eq!(loader.expire(1500), 1);
    assert_eq!(
        loader.find("wifi.bin").unwrap().state,
        FirmwareState::Failed
    );

    // Re-request after failure resets timestamp and increments attempts.
    loader.request("wifi.bin", 3000, Some(100)).unwrap();
    assert_eq!(loader.find("wifi.bin").unwrap().attempts, 2);
    loader.request("wifi.bin", 3000, Some(100)).unwrap();
    loader.begin_loading("wifi.bin").unwrap();
    loader.complete("wifi.bin", 42).unwrap();
    assert_eq!(
        loader.find("wifi.bin").unwrap().state,
        FirmwareState::Complete
    );
    assert_eq!(loader.find("wifi.bin").unwrap().size, 42);
    assert_eq!(loader.expire(99_999), 0);
    assert_eq!(
        loader.complete("wifi.bin", MAX_FIRMWARE_BYTES + 1),
        Err(FirmwareError::TooLarge)
    );
    assert_eq!(
        loader.find("wifi.bin").unwrap().state,
        FirmwareState::Failed
    );
    assert_eq!(loader.complete("missing", 1), Err(FirmwareError::NotFound));
    assert_eq!(
        loader.begin_loading("missing"),
        Err(FirmwareError::NotFound)
    );
}

#[test]
fn loader_is_bounded_and_reaps_finished_entries() {
    let mut loader = FirmwareLoader::new();
    for index in 0..MAX_FIRMWARE_REQUESTS {
        let name = alloc::format!("fw{index}.bin");
        loader.request(&name, 0, None).unwrap();
    }
    assert_eq!(
        loader.request("overflow.bin", 0, None),
        Err(FirmwareError::NoMemory)
    );
    loader.complete("fw0.bin", 16).unwrap();
    loader.cancel("fw1.bin").unwrap();
    assert_eq!(loader.reap(), 2);
    assert_eq!(loader.len(), MAX_FIRMWARE_REQUESTS - 2);
    assert!(loader.find("fw2.bin").is_some());
}

#[test]
fn request_and_load_end_to_end() {
    set_firmware_paths(sample_paths());
    let mut source = MockSource::new();
    source.add("/fw/fw.bin", &[0xaa; 32]);
    let mut loader = FirmwareLoader::new();
    assert_eq!(
        request_and_load(&mut loader, &mut source, "fw.bin", "test", 10).unwrap(),
        32
    );
    assert_eq!(
        loader.find("fw.bin").unwrap().state,
        FirmwareState::Complete
    );

    assert_eq!(
        request_and_load(&mut loader, &mut source, "missing.bin", "test", 20),
        Err(FirmwareError::NotFound)
    );
    assert_eq!(
        loader.find("missing.bin").unwrap().state,
        FirmwareState::Failed
    );
    assert_eq!(
        request_and_load(&mut loader, &mut source, "../bad", "test", 30),
        Err(FirmwareError::InvalidName)
    );
    clear_firmware_paths();
}
