//! The interim index of local games: one file per game, `<data>/library/.index/<id>.game`, with
//! `key=value` lines (`schema`, `id`, `title`, `slug`, `exe`, and since schema 2 `install_root`
//! and one `arg=` line per argument). Filesystem first (§5 rule 1): the file is self-describing
//! and written last through a temp file and a rename.
//!
//! **Schema 2** (M4 contracts C1, for WP-4.7's `game install-from`): an installed game's record
//! names its `install_root` (`d:` in its prefix; the entry is relative to it) and its launch
//! `args`. A schema-1 file reads as before (no root, no args), and a record without either is
//! written as schema 1, so M3 binaries keep reading what they wrote. An installer's game gets its
//! id before its exe is known ([`fresh_local_id`]); `game add` keeps [`local_id`] (by path).
//!
//! It stands in for `state.sqlite`'s library table (WP-1.1's migration runner, WP-1.3a's
//! `0030_library.sql`) until WP-1.10 wires the store; `doctor --reindex` can import these files
//! then (contract-changes, WP-1.3b). `library/` otherwise holds game files under slugs, which are
//! `[a-z0-9-]` only, so the dot directory cannot collide with a game.

use std::path::{Path, PathBuf};
use wtm_model::{CoreError, GameId, UnixPath};

/// One local game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Record {
    pub id: GameId,
    pub title: String,
    /// `wtm_model::slug(title)`, fixed when the game was added (shim and prefix names use it).
    pub slug: String,
    /// The picked Windows program (absolute).
    pub exe: UnixPath,
    /// An installed game's folder (`d:` in its prefix), with `exe` inside it; `None`: `d:` is the
    /// exe's directory (a picked program).
    pub install_root: Option<UnixPath>,
    /// Launch arguments the installer recorded (the shortcut's).
    pub args: Vec<String>,
}

/// The schema this build writes for a record with an install root or arguments.
const SCHEMA: u32 = 2;
/// The schema of a record without either (what M3 wrote and reads).
const SCHEMA_V1: u32 = 1;

pub(crate) fn dir(data: &Path) -> PathBuf {
    data.join("library").join(".index")
}

fn file_of(data: &Path, id: &GameId) -> PathBuf {
    dir(data).join(format!("{}.game", id.as_str().replace(':', "-")))
}

/// `\` → `\\`, newline → `\n`, carriage return → `\r`.
fn escape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    for c in v.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out
}

fn unescape(v: &str) -> String {
    let mut out = String::with_capacity(v.len());
    let mut it = v.chars();
    while let Some(c) = it.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match it.next() {
            Some('n') => out.push('\n'),
            Some('r') => out.push('\r'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

pub(crate) fn encode(r: &Record) -> String {
    let v2 = r.install_root.is_some() || !r.args.is_empty();
    let mut out = format!(
        "schema={}\nid={}\ntitle={}\nslug={}\nexe={}\n",
        if v2 { SCHEMA } else { SCHEMA_V1 },
        escape(r.id.as_str()),
        escape(&r.title),
        escape(&r.slug),
        escape(r.exe.as_str())
    );
    if let Some(root) = &r.install_root {
        out.push_str(&format!("install_root={}\n", escape(root.as_str())));
    }
    for a in &r.args {
        out.push_str(&format!("arg={}\n", escape(a)));
    }
    out
}

/// Parses a record; `None` for a file of another schema or with a missing or invalid field.
pub(crate) fn decode(text: &str) -> Option<Record> {
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(unescape)
    };
    let schema = get("schema")?.parse::<u32>().ok()?;
    if schema != SCHEMA && schema != SCHEMA_V1 {
        return None;
    }
    let exe = UnixPath::new(get("exe")?).ok()?;
    let (install_root, args) = if schema == SCHEMA {
        let root = match get("install_root") {
            Some(r) => Some(UnixPath::new(r).ok()?),
            None => None,
        };
        let args = text
            .lines()
            .filter_map(|l| l.strip_prefix("arg="))
            .map(unescape)
            .collect();
        (root, args)
    } else {
        (None, Vec::new())
    };
    // The entry lies inside its install root.
    if let Some(root) = &install_root
        && (!exe.starts_with(root) || &exe == root)
    {
        return None;
    }
    Some(Record {
        id: GameId::new(get("id")?).ok()?,
        title: get("title")?,
        slug: get("slug")?,
        exe,
        install_root,
        args,
    })
}

fn io(what: &str, p: &Path, e: std::io::Error) -> CoreError {
    CoreError::internal(format!("{what} {}: {e}", p.display()))
}

/// Every readable record, ordered by title then id. A missing index is an empty library.
pub(crate) fn list(data: &Path) -> Result<Vec<Record>, CoreError> {
    let d = dir(data);
    let rd = match std::fs::read_dir(&d) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("read", &d, e)),
    };
    let mut out: Vec<Record> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "game"))
        .filter_map(|e| std::fs::read_to_string(e.path()).ok())
        .filter_map(|t| decode(&t))
        .collect();
    out.sort_by(|a, b| {
        a.title
            .to_lowercase()
            .cmp(&b.title.to_lowercase())
            .then_with(|| a.id.cmp(&b.id))
    });
    Ok(out)
}

