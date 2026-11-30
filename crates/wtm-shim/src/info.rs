//! The shim's `Info.plist` (ARCHITECTURE §11.2), the marker it carries, and its localized name.
//!
//! **The name macOS shows.** Finder, the Dock and the Cmd+Tab switcher name an app bundle by its
//! file name (`fallout-shelter-67e29fb3`, row 37 of the M3 sitting) unless the bundle has a
//! localized display name, whatever `CFBundleName` and `CFBundleDisplayName` say. So a shim
//! sets `LSHasLocalizedDisplayName`, keeps the unlocalized `CFBundleDisplayName` equal to its
//! file name without `.app` (LaunchServices ignores the localized name of a bundle whose file
//! name differs from it: a user's rename wins), and carries the title as `CFBundleDisplayName`
//! and `CFBundleName` in `Resources/en.lproj/InfoPlist.strings`. `en` is the development region,
//! the fallback for every other preferred language. The file name, and with it the bundle path,
//! stays `<slug>-<rt8>.app`: unique and stable. `CFBundleName` stays the title in `Info.plist`
//! too (what a process checks in with; `lsappinfo`'s `LSDisplayName`).
//!
//! A game shim declares the keys gamepolicyd identifies a game by (`LSApplicationCategoryType =
//! public.app-category.games`, `LSSupportsGameMode`, `GCSupportsGameMode`) [M S04, M WP-0R.1];
//! the "Steam (Windows)" shim does not. Every shim also carries a `WintomacShim` dictionary: the
//! facts `ensure` compares to decide whether the bundle is still the one it would write. It is
//! part of the signed `Info.plist`, so it cannot change without breaking the seal.

use crate::ShimKind;
use plist::{Dictionary, Value};
use std::path::Path;

/// The marker key in `Info.plist`.
pub const MARKER_KEY: &str = "WintomacShim";
/// The localized `InfoPlist.strings`, relative to `Contents/`.
pub const LOCALIZED_STRINGS: &str = "Resources/en.lproj/InfoPlist.strings";
/// The development region: the localization every preferred language falls back to.
pub const DEVELOPMENT_REGION: &str = "en";

/// What `ensure` records about how a shim was built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShimMarker {
    /// [`crate::SHIM_SCHEMA`] when written.
    pub schema: u32,
    /// `game` | `steam-client`.
    pub kind: String,
    /// The runtime's artifact id (`runtime/sikarugir-11.0_1`).
    pub runtime: String,
    /// The runtime's archive sha256: the loader must match its `ntdll.so` (§11.2 "Stability").
    pub runtime_sha256: String,
    /// sha256 of the loader the executable was cloned from.
    pub loader_sha256: String,
    /// sha256 of the source icon (or of the placeholder's seed).
    pub icon_sha256: String,
    /// The title the bundle shows (`CFBundleName`).
    pub title: String,
}

/// The identity keys of a shim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub bundle_id: String,
    pub executable: String,
    pub title: String,
    pub kind: ShimKind,
    /// The bundle's file name without `.app` (`<slug>-<rt8>`): the unlocalized
    /// `CFBundleDisplayName`, which must equal it for the localized title to show (module docs).
    pub file_stem: String,
}

/// What `read` finds in an existing bundle.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoFacts {
    pub bundle_id: Option<String>,
    pub executable: Option<String>,
    /// `CFBundleName` (unlocalized).
    pub name: Option<String>,
    /// `CFBundleDisplayName` (unlocalized).
    pub display_name: Option<String>,
    /// `LSHasLocalizedDisplayName`.
    pub localized: bool,
    pub marker: Option<ShimMarker>,
}

/// What `read_strings` finds in an `InfoPlist.strings`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalizedNames {
    pub display_name: Option<String>,
    pub name: Option<String>,
}

fn s(v: &str) -> Value {
    Value::String(v.to_owned())
}

