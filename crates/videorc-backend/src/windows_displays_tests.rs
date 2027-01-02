use std::time::{Duration, Instant};

use super::*;

const LEFT_PATH: &str =
    r"\\?\DISPLAY#ABC1234#5&1a2b3c4d&0&UID4352#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
const RIGHT_PATH: &str =
    r"\\?\DISPLAY#ABC1234#5&1a2b3c4d&0&UID4353#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";

/// An EDID block with a serial number and, when given, a serial text.
fn edid(serial: u32, text: Option<&str>) -> Vec<u8> {
    let mut block = vec![0; 128];
    block[..8].copy_from_slice(&[0, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0]);
    block[8..12].copy_from_slice(&[0x04, 0x43, 0x34, 0x12]);
    block[12..16].copy_from_slice(&serial.to_le_bytes());
    if let Some(text) = text {
        block[72..77].copy_from_slice(&[0, 0, 0, 0xff, 0]);
        block[77..77 + text.len()].copy_from_slice(text.as_bytes());
    }
    block
}

fn key(path: &str, serial: u32) -> WindowsMonitorKey {
    WindowsMonitorKey::new(path, Some(&edid(serial, None)))
}

fn left() -> WindowsMonitorKey {
    key(LEFT_PATH, 1)
}

fn right() -> WindowsMonitorKey {
    key(RIGHT_PATH, 2)
}

fn display(key: Option<WindowsMonitorKey>, output_index: u32) -> AttachedDisplay {
    AttachedDisplay {
        key,
        adapter_index: 0,
        adapter_luid: 0x3f1,
        output_index,
        gdi_name: format!(r"\\.\DISPLAY{}", output_index + 1),
        monitor: 0x1000 + output_index as isize,
        place: Some((output_index as i32 * 1920, 0)),
        friendly_name: Some("Acme 27".to_string()),
        adapter_name: None,
        width: Some(1920),
        height: Some(1080),
    }
}

/// The monitors attached, in DXGI order.
fn attached(keys: &[WindowsMonitorKey]) -> DisplaySnapshot {
    DisplaySnapshot {
        displays: keys
            .iter()
            .enumerate()
            .map(|(index, key)| display(Some(*key), index as u32))
            .collect(),
        remembered_monitors: Some(keys.len()),
    }
}

fn saved(key: WindowsMonitorKey) -> WindowsScreenId {
    WindowsScreenId::parse(&key.screen_id()).expect("a listed ID parses")
}

#[test]
fn an_unplugged_first_monitor_never_becomes_the_one_that_moved_up() {
    let both = attached(&[left(), right()]);
    assert_eq!(both.find(saved(left())).unwrap().output_index, 0);

    // Windows gives the remaining monitor output 0.
    let one = attached(&[right()]);
    assert_eq!(one.displays[0].output_index, 0);
    assert_eq!(one.find(saved(left())), Err(ScreenLookupError::NotAttached));
    assert_eq!(
        ddagrab_output_index(&one, saved(left())),
        Err(DdagrabOutputError::Lookup(ScreenLookupError::NotAttached))
    );
    // The other monitor's own ID follows it to its new number.
    assert_eq!(ddagrab_output_index(&one, saved(right())), Ok(0));

    // Plugged in again, it is found again.
    assert_eq!(both.find(saved(left())).unwrap().key, Some(left()));
}

#[test]
fn reordered_monitors_are_followed() {
    let id = saved(right());
    assert_eq!(
        ddagrab_output_index(&attached(&[left(), right()]), id),
        Ok(1)
    );
    assert_eq!(
        ddagrab_output_index(&attached(&[right(), left()]), id),
        Ok(0)
    );
}

#[test]
fn a_restart_that_renumbers_the_adapter_finds_the_same_monitor() {
    let mut after = attached(&[left(), right()]);
    for display in &mut after.displays {
        display.adapter_luid = 0xbeef;
        display.monitor += 0x500;
    }
    assert_eq!(after.find(saved(right())).unwrap().output_index, 1);
}

