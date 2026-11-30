use super::*;

const SYSTEM: &str = include_str!("../../fixtures/hives/system.reg");
const USER: &str = include_str!("../../fixtures/hives/user.reg");
const USERDEF: &str = include_str!("../../fixtures/hives/userdef.reg");

fn sys() -> OfflineHive {
    OfflineHive::parse("system.reg", SYSTEM).unwrap()
}

#[test]
fn fixtures_round_trip_byte_identical() {
    for (name, text) in [
        ("system.reg", SYSTEM),
        ("user.reg", USER),
        ("userdef.reg", USERDEF),
    ] {
        let h = OfflineHive::parse(name, text).unwrap();
        assert_eq!(h.render(), text, "{name}");
        assert!(h.key_paths().count() > 1, "{name}");
    }
}

/// The fixtures come from a real prefix on a developer's Mac, so they must not name that Mac or
/// its user (fixtures/hives/README.md: user name `user`, host names `HOST`, `MachineGuid` zeros).
#[test]
fn fixtures_are_redacted() {
    let user = OfflineHive::parse("user.reg", USER).unwrap();
    let env = "Volatile Environment";
    let sz = |s: &str| Some(RegData::Sz(s.into()));
    assert_eq!(user.get(env, "USERDOMAIN"), sz("HOST"));
    assert_eq!(user.get(env, "LOGONSERVER"), sz("\\\\HOST"));
    assert_eq!(user.get(env, "USERNAME"), sz("user"));
    assert_eq!(
        sys().get("Software\\Microsoft\\Cryptography", "MachineGuid"),
        sz("00000000-0000-0000-0000-000000000000")
    );
    // Whatever key they sit in, host-name values say `HOST`.
    let host_valued = ["COMPUTERNAME", "USERDOMAIN", "LOGONSERVER", "Hostname"];
    for (name, text) in [
        ("system.reg", SYSTEM),
        ("user.reg", USER),
        ("userdef.reg", USERDEF),
    ] {
        let h = OfflineHive::parse(name, text).unwrap();
        for k in h.key_paths() {
            for n in h.value_names(k) {
                if host_valued.iter().any(|v| v.eq_ignore_ascii_case(n))
                    && let Some(RegData::Sz(s)) = h.get(k, n)
                {
                    assert_eq!(s.trim_start_matches('\\'), "HOST", "{name}: {k}\\{n}");
                }
            }
        }
    }
    // And no fixture names the machine or the user running this test, in any letter case.
    let all = format!("{SYSTEM}{USER}{USERDEF}").to_ascii_lowercase();
    let mut needles: Vec<String> = Vec::new();
    for cmd in [
        &["hostname", "-s"][..],
        &["uname", "-n"],
        &["scutil", "--get", "LocalHostName"],
    ] {
        if let Ok(o) = std::process::Command::new(cmd[0]).args(&cmd[1..]).output()
            && o.status.success()
        {
            let host = String::from_utf8_lossy(&o.stdout)
                .trim()
                .to_ascii_lowercase();
            needles.push(host.split('.').next().unwrap_or_default().to_owned());
        }
    }
    let me = std::env::var("USER")
        .unwrap_or_default()
        .to_ascii_lowercase();
    if !me.is_empty() && me != "user" {
        needles.push(format!("\\\\users\\\\{me}\\\\"));
        needles.push(format!("/users/{me}/"));
    }
    for n in needles.iter().filter(|n| n.len() >= 3 && *n != "host") {
        assert!(!all.contains(n.as_str()), "a hive fixture contains {n:?}");
    }
}

#[test]
fn reads_every_data_shape() {
    let h = sys();
    assert_eq!(
        h.get(
            "Software\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug",
            "auto"
        ),
        Some(RegData::Sz("1".into())),
        "names compare case-insensitively"
    );
    let mut dwords = 0;
    let mut multi = 0;
    let mut expand = 0;
    let mut binary = 0;
    for k in h.key_paths().map(str::to_owned).collect::<Vec<_>>() {
        for n in h.value_names(&k) {
            match h.get(&k, n) {
                Some(RegData::Dword(_)) => dwords += 1,
                Some(RegData::MultiSz(_)) => multi += 1,
                Some(RegData::ExpandSz(_)) => expand += 1,
                Some(RegData::Binary(_) | RegData::Qword(_)) => binary += 1,
                Some(RegData::Sz(_)) => {}
                None => panic!("{k}\\{n} does not parse"),
            }
        }
    }
    assert!(dwords > 0 && multi > 0 && expand > 0 && binary > 0);
}

