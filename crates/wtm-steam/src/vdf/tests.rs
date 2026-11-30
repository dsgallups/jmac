//! `vdf_` tests: synthetic fixtures only (never the user's files).

use super::binary::{APPINFO_V39, APPINFO_V40, APPINFO_V41, build_appinfo};
use super::*;
use proptest::prelude::*;

const ACF: &str = r#""AppState"
{
	"appid"		"356670"
	"Universe"		"1"
	"name"		"Spooky's Jump Scare Mansion"
	"StateFlags"		"4"
	"installdir"		"Spooky's Jump Scare Mansion"
	// a comment the client never writes, but hand-edited files have
	"buildid"		"123456" [$WIN32]
	InstalledDepots
	{
		"356671"
		{
			"manifest"		"7604377918839582995"
			"size"		"300000000"
		}
	}
	"UserConfig"
	{
		"language"		"english"
	}
}
"#;

#[test]
fn vdf_text_parses_an_acf_with_comments_conditionals_and_unquoted_keys() {
    let root = parse_text(ACF).unwrap();
    let app = root.obj("AppState").unwrap();
    assert_eq!(app.u32("appid"), Some(356_670));
    assert_eq!(app.u32("universe"), Some(1), "keys are case-insensitive");
    assert_eq!(
        app.str("name").as_deref(),
        Some("Spooky's Jump Scare Mansion")
    );
    assert_eq!(
        app.u32("buildid"),
        Some(123_456),
        "the conditional is skipped"
    );
    assert_eq!(
        app.path_str(&["InstalledDepots", "356671", "manifest"])
            .as_deref(),
        Some("7604377918839582995")
    );
    assert_eq!(
        app.path_u64(&["InstalledDepots", "356671", "size"]),
        Some(300_000_000)
    );
    assert_eq!(
        app.path_str(&["UserConfig", "language"]).as_deref(),
        Some("english")
    );
}

