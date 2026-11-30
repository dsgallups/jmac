//! Steam Input off in the Wine Steam client (ARCHITECTURE §11.4 "Controllers"; MILESTONES WP-4.5
//! task 4): the client builder's one `config.vdf` edit (`controllers::steam_config_edit`, M4
//! contracts C3; `services::steam` passes it to `SteamClient::with_config_edit`).
//!
//! With Steam Input on, the Windows client reads the pad itself and hands a game its own virtual
//! XInput pad, so a game that also sees the real pad through winebus gets two (`pads`' Steam
//! Input duplicate). Turning it off for every controller family leaves one path: winebus.
//!
//! The settings are the client's global "Enable Steam Input for … controllers" switches, under
//! `InstallConfigStore/Software/Valve/Steam` of the client's `config/config.vdf`, `"0"` = off
//! [I: the key names are Steam's current ones as far as known; `docs/ATTENDED_QUEUE.md` row 63
//! checks them in the client's Settings ▸ Controller page]. That file also holds the client's
//! own login cache, so this module never reads a path: [`SteamInputOff`] edits the tree
//! `wtm_steam::client::config::apply` parsed, and `apply` writes it back (with the client
//! stopped, atomically, only when something changed, keeping the file's mode). No value is logged
//! or returned.

use wtm_steam::vdf::{Obj, Value};

/// Where the switches live in `config/config.vdf`.
pub(crate) const PATH: [&str; 4] = ["InstallConfigStore", "Software", "Valve", "Steam"];

/// The switches, all off (`"0"`): Xbox, PlayStation, Nintendo Switch and generic pads.
pub(crate) const OFF: [(&str, &str); 4] = [
    ("SteamController_XBoxSupport", "0"),
    ("SteamController_PSSupport", "0"),
    ("SteamController_SwitchSupport", "0"),
    ("SteamController_GenericGamepadSupport", "0"),
];

/// The child object `key` (ASCII case-insensitive, as Valve's KeyValues), created when missing.
/// A non-object value under that key is replaced by an object. `None` cannot happen (the slot is
/// an object by then); it keeps this path, which runs before every client start, free of panics.
fn child<'a>(o: &'a mut Obj, key: &str) -> Option<&'a mut Obj> {
    let i = match o.0.iter().position(|(k, _)| k.eq_ignore_ascii_case(key)) {
        Some(i) => i,
        None => {
            o.0.push((key.to_owned(), Value::Obj(Obj::new())));
            o.0.len() - 1
        }
    };
    let slot = &mut o.0.get_mut(i)?.1;
    if !matches!(slot, Value::Obj(_)) {
        *slot = Value::Obj(Obj::new());
    }
    match slot {
        Value::Obj(c) => Some(c),
        _ => None,
    }
}

/// Turns Steam Input off in a parsed `config/config.vdf`, creating the path when missing and
/// keeping every other entry (order included). Returns whether anything changed. It runs before
/// every Wine Steam client start, so a switch turned back on in the client's Settings ▸
/// Controller is off again at the next start.
pub(crate) fn steam_input_off(config: &mut Obj) -> bool {
    let mut o = config;
    for k in PATH {
        let Some(c) = child(o, k) else {
            return false;
        };
        o = c;
    }
    let mut changed = false;
    for (key, off) in OFF {
        match o.0.iter_mut().find(|(k, _)| k.eq_ignore_ascii_case(key)) {
            Some((_, v)) if v.as_str().as_deref() == Some(off) => {}
            Some((_, v)) => {
                *v = Value::Str(off.to_owned());
                changed = true;
            }
            None => {
                o.0.push((key.to_owned(), Value::Str(off.to_owned())));
                changed = true;
            }
        }
    }
    changed
}

/// The client's config edit: [`steam_input_off`] (M4 contracts C3).
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SteamInputOff;

impl wtm_steam::client::config::ConfigEdit for SteamInputOff {
    fn edit(&self, tree: &mut Obj) -> bool {
        steam_input_off(tree)
    }
}