#[test]
fn two_identical_monitors_stay_apart() {
    // Same model, no serial in either: the connector tells them apart.
    let first = WindowsMonitorKey::new(LEFT_PATH, Some(&edid(0, None)));
    let second = WindowsMonitorKey::new(RIGHT_PATH, Some(&edid(0, None)));
    assert_ne!(first, second);
    assert_eq!(
        attached(&[second]).find(saved(first)),
        Err(ScreenLookupError::NotAttached)
    );

    // Swapped cables: the other monitor is on the chosen one's connector.
    let swapped = attached(&[key(LEFT_PATH, 2), key(RIGHT_PATH, 1)]);
    assert_eq!(
        swapped.find(saved(left())),
        Err(ScreenLookupError::NotAttached)
    );
    let by_text = |text| WindowsMonitorKey::new(LEFT_PATH, Some(&edid(0, Some(text))));
    assert_ne!(by_text("SN-A"), by_text("SN-B"));
}

#[test]
fn monitors_windows_cannot_tell_apart_are_neither() {
    assert_eq!(
        attached(&[left(), left()]).find(saved(left())),
        Err(ScreenLookupError::NotAttached)
    );
}

#[test]
fn the_identity_ignores_case_and_the_rest_of_the_edid() {
    let mut toggled = edid(1, None);
    toggled[24] = 0x7f;
    toggled[127] = 0x55;
    assert_eq!(
        WindowsMonitorKey::new(&LEFT_PATH.to_uppercase(), Some(&toggled)),
        left()
    );
    // A block that is no EDID adds nothing.
    assert_eq!(
        WindowsMonitorKey::new(LEFT_PATH, Some(&[1, 2, 3])),
        WindowsMonitorKey::new(LEFT_PATH, None)
    );
}

#[test]
fn an_id_says_nothing_about_the_monitor() {
    let id = WindowsMonitorKey::new(LEFT_PATH, Some(&edid(1, Some("SECRET")))).screen_id();
    assert!(id.starts_with("screen:dxgi:monitor:"));
    assert_eq!(id.len(), "screen:dxgi:monitor:".len() + 32);
    assert!(!id.contains("abc1234") && !id.to_lowercase().contains("secret"));
}

#[test]
fn an_old_position_is_translated_only_when_one_monitor_was_ever_here() {
    let old = WindowsScreenId::parse("screen:dxgi:00000000000003f1:1").unwrap();
    assert_eq!(old, WindowsScreenId::OldPosition);

    // One monitor, ever: whatever the old number, it can only mean this one.
    let only = attached(&[left()]);
    assert_eq!(only.find(old).unwrap().key, Some(left()));

    // One attached now, another remembered: it may be the one unplugged.
    let mut other_known = only.clone();
    other_known.remembered_monitors = Some(2);
    assert_eq!(other_known.find(old), Err(ScreenLookupError::PickAgain));
    // Windows could not be asked: no guess either.
    other_known.remembered_monitors = None;
    assert_eq!(other_known.find(old), Err(ScreenLookupError::PickAgain));

    // Two attached: the order may have changed since the scene was saved.
    assert_eq!(
        attached(&[left(), right()]).find(old),
        Err(ScreenLookupError::PickAgain)
    );
    assert_eq!(
        DisplaySnapshot::default().find(old),
        Err(ScreenLookupError::PickAgain)
    );
}

#[test]
fn only_real_screen_ids_parse() {
    for id in [
        "screen:dxgi:1:0",
        "screen:dxgi::2",
        "screen:dxgi:not-a-luid-value:2",
        "screen:dxgi:00000000000003f1:",
        "screen:dxgi:00000000000003f1:+1",
        "screen:dxgi:00000000000003f1:4294967296",
        "screen:dxgi:monitor:",
        "screen:dxgi:monitor:00112233",
        "screen:dxgi:monitor:00112233445566778899AABBCCDDEEFF",
        "screen:gdigrab:desktop",
        "screen:screencapturekit:2",
    ] {
        assert_eq!(WindowsScreenId::parse(id), None, "{id}");
    }
}

#[test]
fn a_mirrored_output_is_found_by_either_monitor() {
    let mirrored = DisplaySnapshot {
        displays: vec![display(Some(left()), 0), display(Some(right()), 0)],
        remembered_monitors: Some(2),
    };
    assert_eq!(mirrored.find(saved(left())).unwrap().output_index, 0);
    assert_eq!(mirrored.find(saved(right())).unwrap().output_index, 0);
}