pub(crate) fn get(data: &Path, id: &GameId) -> Result<Option<Record>, CoreError> {
    let f = file_of(data, id);
    match std::fs::read_to_string(&f) {
        Ok(t) => Ok(decode(&t).filter(|r| &r.id == id)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io("read", &f, e)),
    }
}

/// Writes `r` (temp file, then rename).
pub(crate) fn put(data: &Path, r: &Record) -> Result<(), CoreError> {
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| io("create", &d, e))?;
    let f = file_of(data, &r.id);
    let tmp = f.with_extension("game.tmp");
    std::fs::write(&tmp, encode(r)).map_err(|e| io("write", &tmp, e))?;
    std::fs::rename(&tmp, &f).map_err(|e| io("rename", &f, e))
}

/// Removes `id`'s record; `false` if there was none.
pub(crate) fn remove(data: &Path, id: &GameId) -> Result<bool, CoreError> {
    let f = file_of(data, id);
    match std::fs::remove_file(&f) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io("remove", &f, e)),
    }
}

/// A routing fact learned for one game (WP-3.9): after a reroute to the Steam prefix (§7.6, a
/// `SteamNotReady` outcome in the game's own prefix) it needs the Windows client. M3 kept one
/// file per game beside its record, `<data>/library/.index/<id>.route` (`schema`,
/// `needs_steam_client`), also for Steam titles that have no `.game` record. WP-4.1's
/// `learned_routes` table took it over (`services::learned`): these files are only read (until
/// `doctor --reindex` imports them) and removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LearnedRoute {
    pub needs_steam_client: bool,
}

fn route_file(data: &Path, id: &GameId) -> PathBuf {
    dir(data).join(format!("{}.route", id.as_str().replace(':', "-")))
}

/// The learned route of `id`, if any (an unreadable or other-schema file counts as none).
pub(crate) fn get_route(data: &Path, id: &GameId) -> Result<Option<LearnedRoute>, CoreError> {
    let f = route_file(data, id);
    let text = match std::fs::read_to_string(&f) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(io("read", &f, e)),
    };
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
    };
    if get("schema").and_then(|v| v.parse::<u32>().ok()) != Some(SCHEMA) {
        return Ok(None);
    }
    Ok(match get("needs_steam_client") {
        Some("true") => Some(LearnedRoute {
            needs_steam_client: true,
        }),
        Some("false") => Some(LearnedRoute {
            needs_steam_client: false,
        }),
        _ => None,
    })
}

/// Writes the learned route of `id` (temp file, then rename), as M3 did: tests make M3 roots.
#[cfg(test)]
pub(crate) fn put_route(data: &Path, id: &GameId, r: LearnedRoute) -> Result<(), CoreError> {
    let d = dir(data);
    std::fs::create_dir_all(&d).map_err(|e| io("create", &d, e))?;
    let f = route_file(data, id);
    let tmp = f.with_extension("route.tmp");
    let text = format!(
        "schema={SCHEMA}\nneeds_steam_client={}\n",
        r.needs_steam_client
    );
    std::fs::write(&tmp, text).map_err(|e| io("write", &tmp, e))?;
    std::fs::rename(&tmp, &f).map_err(|e| io("rename", &f, e))
}

/// Every M3 `.route` file in the index, as `(game, needs_steam_client)`, in id order (unreadable
/// or other-schema files are skipped, as [`get_route`] reads them).
pub(crate) fn routes(data: &Path) -> Result<Vec<(GameId, bool)>, CoreError> {
    let d = dir(data);
    let entries = match std::fs::read_dir(&d) {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(io("read", &d, e)),
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry.map_err(|e| io("read", &d, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".route") else {
            continue;
        };
        let Some((store, rest)) = stem.split_once('-') else {
            continue;
        };
        let Ok(id) = GameId::new(format!("{store}:{rest}")) else {
            continue;
        };
        if let Some(r) = get_route(data, &id)? {
            out.push((id, r.needs_steam_client));
        }
    }
    out.sort();
    Ok(out)
}

/// Removes the learned route file of `id`; `false` if there was none.
pub(crate) fn remove_route(data: &Path, id: &GameId) -> Result<bool, CoreError> {
    let f = route_file(data, id);
    match std::fs::remove_file(&f) {
        Ok(()) => Ok(true),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io("remove", &f, e)),
    }
}