#[test]
fn template_profile_edits_touch_only_their_values() {
    let mut h = sys();
    let key = "Software\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug";
    // Case-insensitive and case-preserving: `auto` updates the existing `"Auto"`.
    h.set(key, "auto", &RegData::Sz("0".into()), 1_800_000_000);
    assert!(h.delete(key, "Debugger", 1_800_000_000));
    assert!(!h.delete(key, "Debugger", 1_800_000_000));
    assert_eq!(h.get(key, "Auto"), Some(RegData::Sz("0".into())));
    assert_eq!(h.get(key, "Debugger"), None);
    let text = h.render();
    let again = OfflineHive::parse("system.reg", &text).unwrap();
    assert_eq!(again.get(key, "Auto"), Some(RegData::Sz("0".into())));
    assert_eq!(again.value_names(key), ["Auto"]);
    // Every other line is unchanged: the diff is the two values plus the key's two time stamps.
    let old: Vec<&str> = SYSTEM.lines().collect();
    let new: Vec<&str> = text.lines().collect();
    assert_eq!(old.len(), new.len() + 1);
    let changed = old.iter().filter(|l| !new.contains(l)).count();
    assert!(changed <= 4, "{changed} lines changed");
    assert!(text.contains(
        "[Software\\\\Microsoft\\\\Windows NT\\\\CurrentVersion\\\\AeDebug] 1800000000\n#time="
    ));
}

#[test]
fn new_keys_and_values_are_written_as_wine_writes_them() {
    let mut h = OfflineHive::parse("user.reg", USER).unwrap();
    let key = "Software\\Wine\\Mac Driver";
    assert!(!h.has_key(key));
    h.set(
        key,
        "LeftOptionIsAlt",
        &RegData::Sz("y".into()),
        1_800_000_000,
    );
    h.set(
        key,
        "RightOptionIsAlt",
        &RegData::Sz("y".into()),
        1_800_000_000,
    );
    h.set(
        "Software\\Wine\\DllOverrides",
        "winemenubuilder.exe",
        &RegData::Sz(String::new()),
        1,
    );
    let text = h.render();
    assert!(text.contains(
        "\n[Software\\\\Wine\\\\Mac Driver] 1800000000\n#time=1dda4c66b338000\n\"LeftOptionIsAlt\"=\"y\"\n\"RightOptionIsAlt\"=\"y\"\n"
    ), "{}", &text[text.len().saturating_sub(300)..]);
    assert!(text.contains("\"winemenubuilder.exe\"=\"\"\n"));
    let again = OfflineHive::parse("user.reg", &text).unwrap();
    assert_eq!(again.render(), text);
    assert_eq!(
        again.get(key, "leftoptionisalt"),
        Some(RegData::Sz("y".into()))
    );
}

#[test]
fn values_render_and_parse_back() {
    let cases = [
        RegData::Sz("C:\\a \"b\"\t\u{e9}1".into()),
        RegData::ExpandSz("%SystemRoot%\\system32".into()),
        RegData::MultiSz(vec!["a".into(), "b c".into()]),
        RegData::MultiSz(vec![]),
        RegData::Dword(0xdead_beef),
        RegData::Qword(0x0102_0304_0506_0708),
        RegData::Binary((0u8..=60).collect()),
        RegData::Binary(vec![]),
    ];
    let mut text =
        format!("{HEADER}\n;; All keys relative to \\\\Machine\n\n#arch=win64\n\n[K] 1\n");
    for (i, d) in cases.iter().enumerate() {
        text.push_str(&render_value(&format!("v{i}"), d));
    }
    text.push_str(&render_value("", &RegData::Sz("default".into())));
    let h = OfflineHive::parse("t.reg", &text).unwrap();
    for (i, d) in cases.iter().enumerate() {
        assert_eq!(h.get("k", &format!("v{i}")).as_ref(), Some(d), "v{i}");
    }
    assert_eq!(h.get("K", ""), Some(RegData::Sz("default".into())));
    // Long binary values wrap with a `\` continuation, as Wine's dump_value does.
    assert!(render_value("v", &RegData::Binary(vec![0; 64])).contains("\\\n  00"));
    assert_eq!(
        render_value("q\"", &RegData::Dword(1)),
        "\"q\\\"\"=dword:00000001\n"
    );
}