/// Whether a parsed `config/config.vdf` has Steam Input off for every family.
#[cfg(test)]
pub(crate) fn is_off(config: &Obj) -> bool {
    OFF.iter().all(|(key, off)| {
        let mut path: Vec<&str> = PATH.to_vec();
        path.push(key);
        config.path_str(&path).as_deref() == Some(*off)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_steam::vdf::{parse_text, write_text};

    #[test]
    fn controllers_steam_input_off_sets_every_family_and_keeps_the_rest() {
        let text = r#""InstallConfigStore"
{
	"Software"
	{
		"valve"
		{
			"Steam"
			{
				"SteamController_PSSupport"		"2"
				"SteamController_XBoxSupport"		"0"
				"AutoUpdateWindowEnabled"		"0"
				"ConnectCache"
				{
					"abc"		"not-read-by-this-test"
				}
			}
		}
	}
	"Music"
	{
		"x"		"1"
	}
}
"#;
        let mut cfg = parse_text(text).unwrap();
        assert!(!is_off(&cfg));
        assert!(steam_input_off(&mut cfg));
        assert!(is_off(&cfg));
        // A second pass changes nothing.
        assert!(!steam_input_off(&mut cfg));
        let out = write_text(&cfg);
        let back = parse_text(&out).unwrap();
        assert!(is_off(&back));
        let steam = &["InstallConfigStore", "Software", "Valve", "Steam"];
        let mut p = steam.to_vec();
        p.push("AutoUpdateWindowEnabled");
        assert_eq!(back.path_str(&p).as_deref(), Some("0"));
        let mut p = steam.to_vec();
        p.extend(["ConnectCache", "abc"]);
        assert_eq!(back.path_str(&p).as_deref(), Some("not-read-by-this-test"));
        assert_eq!(
            back.path_str(&["InstallConfigStore", "Music", "x"])
                .as_deref(),
            Some("1")
        );
        // The existing "valve" spelling is kept, not doubled.
        assert_eq!(
            out.matches("valve").count() + out.matches("Valve").count(),
            1,
            "{out}"
        );
    }

    #[test]
    fn controllers_steam_input_off_builds_the_path_in_an_empty_config() {
        let mut cfg = Obj::new();
        assert!(steam_input_off(&mut cfg));
        assert!(is_off(&cfg));
        let out = write_text(&cfg);
        for (k, _) in OFF {
            assert!(out.contains(k), "{out}");
        }
        // A string where the path needs an object becomes one, without a panic.
        let mut cfg = parse_text("\"InstallConfigStore\"\n{\n\t\"Software\"\t\"x\"\n}\n").unwrap();
        assert!(steam_input_off(&mut cfg));
        assert!(is_off(&cfg));
    }

    /// The edit runs before every client start, so a switch the user turned back on in the
    /// client is off again at the next start (and a start with everything off writes nothing).
    #[test]
    fn controllers_steam_input_off_turns_a_reenabled_switch_off_again() {
        let mut cfg = Obj::new();
        assert!(steam_input_off(&mut cfg));
        assert!(!steam_input_off(&mut cfg));
        // The user turns Xbox support back on in the client.
        let steam = PATH
            .iter()
            .fold(&mut cfg, |o, k| child(o, k).expect("an object"));
        let (_, v) = steam
            .0
            .iter_mut()
            .find(|(k, _)| k == "SteamController_XBoxSupport")
            .expect("written above");
        *v = Value::Str("1".into());
        let mut cfg = parse_text(&write_text(&cfg)).unwrap();
        assert!(!is_off(&cfg));
        assert!(steam_input_off(&mut cfg));
        assert!(is_off(&cfg));
    }

    /// The fake login cache of the fixture below: it must stay in the file and never appear in
    /// anything the edit or `apply` returns.
    const CACHE_VALUE: &str = "fake-login-cache-7f3a9c1e";

    fn fixture() -> String {
        format!(
            "\"InstallConfigStore\"\n{{\n\t\"Software\"\n\t{{\n\t\t\"Valve\"\n\t\t{{\n\t\t\t\"Steam\"\n\t\t\t{{\n\t\t\t\t\"SteamController_PSSupport\"\t\t\"1\"\n\t\t\t\t\"ConnectCache\"\n\t\t\t\t{{\n\t\t\t\t\t\"1a2b3c4d\"\t\t\"{CACHE_VALUE}\"\n\t\t\t\t}}\n\t\t\t\t\"Accounts\"\n\t\t\t\t{{\n\t\t\t\t\t\"fake-account\"\n\t\t\t\t\t{{\n\t\t\t\t\t\t\"SteamID\"\t\t\"{CACHE_VALUE}-id\"\n\t\t\t\t\t}}\n\t\t\t\t}}\n\t\t\t}}\n\t\t}}\n\t}}\n}}\n"
        )
    }

    /// Task 4 through the seam the Steam client runs (`wtm_steam::client::config::apply`, M4
    /// contracts C3): the controllers' edit turns every family off in a fixture `config.vdf`,
    /// keeps the login cache in the file, writes only a change, and nothing it returns (nor
    /// `apply`'s error on a damaged file) carries a cache value.
    #[test]
    fn controllers_steam_input_off_through_the_clients_config_edit() {
        use std::os::unix::fs::PermissionsExt as _;
        use wtm_steam::client::config::apply;
        let edit = super::super::steam_config_edit().expect("the controllers supply the edit");
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("config/config.vdf");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, fixture()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

        let first = apply(&path, edit.as_ref());
        let said = format!("{first:?} {:?}", SteamInputOff);
        assert!(matches!(first, Ok(true)), "{said}");
        assert!(!said.contains(CACHE_VALUE), "{said}");
        let text = std::fs::read_to_string(&path).unwrap();
        let tree = parse_text(&text).unwrap();
        assert!(is_off(&tree), "{text}");
        let steam = ["InstallConfigStore", "Software", "Valve", "Steam"];
        let mut cache = steam.to_vec();
        cache.extend(["ConnectCache", "1a2b3c4d"]);
        assert_eq!(tree.path_str(&cache).as_deref(), Some(CACHE_VALUE));
        let mut id = steam.to_vec();
        id.extend(["Accounts", "fake-account", "SteamID"]);
        assert_eq!(
            tree.path_str(&id).as_deref(),
            Some(format!("{CACHE_VALUE}-id").as_str())
        );
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "the file keeps its mode");

        // A second start changes nothing, so the file is not written again.
        let before = std::fs::read(&path).unwrap();
        let again = apply(&path, edit.as_ref());
        assert!(matches!(again, Ok(false)), "{again:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before);

        // A damaged file is left alone, and the error says nothing of its content.
        let damaged = format!("\"InstallConfigStore\" {{ \"ConnectCache\" \"{CACHE_VALUE}");
        std::fs::write(&path, &damaged).unwrap();
        let e = apply(&path, edit.as_ref()).unwrap_err();
        let said = format!("{e:?} {e}");
        assert_eq!(e.kind, wtm_model::ErrorKind::Integrity, "{said}");
        assert!(!said.contains(CACHE_VALUE), "{said}");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), damaged);
    }
}