#[test]
fn vdf_text_escapes_round_trip() {
    let o = Obj::new().with(
        "root",
        Obj::new()
            .with("path", r"C:\Program Files (x86)\Steam")
            .with("quote", "say \"hi\"")
            .with("lines", "a\nb\tc"),
    );
    let text = write_text(&o);
    assert!(
        text.contains(r#""C:\\Program Files (x86)\\Steam""#),
        "{text}"
    );
    assert!(text.contains(r#""say \"hi\"""#), "{text}");
    assert!(text.contains(r#""a\nb\tc""#), "{text}");
    assert_eq!(parse_text(&text).unwrap(), o);
}

#[test]
fn vdf_text_keeps_an_unknown_escape_and_unquoted_values() {
    let o = parse_text(r#""k" "C:\games\x"  plain value2 "#).unwrap();
    assert_eq!(o.str("k").as_deref(), Some(r"C:\games\x"));
    assert_eq!(o.str("plain").as_deref(), Some("value2"));
}

#[test]
fn vdf_text_tolerates_a_bom_and_trailing_nuls() {
    let o = parse_text("\u{feff}\"a\" { \"b\" \"1\" }\0\0").unwrap();
    assert_eq!(o.path_u32(&["a", "b"]), Some(1));
}

#[test]
fn vdf_text_errors_name_the_offset() {
    for (bad, what) in [
        (r#""a" "unterminated"#, "unterminated string"),
        (r#""a" { "b" "c" "#, "unclosed"),
        (r#""a" "b" }"#, "unexpected '}'"),
        (r#""a""#, "no value"),
        (r#"{ "a" "b" }"#, "'{' where a key"),
    ] {
        let e = parse_text(bad).unwrap_err();
        assert!(e.what.contains(what), "{bad:?}: {e}");
    }
    let deep = "\"k\" {".repeat(100);
    assert!(parse_text(&deep).unwrap_err().what.contains("too deep"));
}

#[test]
fn vdf_writer_matches_the_client_layout() {
    let o = Obj::new().with(
        "AppState",
        Obj::new().with("appid", "10").with(
            "InstalledDepots",
            Obj::new().with("11", Obj::new().with("size", "5")),
        ),
    );
    assert_eq!(
        write_text(&o),
        "\"AppState\"\n{\n\t\"appid\"\t\t\"10\"\n\t\"InstalledDepots\"\n\t{\n\t\t\"11\"\n\t\t{\n\t\t\t\"size\"\t\t\"5\"\n\t\t}\n\t}\n}\n"
    );
}

#[test]
fn vdf_accessors_accept_str_and_i32() {
    let o = Obj::new()
        .with("a", Value::I32(1_792_618_285))
        .with("b", "1792618285")
        .with("neg", Value::I32(-1))
        .with("big", Value::U64(7_604_377_918_839_582_995))
        .with("i64", Value::I64(64))
        .with("f", Value::Float(1.5))
        .with("o", Obj::new());
    assert_eq!(o.u32("a"), Some(1_792_618_285));
    assert_eq!(o.u32("b"), Some(1_792_618_285));
    assert_eq!(o.u32("neg"), None, "a negative number is not a u32");
    assert_eq!(o.get("neg").and_then(Value::as_i64), Some(-1));
    assert_eq!(o.u32("big"), None, "too big for a u32");
    assert_eq!(o.u64("big"), Some(7_604_377_918_839_582_995));
    assert_eq!(o.u64("i64"), Some(64));
    assert_eq!(o.str("a").as_deref(), Some("1792618285"));
    assert_eq!(o.str("f").as_deref(), Some("1.5"));
    assert_eq!(o.u32("f"), None);
    assert!(o.str("o").is_none() && o.u32("o").is_none());
    assert!(o.u32("missing").is_none());
}

fn sample_appinfo(appid: u32) -> Obj {
    Obj::new().with(
        "appinfo",
        Obj::new()
            .with("appid", Value::I32(i32::try_from(appid).unwrap_or(0)))
            .with(
                "common",
                Obj::new()
                    .with("name", "Fallout Shelter")
                    .with("oslist", "windows"),
            )
            .with("config", Obj::new().with("installdir", "Fallout Shelter"))
            .with(
                "depots",
                Obj::new()
                    .with(
                        "588431",
                        Obj::new().with(
                            "config",
                            Obj::new()
                                .with("oslist", "windows")
                                .with("osarch", Value::I32(64)),
                        ),
                    )
                    .with(
                        "branches",
                        Obj::new()
                            .with("public", Obj::new().with("buildid", Value::I32(20_123_456))),
                    ),
            ),
    )
}

#[test]
fn vdf_binary_round_trip_keeps_number_types() {
    let o = sample_appinfo(588_430)
        .with("u", Value::U64(u64::MAX))
        .with("s", Value::I64(-3));
    let bytes = write_binary(&o);
    let back = parse_binary(&bytes, None).unwrap();
    assert_eq!(back, o);
    assert_eq!(
        back.path_u32(&["appinfo", "depots", "branches", "public", "buildid"]),
        Some(20_123_456)
    );
}

#[test]
fn vdf_binary_rejects_unknown_types_and_truncation() {
    assert!(
        parse_binary(&[0x05, b'k', 0, 1, 2], None)
            .unwrap_err()
            .what
            .contains("unknown binary type")
    );
    assert!(
        parse_binary(&[0x02, b'k', 0, 1, 2], None)
            .unwrap_err()
            .what
            .contains("truncated")
    );
    assert!(
        parse_binary(&[0x01, b'k', 0, b'v'], None)
            .unwrap_err()
            .what
            .contains("unterminated")
    );
}

#[test]
fn vdf_appinfo_v39_v40_v41_parse() {
    for magic in [APPINFO_V39, APPINFO_V40, APPINFO_V41] {
        let img = build_appinfo(
            magic,
            &[
                (588_430, 77, sample_appinfo(588_430)),
                (356_670, 78, sample_appinfo(356_670)),
            ],
        );
        let f = parse_appinfo(&img).unwrap_or_else(|e| panic!("0x{magic:08x}: {e}"));
        assert_eq!(f.magic, magic);
        assert_eq!(f.universe, 1);
        assert_eq!(f.apps.len(), 2);
        let a = &f.apps[0];
        assert_eq!((a.appid, a.change_number, a.info_state), (588_430, 77, 2));
        let info = a.appinfo().unwrap();
        assert_eq!(info.u32("appid"), Some(588_430));
        assert_eq!(
            info.path_str(&["config", "installdir"]).as_deref(),
            Some("Fallout Shelter")
        );
        assert_eq!(
            info.path_u32(&["depots", "588431", "config", "osarch"]),
            Some(64)
        );
        assert_eq!(f.apps[1].appid, 356_670);
    }
}

#[test]
fn vdf_appinfo_rejects_bad_magic_bad_table_and_truncation() {
    assert!(
        parse_appinfo(&[0, 0, 0, 0, 1, 0, 0, 0])
            .unwrap_err()
            .what
            .contains("magic")
    );
    let img = build_appinfo(APPINFO_V41, &[(10, 1, sample_appinfo(10))]);
    // Truncated in the middle of the entry.
    assert!(parse_appinfo(&img[..40]).is_err());
    // String table offset beyond the file.
    let mut bad = img.clone();
    bad[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    assert!(
        parse_appinfo(&bad)
            .unwrap_err()
            .what
            .contains("string table")
    );
    // A key index outside the table.
    let mut short = img.clone();
    let off = u64::from_le_bytes(img[8..16].try_into().unwrap()) as usize;
    short[off..off + 4].copy_from_slice(&1u32.to_le_bytes());
    assert!(
        parse_appinfo(&short)
            .unwrap_err()
            .what
            .contains("string table")
    );
}

fn arb_key() -> impl Strategy<Value = String> {
    "[^\u{0}]{0,10}"
}

fn arb_obj() -> impl Strategy<Value = Obj> {
    let leaf =
        proptest::collection::vec((arb_key(), arb_key().prop_map(Value::Str)), 0..4).prop_map(Obj);
    leaf.prop_recursive(3, 24, 4, |inner| {
        proptest::collection::vec(
            (
                arb_key(),
                prop_oneof![arb_key().prop_map(Value::Str), inner.prop_map(Value::Obj),],
            ),
            0..4,
        )
        .prop_map(Obj)
    })
}

proptest! {
    #[test]
    fn vdf_text_round_trip_any_tree(o in arb_obj()) {
        let text = write_text(&o);
        prop_assert_eq!(parse_text(&text).unwrap(), o);
    }

    #[test]
    fn vdf_binary_round_trip_any_tree(o in arb_obj()) {
        // Binary keys and strings are NUL-terminated, which the strategy already excludes.
        prop_assert_eq!(parse_binary(&write_binary(&o), None).unwrap(), o);
    }

    #[test]
    fn vdf_text_parser_never_panics(s in "\\PC{0,64}") {
        let _ = parse_text(&s);
    }

    #[test]
    fn vdf_binary_parser_never_panics(b in proptest::collection::vec(any::<u8>(), 0..64)) {
        let _ = parse_binary(&b, None);
        let _ = parse_appinfo(&b);
    }
}