#[test]
fn replace_in_strings_rewrites_the_runtime_path() {
    let mut h = OfflineHive::parse("user.reg", USER).unwrap();
    let old =
        "Z:\\Users\\user\\Library\\Application Support\\wintomac-dev\\runtimes\\sikarugir-11.0_1\\";
    let hits = h.find_strings(old);
    assert!(!hits.is_empty());
    let n = h.replace_in_strings(old, "Z:\\new\\root\\", 5);
    assert_eq!(n, hits.len());
    assert!(h.find_strings(old).is_empty());
    assert_eq!(h.find_strings("Z:\\new\\root\\").len(), n);
    let again = OfflineHive::parse("user.reg", &h.render()).unwrap();
    assert_eq!(again.find_strings("Z:\\new\\root\\").len(), n);
}

#[test]
fn damaged_hives_are_typed_errors() {
    let bad = [
        ("", 1, "empty"),
        ("REGEDIT4\n", 1, "header"),
        ("WINE REGISTRY Version 2\n[Unclosed 1\n", 2, "closing"),
        (
            "WINE REGISTRY Version 2\n[K] 1\n\"v\"=dword:1\n",
            3,
            "8 hex",
        ),
        (
            "WINE REGISTRY Version 2\n[K] 1\n\"v\"=\"open\n",
            3,
            "unterminated",
        ),
        (
            "WINE REGISTRY Version 2\n[K] 1\ngarbage\n",
            3,
            "unrecognised",
        ),
        (
            "WINE REGISTRY Version 2\n[K] 1\n\"v\"=hex:zz\n",
            3,
            "hex byte",
        ),
        (
            "WINE REGISTRY Version 2\n[K] 1\n\"v\"=hex:01,\\\n",
            3,
            "past the end",
        ),
        (
            "WINE REGISTRY Version 2\n[K] 1\n\"v\"=\"x\"",
            3,
            "truncated",
        ),
    ];
    for (text, line, why) in bad {
        match OfflineHive::parse("x.reg", text) {
            Err(HiveError::Parse {
                line: l, reason, ..
            }) => {
                assert_eq!(l, line, "{text:?}: {reason}");
                assert!(reason.contains(why), "{text:?}: {reason}");
            }
            other => panic!("{text:?}: {other:?}"),
        }
    }
    // A power-loss truncation in the middle of the real system.reg.
    let cut = &SYSTEM[..SYSTEM.len() / 2];
    let cut = &cut[..cut.rfind("=hex").unwrap() + 8];
    assert!(OfflineHive::parse("system.reg", cut).is_err());
}

#[test]
fn offline_edits_go_through_temp_and_rename() {
    let d = tempfile::tempdir().unwrap();
    std::fs::write(d.path().join("system.reg"), SYSTEM).unwrap();
    std::fs::write(d.path().join("user.reg"), USER).unwrap();
    let ops = [
        RegOp {
            hive: Hive::User,
            key: "Software\\Wine\\Mac Driver".into(),
            value: "RetinaMode".into(),
            data: Some(RegData::Sz("y".into())),
        },
        RegOp {
            hive: Hive::System,
            key: "Software\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug".into(),
            value: "Debugger".into(),
            data: None,
        },
    ];
    edit_offline(d.path(), &ops, 7).unwrap();
    let u = OfflineHive::load(&d.path().join("user.reg")).unwrap();
    assert_eq!(
        u.get("Software\\Wine\\Mac Driver", "RetinaMode"),
        Some(RegData::Sz("y".into()))
    );
    let s = OfflineHive::load(&d.path().join("system.reg")).unwrap();
    assert!(
        s.get(
            "Software\\Microsoft\\Windows NT\\CurrentVersion\\AeDebug",
            "Debugger"
        )
        .is_none()
    );
    let names: Vec<String> = std::fs::read_dir(d.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 2, "no temp file left: {names:?}");
    check_hives(d.path()).unwrap();
    std::fs::write(
        d.path().join("userdef.reg"),
        "WINE REGISTRY Version 2\n[x\n",
    )
    .unwrap();
    assert!(matches!(
        check_hives(d.path()),
        Err(HiveError::Parse { .. })
    ));
}