/// FNV-1a 64 with a seed (stable across Rust versions, unlike `DefaultHasher`).
fn fnv1a(seed: u64, bytes: &[u8]) -> u64 {
    let mut h = 0xcbf2_9ce4_8422_2325u64 ^ seed;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// The id of a local game picked at `exe`: `local:<uuid>` derived from the path, so adding the
/// same program twice finds the existing entry instead of making a second one.
pub(crate) fn local_id(exe: &UnixPath) -> Result<GameId, CoreError> {
    uuid_id(exe.as_str().as_bytes())
}

/// A fresh `local:<uuid>` for a game whose exe is not known yet (an installer's, WP-4.7's
/// `game install-from`, M4 contracts C1): from the clock, the process and a counter, so two
/// installs never share one.
pub(crate) fn fresh_local_id() -> Result<GameId, CoreError> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seed = format!(
        "fresh:{nanos}:{}:{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    );
    uuid_id(seed.as_bytes())
}

fn uuid_id(b: &[u8]) -> Result<GameId, CoreError> {
    let hi = fnv1a(0, b);
    let lo = fnv1a(0x9e37_79b9_7f4a_7c15, b);
    let uuid = format!(
        "{:08x}-{:04x}-{:04x}-{:04x}-{:012x}",
        hi >> 32,
        (hi >> 16) & 0xffff,
        hi & 0xffff,
        lo >> 48,
        lo & 0xffff_ffff_ffff
    );
    GameId::local(&uuid).map_err(|e| CoreError::internal(e.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(title: &str) -> Record {
        let exe = UnixPath::new(format!("/g/{title}/game.exe")).unwrap();
        Record {
            id: local_id(&exe).unwrap(),
            title: title.into(),
            slug: wtm_model::slug(title),
            exe,
            install_root: None,
            args: Vec::new(),
        }
    }

    /// M4 contracts C1: an installed game's record names its root and arguments (schema 2); a
    /// record without them stays schema 1, and a schema-1 file still reads.
    #[test]
    fn installed_records_carry_their_root_and_args() {
        let d = tempfile::tempdir().unwrap();
        let plain = rec("Plain");
        assert!(
            encode(&plain).starts_with("schema=1\n"),
            "M3 readers keep it"
        );
        let mut inst = rec("Installed");
        inst.id = fresh_local_id().unwrap();
        assert_ne!(inst.id, fresh_local_id().unwrap(), "fresh ids differ");
        inst.install_root = Some(UnixPath::new("/g/Installed").unwrap());
        inst.args = vec!["-windowed".into(), "a b\nc".into()];
        assert!(encode(&inst).starts_with("schema=2\n"));
        put(d.path(), &inst).unwrap();
        put(d.path(), &plain).unwrap();
        assert_eq!(get(d.path(), &inst.id).unwrap(), Some(inst.clone()));
        assert_eq!(get(d.path(), &plain.id).unwrap(), Some(plain.clone()));
        // An M3 file (schema 1) reads with no root and no args.
        let v1 = "schema=1\nid=local:00000000-0000-0000-0000-000000000001\ntitle=Old\nslug=old\nexe=/g/old.exe\n";
        let r = decode(v1).unwrap();
        assert_eq!((r.install_root, r.args.len()), (None, 0));
        // An entry outside its root is refused.
        let mut bad = inst.clone();
        bad.install_root = Some(UnixPath::new("/elsewhere").unwrap());
        assert_eq!(decode(&encode(&bad)), None);
    }

    #[test]
    fn records_round_trip_through_files() {
        let d = tempfile::tempdir().unwrap();
        assert!(list(d.path()).unwrap().is_empty(), "no index yet");
        let mut a = rec("Zeta");
        a.title = "Zeta\nwith \\ newline".into();
        let b = rec("alpha");
        put(d.path(), &a).unwrap();
        put(d.path(), &b).unwrap();
        assert_eq!(get(d.path(), &a.id).unwrap(), Some(a.clone()));
        assert_eq!(list(d.path()).unwrap(), [b.clone(), a.clone()], "by title");
        assert!(remove(d.path(), &a.id).unwrap());
        assert!(!remove(d.path(), &a.id).unwrap());
        assert_eq!(get(d.path(), &a.id).unwrap(), None);
        // Unknown schemas and junk are skipped, never fatal.
        std::fs::write(dir(d.path()).join("x.game"), "schema=9\n").unwrap();
        std::fs::write(dir(d.path()).join("y.game"), "garbage").unwrap();
        assert_eq!(list(d.path()).unwrap(), [b]);
    }

    #[test]
    fn learned_routes_round_trip_beside_the_records() {
        let d = tempfile::tempdir().unwrap();
        let id = GameId::steam(967460);
        assert_eq!(get_route(d.path(), &id).unwrap(), None);
        put_route(
            d.path(),
            &id,
            LearnedRoute {
                needs_steam_client: true,
            },
        )
        .unwrap();
        assert_eq!(
            get_route(d.path(), &id).unwrap(),
            Some(LearnedRoute {
                needs_steam_client: true
            })
        );
        assert!(list(d.path()).unwrap().is_empty(), "a route is not a game");
        std::fs::write(route_file(d.path(), &id), "schema=9\n").unwrap();
        assert_eq!(get_route(d.path(), &id).unwrap(), None);
        assert!(remove_route(d.path(), &id).unwrap());
        assert!(!remove_route(d.path(), &id).unwrap());
    }

    #[test]
    fn local_ids_are_stable_and_valid() {
        let p = UnixPath::new("/Games/hello64.exe").unwrap();
        let id = local_id(&p).unwrap();
        assert_eq!(id, local_id(&p).unwrap());
        assert_eq!(id.store(), "local");
        assert_ne!(
            id,
            local_id(&UnixPath::new("/Games/hello32.exe").unwrap()).unwrap()
        );
    }
}
