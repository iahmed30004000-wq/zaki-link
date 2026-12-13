//! 8-3b: the pure parts of the net process (the loop itself is tested against the real relay by server/test/prelogin-net.js).
use zakilink_prelogin::net::{ping_due, reconnect_delay_ms, PING_MS};

#[test]
fn reconnecting_waits_longer_and_longer_up_to_half_a_minute() {
    let d: Vec<u64> = (0..8).map(reconnect_delay_ms).collect();
    assert_eq!(d[0], 1_000);
    assert!(d.windows(2).all(|w| w[1] >= w[0]));
    assert_eq!(*d.last().unwrap(), 30_000);
    assert_eq!(reconnect_delay_ms(u32::MAX), 30_000);
}

#[test]
fn a_ping_goes_out_only_when_the_link_has_been_quiet() {
    assert!(!ping_due(1_000, 1_000 + PING_MS - 1));
    assert!(ping_due(1_000, 1_000 + PING_MS));
    assert!(ping_due(u64::MAX, 0) == false, "a clock that went backwards never pings in a storm");
}
