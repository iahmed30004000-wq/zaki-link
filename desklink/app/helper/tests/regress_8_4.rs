//! Two bugs the real-Windows job found in 8-4 (docs/STATE.md), pinned here as pure-logic tests that run everywhere, so they cannot come back
//! without a failing test:
//!  1. the trusted-location rule demanded the HELPER's file name, so `zakilink-net.exe` was never installed, shown as installed or started;
//!  2. the service's status file was written only when the arming changed, so the app never saw the net process's state.
//! (That the Windows code really calls these is what the CI job `service mode (real service, pre-login host)` shows.)
use zakilink_helper::shared::aclcheck::trusted_name_ok;
use zakilink_helper::shared::netproto::{net_change_wakes, status_publish_needed};

const HELPER: &str = "zakilink-helper.exe";
const NET: &str = "zakilink-net.exe";

#[test]
fn the_net_process_image_is_trusted_by_its_own_name() {
    assert!(trusted_name_ok(Some(NET), NET), "zakilink-net.exe must pass when it is the file asked for");
    assert!(trusted_name_ok(Some("ZakiLink-Net.EXE"), NET), "Windows ignores case");
}

#[test]
fn the_helper_is_still_trusted_by_its_name() {
    assert!(trusted_name_ok(Some(HELPER), HELPER));
    assert!(trusted_name_ok(Some("ZAKILINK-HELPER.EXE"), HELPER));
}

#[test]
fn a_name_is_trusted_only_for_the_file_that_was_asked_for() {
    assert!(!trusted_name_ok(Some(NET), HELPER), "the net image must not pass as the helper");
    assert!(!trusted_name_ok(Some(HELPER), NET), "the helper must not pass as the net image");
}

#[test]
fn nothing_else_is_trusted() {
    for bad in ["notepad.exe", "zakilink-net.exe.removed", "zakilink-net.exe ", "xzakilink-net.exe", "zakilink-net", "", "zakilink-net.exe\0.txt"] {
        assert!(!trusted_name_ok(Some(bad), NET), "{bad:?} must not pass for {NET}");
        assert!(!trusted_name_ok(Some(bad), HELPER), "{bad:?} must not pass for {HELPER}");
    }
    assert!(!trusted_name_ok(None, NET), "no file name at all");
}

#[test]
fn a_new_net_state_alone_makes_the_service_publish() {
    assert!(status_publish_needed(false, "off", "connecting"));
    assert!(status_publish_needed(false, "connecting", "online"));
    assert!(status_publish_needed(false, "online", "yielded"));
    assert!(status_publish_needed(false, "", "off"), "the very first look publishes");
}

#[test]
fn nothing_changed_nothing_is_written() {
    assert!(!status_publish_needed(false, "online", "online"));
    assert!(!status_publish_needed(false, "off", "off"));
}

#[test]
fn a_change_of_arming_still_publishes() {
    assert!(status_publish_needed(true, "online", "online"));
    assert!(status_publish_needed(true, "off", "connecting"));
}

#[test]
fn a_changed_net_state_wakes_the_sleeping_supervisor() {
    assert!(net_change_wakes(0, 1));
    assert!(net_change_wakes(1, 2));
    assert!(net_change_wakes(2, 4));
    assert!(net_change_wakes(2, 5));
}

#[test]
fn the_same_net_state_again_wakes_nobody() {
    for s in 0..6u8 {
        assert!(!net_change_wakes(s, s), "state {s} set again is not a change");
    }
}
