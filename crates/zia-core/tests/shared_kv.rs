use std::thread;
use std::time::Duration;

use zia_core::SharedKv;

#[test]
fn kv_rejects_oversized_keys_and_values() {
    let kv = SharedKv::with_limits(16, 4, 8, 128);

    assert!(!kv.set("12345".into(), "ok".into(), None));
    assert!(!kv.set("k".into(), "123456789".into(), None));
    assert_eq!(kv.len(), 0);
    assert_eq!(kv.total_bytes(), 0);

    assert!(kv.set("1234".into(), "12345678".into(), None));
    assert_eq!(kv.len(), 1);
    assert_eq!(kv.total_bytes(), 12);
}

#[test]
fn kv_enforces_total_byte_budget_and_preserves_existing_values() {
    let kv = SharedKv::with_limits(16, 16, 32, 16);

    // "a" (1) + "12345" (5) = 6 bytes
    assert!(kv.set("a".into(), "12345".into(), None));
    // "b" (1) + "123456789" (9) = 10 bytes -> total 16 bytes
    assert!(kv.set("b".into(), "123456789".into(), None));
    assert_eq!(kv.total_bytes(), 16);

    // New key does not fit.
    assert!(!kv.set("c".into(), "x".into(), None));
    assert_eq!(kv.get("c"), None);
    assert_eq!(kv.total_bytes(), 16);

    // Growing "a" past budget fails and preserves old value & byte count.
    assert!(!kv.set("a".into(), "123456".into(), None));
    assert_eq!(kv.get("a").as_deref(), Some("12345"));
    assert_eq!(kv.total_bytes(), 16);

    // Shrinking "b" frees room for "c".
    assert!(kv.set("b".into(), "1".into(), None));
    assert_eq!(kv.total_bytes(), 8);
    assert!(kv.set("c".into(), "1234567".into(), None));
    assert_eq!(kv.total_bytes(), 16);
}

#[test]
fn kv_sweeps_expired_entries_to_reclaim_byte_budget() {
    let kv = SharedKv::with_limits(16, 16, 32, 10);

    assert!(kv.set(
        "old".into(),
        "1234567".into(),
        Some(Duration::from_millis(20))
    ));
    assert_eq!(kv.total_bytes(), 10);
    assert!(!kv.set("new".into(), "1234567".into(), None));

    thread::sleep(Duration::from_millis(35));
    assert!(kv.set("new".into(), "1234567".into(), None));
    assert_eq!(kv.get("old"), None);
    assert_eq!(kv.get("new").as_deref(), Some("1234567"));
    assert_eq!(kv.total_bytes(), 10);
}

#[test]
fn kv_tracks_exact_bytes_across_get_delete_incr_and_clear() {
    let kv = SharedKv::with_limits(16, 16, 32, 64);

    assert!(kv.set("k".into(), "val".into(), None));
    assert_eq!(kv.total_bytes(), 4);
    assert!(kv.delete("k"));
    assert_eq!(kv.total_bytes(), 0);
    assert!(!kv.delete("k"));

    // Expired removal on get subtracts bytes.
    assert!(kv.set("tmp".into(), "abcd".into(), Some(Duration::from_millis(15))));
    assert_eq!(kv.total_bytes(), 7);
    thread::sleep(Duration::from_millis(30));
    assert_eq!(kv.get("tmp"), None);
    assert_eq!(kv.total_bytes(), 0);

    // incr updates byte count as decimal string grows ("9" -> "10").
    assert_eq!(kv.incr("n".into(), 9), 9);
    assert_eq!(kv.total_bytes(), 2);
    assert_eq!(kv.incr("n".into(), 1), 10);
    assert_eq!(kv.total_bytes(), 3);

    // Overwriting an existing key keeps total_bytes accurate.
    assert!(kv.set("n".into(), "1000".into(), None));
    assert_eq!(kv.total_bytes(), 5);

    kv.clear();
    assert!(kv.is_empty());
    assert_eq!(kv.total_bytes(), 0);
}

#[test]
fn kv_incr_respects_byte_budget_and_key_limit() {
    let kv = SharedKv::with_limits(16, 4, 8, 3);

    // Key too long.
    assert_eq!(kv.incr("12345".into(), 1), 0);
    assert_eq!(kv.total_bytes(), 0);

    // "k" (1) + "9" (1) = 2 bytes fits.
    assert_eq!(kv.incr("k".into(), 9), 9);
    assert_eq!(kv.total_bytes(), 2);

    // "k" (1) + "10" (2) = 3 bytes fits.
    assert_eq!(kv.incr("k".into(), 1), 10);
    assert_eq!(kv.total_bytes(), 3);

    // "k" (1) + "100" (3) = 4 bytes exceeds budget -> keeps 10.
    assert_eq!(kv.incr("k".into(), 90), 10);
    assert_eq!(kv.get("k").as_deref(), Some("10"));
    assert_eq!(kv.total_bytes(), 3);
}