#[test]
fn a_display_without_an_identity_counts_only_while_it_is_the_only_one() {
    let lone = DisplaySnapshot {
        displays: vec![display(None, 0)],
        remembered_monitors: Some(0),
    };
    let id = saved(lone.key_of(&lone.displays[0]).unwrap());
    assert_eq!(lone.find(id).unwrap().output_index, 0);

    let joined = DisplaySnapshot {
        displays: vec![display(None, 0), display(Some(right()), 1)],
        remembered_monitors: Some(1),
    };
    assert_eq!(joined.key_of(&joined.displays[0]), None);
    assert_eq!(joined.find(id), Err(ScreenLookupError::NotAttached));
    // The identified one that took its place is not it either.
    assert_eq!(
        attached(&[right()]).find(id),
        Err(ScreenLookupError::NotAttached)
    );
}

#[test]
fn ddagrab_opens_only_the_first_adapters_outputs() {
    let mut second_gpu = attached(&[left()]);
    second_gpu.displays[0].adapter_index = 1;
    assert_eq!(
        ddagrab_output_index(&second_gpu, saved(left())),
        Err(DdagrabOutputError::NonDefaultAdapter)
    );
    // That monitor is there, and the words say so.
    let refused = |now: &DisplaySnapshot| ddagrab_output_index(now, saved(left())).unwrap_err();
    assert_eq!(
        refused(&second_gpu).message(),
        SCREEN_ON_ANOTHER_CARD_MESSAGE
    );
    assert_eq!(
        refused(&attached(&[right()])).message(),
        crate::recording::CHOSEN_SCREEN_NOT_FOUND_MESSAGE
    );
}

#[test]
fn an_unplug_during_a_recording_stops_the_picture_and_shows_no_other_monitor() {
    let id = saved(left());
    let before = attached(&[left(), right()]);
    let bound = before.find(id).unwrap().clone();
    let hold_by = |opened_by, now: &DisplaySnapshot| capture_hold(&bound, opened_by, now.find(id));
    let gone = CaptureHold::Stop(ScreenLookupError::NotAttached);
    // The other monitor now has output 0, `\\.\DISPLAY1` and even the handle.
    let after = attached(&[right()]);
    assert_eq!(after.displays[0].gdi_name, bound.gdi_name);
    assert_eq!(after.displays[0].monitor, bound.monitor);
    // Reordered: the chosen monitor is here, but this capture holds the
    // output that now shows the other one.
    let reordered = attached(&[right(), left()]);
    for opened_by in [OpenedBy::Monitor, OpenedBy::OutputNumber] {
        assert_eq!(hold_by(opened_by, &before), CaptureHold::Publish);
        assert_eq!(hold_by(opened_by, &after), gone);
        assert_eq!(hold_by(opened_by, &reordered), CaptureHold::Moved);
    }

    // Another monitor joined in front of it. Its handle still names it; the
    // number FFmpeg opened does not.
    let mut joined = reordered;
    joined.displays[1].monitor = bound.monitor;
    joined.displays[1].place = bound.place;
    joined.displays[0].monitor = 0x2000;
    assert_eq!(hold_by(OpenedBy::Monitor, &joined), CaptureHold::Publish);
    assert_eq!(hold_by(OpenedBy::OutputNumber, &joined), CaptureHold::Moved);
}

/// W141: the chosen monitor becomes Windows' main display. Its handle and its
/// output stay, but its place on the desktop is the other monitor's old one,
/// and until Windows has moved the windows the capture reads what is there.
#[test]
fn a_monitor_that_changes_its_place_on_the_desktop_is_captured_anew() {
    let id = saved(right());
    let before = attached(&[left(), right()]);
    let bound = before.find(id).unwrap().clone();
    let hold_by = |opened_by, now: &DisplaySnapshot| capture_hold(&bound, opened_by, now.find(id));
    let mut main = before.clone();
    main.displays[0].place = Some((-1920, 0));
    main.displays[1].place = Some((0, 0));
    let mut unknown = before.clone();
    unknown.displays[1].place = None;
    for opened_by in [OpenedBy::Monitor, OpenedBy::OutputNumber] {
        assert_eq!(hold_by(opened_by, &before), CaptureHold::Publish);
        assert_eq!(hold_by(opened_by, &main), CaptureHold::Moved);
        assert_eq!(hold_by(opened_by, &unknown), CaptureHold::Moved);
    }

    // Only the other monitor moved, or the chosen one has a new size: the
    // capture reads the same place and goes on.
    let mut same_place = before.clone();
    same_place.displays[0].place = Some((-1920, 400));
    same_place.displays[1].width = Some(1280);
    assert_eq!(
        hold_by(OpenedBy::Monitor, &same_place),
        CaptureHold::Publish
    );
}

