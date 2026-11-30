//! Property tests for `EnvSet` and the SIP guard (ARCHITECTURE §4, §7.3; WP-0.2 task 4).

use proptest::prelude::*;
use std::collections::BTreeSet;
use std::path::Path;
use wtm_model::*;

fn key() -> impl Strategy<Value = String> {
    "[A-Z][A-Z0-9_]{0,6}"
}

fn value() -> impl Strategy<Value = String> {
    "[ -~]{0,12}"
}

fn ops() -> impl Strategy<Value = Vec<(String, String)>> {
    prop::collection::vec((key(), value()), 0..24)
}

fn build(ops: &[(String, String)]) -> EnvSet {
    let mut e = EnvSet::new();
    for (k, v) in ops {
        e.set(k.clone(), v.clone(), EnvSource::Plan).unwrap();
    }
    e
}

proptest! {
    /// Keys stay unique; order is first introduction; the last write wins.
    #[test]
    fn set_is_ordered_unique_last_write_wins(ops in ops()) {
        let e = build(&ops);
        let keys: Vec<&str> = e.iter().map(|x| x.key.as_str()).collect();
        let unique: BTreeSet<&str> = keys.iter().copied().collect();
        prop_assert_eq!(keys.len(), unique.len());
        let mut first_seen = Vec::new();
        for (k, _) in &ops {
            if !first_seen.contains(&k.as_str()) {
                first_seen.push(k.as_str());
            }
        }
        prop_assert_eq!(&keys, &first_seen);
        for k in &unique {
            let last = ops.iter().rev().find(|(ok, _)| ok == k).map(|(_, v)| v.as_str());
            prop_assert_eq!(e.get(k), last);
        }
        prop_assert_eq!(e.to_envp().len(), e.len());
        prop_assert_eq!(e.redacted_lines().len(), e.len());
    }

    /// `overlay(b)` equals applying b's entries one by one.
    #[test]
    fn overlay_is_sequential_set(a in ops(), b in ops()) {
        let mut via_overlay = build(&a);
        via_overlay.overlay(&build(&b));
        let mut seq = a.clone();
        // b as a set: its last write per key, in first-introduction order
        let bset = build(&b);
        seq.extend(bset.iter().map(|x| (x.key.clone(), x.value.clone())));
        prop_assert_eq!(via_overlay.to_envp(), build(&seq).to_envp());
    }

    /// Serde round-trips any valid set.
    #[test]
    fn serde_round_trip(ops in ops()) {
        let e = build(&ops);
        let json = serde_json::to_string(&e).unwrap();
        let back: EnvSet = serde_json::from_str(&json).unwrap();
        prop_assert_eq!(back, e);
    }

    /// With DYLD_* present, nothing under the SIP roots can be exec'd, however it is spelled.
    #[test]
    fn sip_roots_are_refused(
        root in prop::sample::select(vec!["bin", "sbin", "usr/bin", "usr/libexec", "System/Library", "usr/sbin"]),
        tail in "[a-z]{1,8}(/[a-z]{1,8}){0,2}",
        upper in any::<bool>(),
        detour in any::<bool>(),
    ) {
        let mut e = EnvSet::new();
        e.set("DYLD_FALLBACK_LIBRARY_PATH", "/x:/usr/lib", EnvSource::Plan).unwrap();
        let mut p = if detour { format!("/usr/local/../{root}/{tail}") } else { format!("/{root}/{tail}") };
        if upper { p = p.to_uppercase(); }
        prop_assert!(e.check_exec(Path::new(&p)).is_err(), "{}", p);
        // Without DYLD_*, the guard is not armed.
        prop_assert!(EnvSet::new().check_exec(Path::new(&p)).is_ok());
    }

    /// Paths outside the SIP roots pass, including /usr/local and the data root.
    #[test]
    fn non_sip_paths_pass(
        base in prop::sample::select(vec![
            "/usr/local", "/opt/homebrew", "/Users/test/Library/Application Support/jmac", "/private/tmp", "/Applications",
        ]),
        tail in "[a-z]{1,8}(/[a-z]{1,8}){0,2}",
    ) {
        let mut e = EnvSet::new();
        e.set("DYLD_FALLBACK_LIBRARY_PATH", "/x", EnvSource::Plan).unwrap();
        let p = format!("{base}/{tail}");
        prop_assert!(e.check_exec(Path::new(&p)).is_ok(), "{}", p);
    }

    /// Invalid keys never enter a set.
    #[test]
    fn bad_keys_are_rejected(prefix in "[A-Z]{0,4}", suffix in "[A-Z]{0,4}") {
        let mut e = EnvSet::new();
        let k = format!("{prefix}={suffix}");
        prop_assert!(e.set(k, "v", EnvSource::Plan).is_err());
        prop_assert!(e.is_empty());
    }
}