/// The full `Info.plist` dictionary.
pub fn render(id: &Identity, marker: &ShimMarker) -> Value {
    let mut d = Dictionary::new();
    d.insert("CFBundleIdentifier".into(), s(&id.bundle_id));
    d.insert("CFBundleName".into(), s(&id.title));
    // The file name, not the title: see the module docs.
    d.insert("CFBundleDisplayName".into(), s(&id.file_stem));
    d.insert("LSHasLocalizedDisplayName".into(), Value::Boolean(true));
    d.insert("CFBundleDevelopmentRegion".into(), s(DEVELOPMENT_REGION));
    d.insert("CFBundleExecutable".into(), s(&id.executable));
    d.insert("CFBundlePackageType".into(), s("APPL"));
    d.insert("CFBundleInfoDictionaryVersion".into(), s("6.0"));
    d.insert("CFBundleShortVersionString".into(), s("1.0"));
    d.insert("CFBundleVersion".into(), s("1"));
    d.insert("CFBundleIconFile".into(), s("AppIcon"));
    d.insert("LSMinimumSystemVersion".into(), s("15.0"));
    d.insert("NSHighResolutionCapable".into(), Value::Boolean(true));
    match id.kind {
        ShimKind::Game => {
            d.insert(
                "LSApplicationCategoryType".into(),
                s("public.app-category.games"),
            );
            d.insert("LSSupportsGameMode".into(), Value::Boolean(true));
            d.insert("GCSupportsGameMode".into(), Value::Boolean(true));
            d.insert(
                "GCSupportsControllerUserInteraction".into(),
                Value::Boolean(true),
            );
            d.insert(
                "NSMicrophoneUsageDescription".into(),
                s("A Windows game may use the microphone for voice chat."),
            );
            d.insert(
                "NSLocalNetworkUsageDescription".into(),
                s("A Windows game may look for local multiplayer games."),
            );
        }
        ShimKind::SteamClient => {
            d.insert(
                "NSMicrophoneUsageDescription".into(),
                s("Steam may use the microphone for voice chat."),
            );
            d.insert(
                "NSLocalNetworkUsageDescription".into(),
                s("Steam may look for computers on your network for Remote Play and downloads."),
            );
        }
    }
    let mut m = Dictionary::new();
    m.insert(
        "Schema".into(),
        Value::Integer(u64::from(marker.schema).into()),
    );
    m.insert("Kind".into(), s(&marker.kind));
    m.insert("Runtime".into(), s(&marker.runtime));
    m.insert("RuntimeSha256".into(), s(&marker.runtime_sha256));
    m.insert("LoaderSha256".into(), s(&marker.loader_sha256));
    m.insert("IconSha256".into(), s(&marker.icon_sha256));
    m.insert("Title".into(), s(&marker.title));
    d.insert(MARKER_KEY.into(), Value::Dictionary(m));
    Value::Dictionary(d)
}

/// The localized `InfoPlist.strings` ([`LOCALIZED_STRINGS`]): the title as `CFBundleDisplayName`
/// and `CFBundleName`, written as a property list: CFBundle reads a strings table in either form
/// (Xcode's own build output is a binary property list), and no quoting rule of the text form
/// can then trip over a title.
pub fn render_strings(id: &Identity) -> Value {
    let mut d = Dictionary::new();
    d.insert("CFBundleDisplayName".into(), s(&id.title));
    d.insert("CFBundleName".into(), s(&id.title));
    Value::Dictionary(d)
}

/// Writes `value` as XML to `path`.
pub fn write(path: &Path, value: &Value) -> Result<(), String> {
    value.to_file_xml(path).map_err(|e| e.to_string())
}

fn get_str(d: &Dictionary, k: &str) -> Option<String> {
    d.get(k).and_then(Value::as_string).map(str::to_owned)
}

/// Reads an existing `Info.plist`.
pub fn read(path: &Path) -> Result<InfoFacts, String> {
    let v = Value::from_file(path).map_err(|e| e.to_string())?;
    let d = v
        .as_dictionary()
        .ok_or_else(|| "Info.plist is not a dictionary".to_owned())?;
    let marker = d
        .get(MARKER_KEY)
        .and_then(Value::as_dictionary)
        .and_then(|m| {
            Some(ShimMarker {
                schema: u32::try_from(m.get("Schema")?.as_unsigned_integer()?).ok()?,
                kind: get_str(m, "Kind")?,
                runtime: get_str(m, "Runtime")?,
                runtime_sha256: get_str(m, "RuntimeSha256")?,
                loader_sha256: get_str(m, "LoaderSha256")?,
                icon_sha256: get_str(m, "IconSha256")?,
                title: get_str(m, "Title")?,
            })
        });
    Ok(InfoFacts {
        bundle_id: get_str(d, "CFBundleIdentifier"),
        executable: get_str(d, "CFBundleExecutable"),
        name: get_str(d, "CFBundleName"),
        display_name: get_str(d, "CFBundleDisplayName"),
        localized: d
            .get("LSHasLocalizedDisplayName")
            .and_then(Value::as_boolean)
            .unwrap_or(false),
        marker,
    })
}