#[test]
fn a_new_capture_waits_until_the_displays_have_stood_still() {
    let start = Instant::now();
    let at = |millis| start + Duration::from_millis(millis);
    let mut still = StandStill::new(at(0));
    assert!(!still.observe(&"two monitors", at(0)));
    assert!(!still.observe(&"two monitors", at(1_400)));
    // Another step of the same change starts the wait again.
    assert!(!still.observe(&"monitor two is main", at(1_450)));
    assert!(!still.observe(&"monitor two is main", at(2_900)));
    assert!(still.observe(&"monitor two is main", at(2_950)));

    // A change that ended a while ago holds nothing up.
    let mut earlier = StandStill::new(at(0));
    assert!(earlier.observe(&"monitor two is main", at(1_500)));
}

/// Nothing may stand on a guess: a monitor Windows can't place right now is
/// captured anew, like one that moved.
#[test]
fn a_monitor_windows_cannot_place_right_now_is_captured_anew() {
    let bound = attached(&[left()]).displays[0].clone();
    for opened_by in [OpenedBy::Monitor, OpenedBy::OutputNumber] {
        assert_eq!(
            capture_hold(&bound, opened_by, Err(ScreenLookupError::Unreadable)),
            CaptureHold::Moved
        );
    }
}

#[test]
fn the_picker_names_monitors_and_numbers_twins() {
    let mut snapshot = attached(&[left(), right(), key(LEFT_PATH, 9)]);
    snapshot.displays[2].friendly_name = None;
    assert_eq!(
        snapshot.picker_names(),
        ["Acme 27 (1)", "Acme 27 (2)", "Display 3"]
    );
    snapshot.displays[1].friendly_name = Some("Other 32".to_string());
    assert_eq!(
        snapshot.picker_names(),
        ["Acme 27", "Other 32", "Display 3"]
    );
}

#[test]
fn a_device_path_names_the_monitors_registry_key() {
    assert_eq!(
        monitor_registry_instance(LEFT_PATH).as_deref(),
        Some(r"ABC1234\5&1a2b3c4d&0&UID4352")
    );
    assert_eq!(monitor_registry_instance("WinDisc"), None);
    assert_eq!(monitor_registry_instance(r"\\?\DISPLAY#ABC1234"), None);
}

fn remembered_entry(
    model: &str,
    instance: &str,
    present: Option<bool>,
    parent: Option<&str>,
) -> RememberedMonitor {
    RememberedMonitor {
        model: model.to_string(),
        instance: instance.to_string(),
        present,
        parent: parent.map(str::to_string),
    }
}

/// W183: Windows leaves a non-present `DISPLAY\DEFAULT_MONITOR` placeholder
/// under `ROOT\BasicDisplay\0000` on single-monitor VMs and PCs that once
/// booted on the basic display adapter. It must not count as a second monitor.
#[test]
fn a_leftover_basic_display_default_monitor_does_not_block_the_only_real_monitor() {
    const QEMU_PATH: &str =
        r"\\?\DISPLAY#RHT1234#4&1B0E5CB1&0&UID0#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    let qemu_key = WindowsMonitorKey::new(QEMU_PATH, None);
    let attached_instances = vec![monitor_registry_instance(QEMU_PATH)];
    let old = WindowsScreenId::parse("screen:dxgi:0000000000006021:0").unwrap();

    for (model, parent) in [
        ("DEFAULT_MONITOR", r"ROOT\BasicDisplay\0000"),
        ("Default_Monitor", r"root\basicdisplay\0001"),
    ] {
        let entries = vec![
            remembered_entry(model, "1&8713BCA&0&UID0", Some(false), Some(parent)),
            remembered_entry(
                "RHT1234",
                "4&1B0E5CB1&0&UID0",
                Some(true),
                Some(r"PCI\VEN_1AF4&DEV_1050&SUBSYS_11001AF4&REV_01\3&11583659&0&08"),
            ),
        ];
        let count = count_remembered_monitors(&entries, &attached_instances);
        assert_eq!(count, Some(1), "model={model} parent={parent}");

        let snapshot = DisplaySnapshot {
            displays: vec![display(Some(qemu_key), 0)],
            remembered_monitors: count,
        };
        assert_eq!(snapshot.only_known_display().unwrap().key, Some(qemu_key));
        assert_eq!(snapshot.find(old).unwrap().key, Some(qemu_key));
    }
}

/// A PC or VM whose only attached monitor IS `Default_Monitor` on BasicDisplay
/// must keep counting it as 1 (never drop from 1 to 0).
#[test]
fn an_attached_default_monitor_still_counts_as_the_only_monitor() {
    const BASIC_PATH: &str =
        r"\\?\DISPLAY#Default_Monitor#1&8713bca&0&UID0#{e6f07b5f-ee97-4a90-b076-33f57bf4eaa7}";
    let basic_key = WindowsMonitorKey::new(BASIC_PATH, None);
    let entries = vec![remembered_entry(
        "DEFAULT_MONITOR",
        "1&8713BCA&0&UID0",
        Some(true),
        Some(r"ROOT\BasicDisplay\0000"),
    )];
    let count = count_remembered_monitors(&entries, &[monitor_registry_instance(BASIC_PATH)]);
    assert_eq!(count, Some(1));

    let snapshot = DisplaySnapshot {
        displays: vec![display(Some(basic_key), 0)],
        remembered_monitors: count,
    };
    let old = WindowsScreenId::parse("screen:dxgi:0000000000006021:0").unwrap();
    assert_eq!(snapshot.find(old).unwrap().key, Some(basic_key));
}

/// Safety first: a `Default_Monitor` entry under a real GPU (VGA, KVM,
/// projector without EDID), or whose presence or parent cannot be proven to be
/// an unattached `ROOT\BasicDisplay\` device, must still count as a monitor.
#[test]
fn a_default_monitor_under_a_gpu_or_with_unknown_parent_or_presence_still_counts() {
    let attached_instances = vec![monitor_registry_instance(LEFT_PATH)];
    let real_monitor = remembered_entry(
        "ABC1234",
        "5&1a2b3c4d&0&UID4352",
        Some(true),
        Some(r"PCI\VEN_10DE&DEV_1C82\3&11583659&0&08"),
    );
    let old = WindowsScreenId::parse("screen:dxgi:0000000000006021:0").unwrap();

    for (label, extra) in [
        (
            "real GPU parent (VGA/KVM/projector)",
            remembered_entry(
                "Default_Monitor",
                "5&deadbeef&0&UID256",
                Some(false),
                Some(r"PCI\VEN_10DE&DEV_1C82\3&11583659&0&08"),
            ),
        ),
        (
            "unreadable parent",
            remembered_entry("Default_Monitor", "1&8713bca&0&UID0", Some(false), None),
        ),
        (
            "root of device tree",
            remembered_entry(
                "Default_Monitor",
                "1&8713bca&0&UID0",
                Some(false),
                Some(r"HTREE\ROOT\0"),
            ),
        ),
        (
            "missing BasicDisplay instance suffix",
            remembered_entry(
                "Default_Monitor",
                "1&8713bca&0&UID0",
                Some(false),
                Some(r"ROOT\BasicDisplay\"),
            ),
        ),
        (
            "other ROOT device prefix",
            remembered_entry(
                "Default_Monitor",
                "1&8713bca&0&UID0",
                Some(false),
                Some(r"ROOT\BasicDisplayOther\0000"),
            ),
        ),
        (
            "unreadable presence",
            remembered_entry(
                "Default_Monitor",
                "1&8713bca&0&UID0",
                None,
                Some(r"ROOT\BasicDisplay\0000"),
            ),
        ),
        (
            "present in PnP",
            remembered_entry(
                "Default_Monitor",
                "1&8713bca&0&UID0",
                Some(true),
                Some(r"ROOT\BasicDisplay\0000"),
            ),
        ),
    ] {
        let count = count_remembered_monitors(&[real_monitor.clone(), extra], &attached_instances);
        assert_eq!(count, Some(2), "{label}");
        let snapshot = DisplaySnapshot {
            displays: vec![display(Some(left()), 0)],
            remembered_monitors: count,
        };
        assert_eq!(snapshot.only_known_display(), None, "{label}");
        assert_eq!(
            snapshot.find(old),
            Err(ScreenLookupError::PickAgain),
            "{label}"
        );
    }
}

/// Two connected real monitors, a second real monitor unplugged at launch, an
/// unreadable registry count, or an attached display missing from
/// `Enum\DISPLAY` must all refuse old IDs and ask the user.
#[test]
fn two_real_monitors_or_an_unplugged_real_monitor_still_ask_even_with_default_monitor() {
    let old = WindowsScreenId::parse("screen:dxgi:0000000000006021:0").unwrap();
    let placeholder = remembered_entry(
        "DEFAULT_MONITOR",
        "1&8713BCA&0&UID0",
        Some(false),
        Some(r"ROOT\BasicDisplay\0000"),
    );
    let first_reg = remembered_entry(
        "ABC1234",
        "5&1a2b3c4d&0&UID4352",
        Some(true),
        Some(r"PCI\VEN_10DE\0000"),
    );
    let second_reg = remembered_entry(
        "ABC1234",
        "5&1a2b3c4d&0&UID4353",
        Some(false),
        Some(r"PCI\VEN_10DE\0000"),
    );

    // 1. Two connected real monitors + leftover placeholder: still asks.
    let two_connected_count = count_remembered_monitors(
        &[placeholder.clone(), first_reg.clone(), second_reg.clone()],
        &[
            monitor_registry_instance(LEFT_PATH),
            monitor_registry_instance(RIGHT_PATH),
        ],
    );
    assert_eq!(two_connected_count, Some(2));
    let two_connected = DisplaySnapshot {
        displays: vec![display(Some(left()), 0), display(Some(right()), 1)],
        remembered_monitors: two_connected_count,
    };
    assert_eq!(two_connected.only_known_display(), None);
    assert_eq!(two_connected.find(old), Err(ScreenLookupError::PickAgain));

    // 2. One real monitor connected, second real monitor unplugged at launch
    //    (+ leftover placeholder): the unplugged real monitor still counts.
    let unplugged_count = count_remembered_monitors(
        &[placeholder.clone(), first_reg.clone(), second_reg],
        &[monitor_registry_instance(LEFT_PATH)],
    );
    assert_eq!(unplugged_count, Some(2));
    let one_with_unplugged = DisplaySnapshot {
        displays: vec![display(Some(left()), 0)],
        remembered_monitors: unplugged_count,
    };
    assert_eq!(one_with_unplugged.only_known_display(), None);
    assert_eq!(
        one_with_unplugged.find(old),
        Err(ScreenLookupError::PickAgain)
    );

    // 3. Registry unreadable (`None`): unknown, must ask.
    let unknown = DisplaySnapshot {
        displays: vec![display(Some(left()), 0)],
        remembered_monitors: None,
    };
    assert_eq!(unknown.only_known_display(), None);
    assert_eq!(unknown.find(old), Err(ScreenLookupError::PickAgain));

    // 4. An attached display with no matching `Enum\DISPLAY` entry — whether
    //    the registry is empty, holds only the placeholder, or holds an
    //    unplugged monitor — returns `None` (unknown) and asks.
    for (label, entries, attached_instances) in [
        ("empty registry, no DISPLAY path", vec![], vec![None]),
        (
            "empty registry, missing DISPLAY entry",
            vec![],
            vec![monitor_registry_instance(RIGHT_PATH)],
        ),
        (
            "placeholder-only registry, no DISPLAY path",
            vec![placeholder.clone()],
            vec![None],
        ),
        (
            "placeholder-only registry, missing DISPLAY entry",
            vec![placeholder],
            vec![monitor_registry_instance(RIGHT_PATH)],
        ),
        (
            "unplugged monitor in registry, no DISPLAY path",
            vec![first_reg.clone()],
            vec![None],
        ),
        (
            "unplugged monitor in registry, different attached DISPLAY entry",
            vec![first_reg],
            vec![monitor_registry_instance(RIGHT_PATH)],
        ),
    ] {
        let count = count_remembered_monitors(&entries, &attached_instances);
        assert_eq!(count, None, "{label}");
        let snapshot = DisplaySnapshot {
            displays: vec![display(Some(right()), 0)],
            remembered_monitors: count,
        };
        assert_eq!(snapshot.only_known_display(), None, "{label}");
        assert_eq!(
            snapshot.find(old),
            Err(ScreenLookupError::PickAgain),
            "{label}"
        );
    }
}