/// Reads an `InfoPlist.strings` written by [`render_strings`] (a property list).
pub fn read_strings(path: &Path) -> Result<LocalizedNames, String> {
    let v = Value::from_file(path).map_err(|e| e.to_string())?;
    let d = v
        .as_dictionary()
        .ok_or_else(|| "InfoPlist.strings is not a dictionary".to_owned())?;
    Ok(LocalizedNames {
        display_name: get_str(d, "CFBundleDisplayName"),
        name: get_str(d, "CFBundleName"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marker() -> ShimMarker {
        ShimMarker {
            schema: 1,
            kind: "game".into(),
            runtime: "runtime/sikarugir-11.0_1".into(),
            runtime_sha256: "67e29fb3".repeat(8),
            loader_sha256: "ab".repeat(32),
            icon_sha256: "cd".repeat(32),
            title: "Fallout Shelter".into(),
        }
    }

    #[test]
    fn game_and_steam_client_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Info.plist");
        let id = Identity {
            bundle_id: "io.github.dsgallups.jmac.lib.fallout-shelter".into(),
            executable: "fallout-shelter".into(),
            title: "Fallout Shelter".into(),
            kind: ShimKind::Game,
            file_stem: "fallout-shelter-67e29fb3".into(),
        };
        write(&p, &render(&id, &marker())).unwrap();
        let lint = std::process::Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&p)
            .output()
            .unwrap();
        assert!(lint.status.success(), "{lint:?}");
        let f = read(&p).unwrap();
        assert_eq!(f.bundle_id.as_deref(), Some(id.bundle_id.as_str()));
        assert_eq!(f.executable.as_deref(), Some("fallout-shelter"));
        assert_eq!(f.marker, Some(marker()));
        // The title is the process's name; the display name is the file name, localized to the
        // title by the strings table (module docs).
        assert_eq!(f.name.as_deref(), Some("Fallout Shelter"));
        assert_eq!(f.display_name.as_deref(), Some("fallout-shelter-67e29fb3"));
        assert!(f.localized);
        let text = std::fs::read_to_string(&p).unwrap();
        for key in [
            "LSApplicationCategoryType",
            "public.app-category.games",
            "LSSupportsGameMode",
            "GCSupportsGameMode",
            "GCSupportsControllerUserInteraction",
            "NSHighResolutionCapable",
            "NSMicrophoneUsageDescription",
            "NSLocalNetworkUsageDescription",
            "<string>15.0</string>",
            "<string>AppIcon</string>",
            "CFBundleDevelopmentRegion",
            "LSHasLocalizedDisplayName",
        ] {
            assert!(text.contains(key), "{key} missing");
        }

        let steam = Identity {
            bundle_id: "io.github.dsgallups.jmac.lib.steam-client".into(),
            executable: "steam-client".into(),
            title: "Steam (Windows)".into(),
            kind: ShimKind::SteamClient,
            file_stem: "steam-client-67e29fb3".into(),
        };
        write(&p, &render(&steam, &marker())).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.contains("Steam (Windows)"));
        for key in [
            "app-category.games",
            "LSSupportsGameMode",
            "GCSupportsGameMode",
        ] {
            assert!(!text.contains(key), "a non-game shim must not carry {key}");
        }
    }

    #[test]
    fn the_strings_table_carries_the_title_whatever_it_holds() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("InfoPlist.strings");
        let title = "Spooky's \"Jump\" Scare = Mansion; & <Co> \\ /* ü */";
        let id = Identity {
            bundle_id: "io.github.dsgallups.jmac.lib.x".into(),
            executable: "x".into(),
            title: title.into(),
            kind: ShimKind::Game,
            file_stem: "x-67e29fb3".into(),
        };
        write(&p, &render_strings(&id)).unwrap();
        // plutil reads it as a strings table would be read: a dictionary of two strings.
        let lint = std::process::Command::new("/usr/bin/plutil")
            .arg("-lint")
            .arg(&p)
            .output()
            .unwrap();
        assert!(lint.status.success(), "{lint:?}");
        let names = read_strings(&p).unwrap();
        assert_eq!(names.display_name.as_deref(), Some(title));
        assert_eq!(names.name.as_deref(), Some(title));
        assert!(read_strings(&dir.path().join("missing")).is_err());
    }

    #[test]
    fn a_plist_without_marker_reads_as_none() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("Info.plist");
        let mut d = Dictionary::new();
        d.insert("CFBundleIdentifier".into(), s("x"));
        write(&p, &Value::Dictionary(d)).unwrap();
        let f = read(&p).unwrap();
        assert_eq!(f.marker, None);
        assert!(!f.localized);
        assert!(read(&dir.path().join("missing")).is_err());
    }
}
