//! Identifiers (ARCHITECTURE §4 `ids.rs`). IPC-facing ids are strings or `u32`.
//!
//! Every string id is validated on construction and on deserialisation, so a value of the type is
//! always well formed: ids become directory names (`prefixes/<prefix-id>`), bundle ids and CLI
//! keys, so a stray `/` or `..` must be unrepresentable.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

/// A string that is not a valid id of the named kind.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid {kind} {value:?}: {reason}")]
pub struct IdError {
    pub kind: &'static str,
    pub value: String,
    pub reason: &'static str,
}

macro_rules! string_id {
    ($(#[$meta:meta])* $name:ident, $kind:literal, $validate:expr) => {
        $(#[$meta])*
        #[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[cfg_attr(feature = "specta", derive(specta::Type), specta(type = String))]
        pub struct $name(String);

        impl $name {
            /// Validates (and, where the kind defines one, normalises) `s`.
            pub fn new(s: impl Into<String>) -> Result<$name, IdError> {
                let s = s.into();
                let check: fn(&str) -> Result<String, &'static str> = $validate;
                match check(&s) {
                    Ok(normal) => Ok($name(normal)),
                    Err(reason) => Err(IdError { kind: $kind, value: s, reason }),
                }
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }

            pub fn into_string(self) -> String {
                self.0
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({:?})", stringify!($name), self.0)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl FromStr for $name {
            type Err = IdError;
            fn from_str(s: &str) -> Result<$name, IdError> {
                $name::new(s)
            }
        }

        impl TryFrom<String> for $name {
            type Error = IdError;
            fn try_from(s: String) -> Result<$name, IdError> {
                $name::new(s)
            }
        }

        impl TryFrom<&str> for $name {
            type Error = IdError;
            fn try_from(s: &str) -> Result<$name, IdError> {
                $name::new(s)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0
            }
        }

        impl AsRef<str> for $name {
            fn as_ref(&self) -> &str {
                &self.0
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<$name, D::Error> {
                let s = String::deserialize(d)?;
                $name::new(s).map_err(serde::de::Error::custom)
            }
        }
    };
}

// ---------------------------------------------------------------------------------------------
// validators (pure, byte-level; ids are ASCII)

fn charset(
    s: &str,
    max: usize,
    first: fn(u8) -> bool,
    rest: fn(u8) -> bool,
) -> Result<(), &'static str> {
    let b = s.as_bytes();
    match b.first() {
        None => Err("empty"),
        Some(_) if b.len() > max => Err("too long"),
        Some(&c) if !first(c) => Err("bad first character"),
        Some(_) if !b[1..].iter().all(|&c| rest(c)) => Err("bad character"),
        Some(_) => Ok(()),
    }
}

fn lower_alnum(c: u8) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit()
}

/// `[a-z0-9._+-]`: renderer and artifact names (`dxmt-0.80`, `sikarugir-11.0_1`).
fn name_char(c: u8) -> bool {
    lower_alnum(c) || matches!(c, b'.' | b'_' | b'+' | b'-')
}

fn kebab_char(c: u8) -> bool {
    lower_alnum(c) || c == b'-'
}

fn validate_game_id(s: &str) -> Result<String, &'static str> {
    let (store, rest) = s.split_once(':').ok_or("expected <store>:<id>")?;
    charset(store, 16, |c| c.is_ascii_lowercase(), lower_alnum).map_err(|_| "bad store")?;
    match store {
        "steam" => {
            if rest.is_empty() || !rest.bytes().all(|c| c.is_ascii_digit()) {
                return Err("steam id must be a decimal appid");
            }
            rest.parse::<u32>().map_err(|_| "appid out of range")?;
        }
        "local" => charset(
            rest,
            64,
            |c| c.is_ascii_hexdigit(),
            |c| c.is_ascii_hexdigit() || c == b'-',
        )
        .map_err(|_| "local id must be a uuid")?,
        _ => charset(
            rest,
            128,
            |c| c.is_ascii_alphanumeric(),
            |c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'),
        )?,
    }
    Ok(s.to_owned())
}

fn validate_artifact_id(s: &str) -> Result<String, &'static str> {
    let (kind, name) = s.split_once('/').ok_or("expected <kind>/<name>")?;
    ArtifactKind::parse(kind).ok_or("unknown artifact kind")?;
    charset(name, 96, lower_alnum, name_char)?;
    Ok(s.to_owned())
}

fn validate_renderer_id(s: &str) -> Result<String, &'static str> {
    charset(s, 64, lower_alnum, name_char)?;
    Ok(s.to_owned())
}

fn validate_prefix_id(s: &str) -> Result<String, &'static str> {
    charset(
        s,
        160,
        |c| c.is_ascii_alphanumeric(),
        |c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'),
    )?;
    PrefixIdKind::of(s).ok_or("prefix id must start with g-, steam-, tmpl-, x- or s-")?;
    if s.contains("..") {
        return Err("contains ..");
    }
    Ok(s.to_owned())
}

fn validate_session_id(s: &str) -> Result<String, &'static str> {
    // ULID: 26 Crockford base32 characters; the first encodes the top 3 bits of the timestamp.
    let b = s.as_bytes();
    if b.len() != 26 {
        return Err("a ULID has 26 characters");
    }
    let crockford = |c: u8| c.is_ascii_digit() || (c.is_ascii_uppercase() && !b"ILOU".contains(&c));
    if !b.iter().all(|&c| crockford(c)) {
        return Err("not Crockford base32 (uppercase, no I L O U)");
    }
    if b[0] > b'7' {
        return Err("timestamp overflow");
    }
    Ok(s.to_owned())
}

fn validate_kebab(s: &str) -> Result<String, &'static str> {
    charset(s, 64, lower_alnum, kebab_char)?;
    Ok(s.to_owned())
}

fn validate_canary_id(s: &str) -> Result<String, &'static str> {
    charset(s, 96, lower_alnum, name_char)?;
    Ok(s.to_owned())
}

fn validate_lane_id(s: &str) -> Result<String, &'static str> {
    charset(s, 32, lower_alnum, kebab_char)?;
    Ok(s.to_owned())
}

fn validate_dll_name(s: &str) -> Result<String, &'static str> {
    let lower = s.to_ascii_lowercase();
    charset(
        &lower,
        64,
        |c| lower_alnum(c) || c == b'_',
        |c| lower_alnum(c) || matches!(c, b'_' | b'.' | b'-'),
    )?;
    Ok(lower)
}

fn validate_steam_id(s: &str) -> Result<String, &'static str> {
    if s.is_empty() || s.len() > 20 || !s.bytes().all(|c| c.is_ascii_digit()) {
        return Err("expected a decimal SteamID64");
    }
    s.parse::<u64>().map_err(|_| "out of range")?;
    Ok(s.to_owned())
}

fn validate_issue_flag(s: &str) -> Result<String, &'static str> {
    charset(s, 64, lower_alnum, |c| {
        kebab_char(c) || c == b':' || c == b'.'
    })?;
    Ok(s.to_owned())
}

fn validate_catalog_rev(s: &str) -> Result<String, &'static str> {
    // YYYY-MM-DD.N (ARCHITECTURE §6: "the date plus a counter")
    let (date, counter) = s.split_once('.').ok_or("expected YYYY-MM-DD.N")?;
    let d = date.as_bytes();
    let digits = |r: std::ops::Range<usize>| d[r].iter().all(u8::is_ascii_digit);
    if d.len() != 10
        || d[4] != b'-'
        || d[7] != b'-'
        || !digits(0..4)
        || !digits(5..7)
        || !digits(8..10)
    {
        return Err("expected YYYY-MM-DD.N");
    }
    let month: u8 = date[5..7].parse().map_err(|_| "bad month")?;
    let day: u8 = date[8..10].parse().map_err(|_| "bad day")?;
    if !(1..=12).contains(&month) || !(1..=31).contains(&day) {
        return Err("bad date");
    }
    if counter.is_empty() || !counter.bytes().all(|c| c.is_ascii_digit()) {
        return Err("counter must be a decimal number");
    }
    counter.parse::<u32>().map_err(|_| "counter out of range")?;
    Ok(s.to_owned())
}

// ---------------------------------------------------------------------------------------------
// the ids

string_id!(
    /// `steam:588430` | `local:<uuid>` (later `gog:…`, `epic:…`).
    GameId,
    "game id",
    validate_game_id
);

impl GameId {
    pub fn steam(appid: u32) -> GameId {
        GameId(format!("steam:{appid}"))
    }

    /// `local:<uuid>`; the uuid is generated by the caller (the model does no I/O or randomness).
    pub fn local(uuid: &str) -> Result<GameId, IdError> {
        GameId::new(format!("local:{uuid}"))
    }

    /// The store prefix (`steam`, `local`, …).
    pub fn store(&self) -> &str {
        self.0.split_once(':').map_or("", |(s, _)| s)
    }

    pub fn steam_appid(&self) -> Option<u32> {
        match self.0.split_once(':') {
            Some(("steam", n)) => n.parse().ok(),
            _ => None,
        }
    }
}

string_id!(
    /// `runtime/sikarugir-11.0_1`, `renderer/dxmt-0.80`, `component/depotdownloader-3.4.0`.
    ArtifactId,
    "artifact id",
    validate_artifact_id
);

impl ArtifactId {
    pub fn kind(&self) -> ArtifactKind {
        // The constructor guarantees a known kind before the `/`.
        self.0
            .split_once('/')
            .and_then(|(k, _)| ArtifactKind::parse(k))
            .unwrap_or(ArtifactKind::Component)
    }

    /// The part after `<kind>/`.
    pub fn name(&self) -> &str {
        self.0.split_once('/').map_or(&self.0[..], |(_, n)| n)
    }
}

/// The `transform` of a builtin-marked PE flavour (`pe_flavours.builtin.transform`, §8.3): the
/// derived copy carries Wine's builtin stamp.
pub const BUILTIN_STAMP: &str = "builtin-stamp";

/// The id of the derived artifact that `transform` makes from `input` (§5, §8.3):
/// `derived/<input name>-builtin` for [`BUILTIN_STAMP`], else `derived/<input name>-<transform>`
/// (`derived/dxvk-macos-1.10.3-20230507-builtin` from `renderer/dxvk-macos-1.10.3-20230507`).
/// `wtm-render` (which builds the artifact) and `wtm-plan` (which looks it up in the installed set)
/// both name it through this function. `None` for an empty transform or when the result is not a
/// valid artifact id.
pub fn derived_artifact_id(input: &ArtifactId, transform: &str) -> Option<ArtifactId> {
    let suffix = match transform {
        "" => return None,
        BUILTIN_STAMP => "builtin",
        other => other,
    };
    format!("derived/{}-{suffix}", input.name()).parse().ok()
}

/// The artifact families of `$DATA/artifacts/` (ARCHITECTURE §5).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub enum ArtifactKind {
    Runtime,
    Renderer,
    /// SteamSetup, DepotDownloader, winetricks, test games.
    Component,
    /// The user's D3DMetal (GPTK) import (§8.4).
    Imported,
    /// Deterministic transforms of verified inputs (builtin-marked DLLs, `sik-deps`).
    Derived,
}

impl ArtifactKind {
    pub const ALL: [ArtifactKind; 5] = [
        ArtifactKind::Runtime,
        ArtifactKind::Renderer,
        ArtifactKind::Component,
        ArtifactKind::Imported,
        ArtifactKind::Derived,
    ];

    /// The id prefix (`runtime` in `runtime/sikarugir-11.0_1`).
    pub fn as_str(self) -> &'static str {
        match self {
            ArtifactKind::Runtime => "runtime",
            ArtifactKind::Renderer => "renderer",
            ArtifactKind::Component => "component",
            ArtifactKind::Imported => "imported",
            ArtifactKind::Derived => "derived",
        }
    }

    /// The directory under `$DATA/artifacts/` (§5).
    pub fn dir(self) -> &'static str {
        match self {
            ArtifactKind::Runtime => "runtimes",
            ArtifactKind::Renderer => "renderers",
            ArtifactKind::Component => "components",
            ArtifactKind::Imported => "imported",
            ArtifactKind::Derived => "derived",
        }
    }

    pub fn parse(s: &str) -> Option<ArtifactKind> {
        ArtifactKind::ALL.into_iter().find(|k| k.as_str() == s)
    }
}

/// A pinned artifact: id, version and the sha256 of its archive (the content address).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct ArtifactRef {
    pub id: ArtifactId,
    pub version: String,
    pub sha256: Digest,
}

impl ArtifactRef {
    /// `<name>-<ver>-<sha8>`-style directory suffix: the first 8 hex digits of the sha256 (§5 rule 2).
    pub fn sha8(&self) -> String {
        self.sha256.sha8()
    }
}

string_id!(
    /// `dxmt-0.80` | `wined3d-vk` | `vkd3d-wine` | `winemetalgl-3.9.0` | `d3dmetal-<ver>`.
    RendererId,
    "renderer id",
    validate_renderer_id
);

string_id!(
    /// `g-<slug>-<rt8>` | `steam-<acct8>-<rt8>` | `tmpl-<rt8>-r<rev>` | `x-<bundle-id>` |
    /// `s-<name>-<rt8>` (scratch prefixes, `prefix create --scratch`).
    PrefixId,
    "prefix id",
    validate_prefix_id
);

/// Which family a [`PrefixId`] belongs to, read from its prefix.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PrefixIdKind {
    Game,
    Steam,
    Template,
    Export,
    Scratch,
}

impl PrefixIdKind {
    fn of(s: &str) -> Option<PrefixIdKind> {
        [
            ("g-", PrefixIdKind::Game),
            ("steam-", PrefixIdKind::Steam),
            ("tmpl-", PrefixIdKind::Template),
            ("x-", PrefixIdKind::Export),
            ("s-", PrefixIdKind::Scratch),
        ]
        .into_iter()
        .find(|(p, _)| s.len() > p.len() && s.starts_with(p))
        .map(|(_, k)| k)
    }
}

impl PrefixId {
    pub fn kind(&self) -> PrefixIdKind {
        PrefixIdKind::of(&self.0).unwrap_or(PrefixIdKind::Scratch)
    }

    /// `g-<slug>-<rt8>`: a game's own prefix on runtime `rt8` (first 8 hex digits of its sha256).
    pub fn game(slug: &str, rt8: &str) -> Result<PrefixId, IdError> {
        PrefixId::new(format!("g-{slug}-{rt8}"))
    }

    /// `steam-<acct8>-<rt8>`: the Steam prefix of one account (kept for a later multi-account
    /// build; v1 names its one Steam prefix with [`PrefixId::steam_local`]).
    pub fn steam(acct8: &str, rt8: &str) -> Result<PrefixId, IdError> {
        PrefixId::new(format!("steam-{acct8}-{rt8}"))
    }

    /// `steam-local-<rt8>`: v1's one Steam prefix (§12.1: one account). It carries no account
    /// because the client is provisioned before wintomac's sign-in, and the id never changes later
    /// (§5 rule 9: absolute paths in the AOT cache, shims and `libraryfolders.vdf`). `local` is
    /// not 8 hex digits, so it never collides with an `<acct8>` (contract-changes "WP-1.8b"
    /// item 1).
    pub fn steam_local(rt8: &str) -> Result<PrefixId, IdError> {
        PrefixId::steam("local", rt8)
    }

    /// `x-<bundle-id>`: an export's prefix.
    pub fn export(bundle_id: &str) -> Result<PrefixId, IdError> {
        PrefixId::new(format!("x-{bundle_id}"))
    }

    /// `s-<name>-<rt8>`: a scratch prefix.
    pub fn scratch(name: &str, rt8: &str) -> Result<PrefixId, IdError> {
        PrefixId::new(format!("s-{name}-{rt8}"))
    }
}

/// A settled template: `tmpl-<rt8>-r<rev>` (one per runtime digest and template revision, §9.1).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(type = String))]
pub struct TemplateId {
    rt8: String,
    rev: u32,
}

impl TemplateId {
    /// `rt8` is the first 8 lowercase hex digits of the runtime's sha256.
    pub fn new(rt8: &str, rev: u32) -> Result<TemplateId, IdError> {
        let b = rt8.as_bytes();
        if b.len() != 8
            || !b
                .iter()
                .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(c))
        {
            return Err(IdError {
                kind: "template id",
                value: format!("tmpl-{rt8}-r{rev}"),
                reason: "rt8 must be 8 lowercase hex digits",
            });
        }
        Ok(TemplateId {
            rt8: rt8.to_owned(),
            rev,
        })
    }

    pub fn for_runtime(runtime: &ArtifactRef, rev: u32) -> TemplateId {
        TemplateId {
            rt8: runtime.sha8(),
            rev,
        }
    }

    pub fn rt8(&self) -> &str {
        &self.rt8
    }

    pub fn rev(&self) -> u32 {
        self.rev
    }

    /// The template's own prefix id (templates live under `templates/<id>/`).
    pub fn prefix_id(&self) -> PrefixId {
        PrefixId(self.to_string())
    }
}

impl fmt::Display for TemplateId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "tmpl-{}-r{}", self.rt8, self.rev)
    }
}

impl FromStr for TemplateId {
    type Err = IdError;

    fn from_str(s: &str) -> Result<TemplateId, IdError> {
        let bad = || IdError {
            kind: "template id",
            value: s.to_owned(),
            reason: "expected tmpl-<rt8>-r<rev>",
        };
        let rest = s.strip_prefix("tmpl-").ok_or_else(bad)?;
        let (rt8, rev) = rest.split_once("-r").ok_or_else(bad)?;
        if rev.is_empty() || !rev.bytes().all(|c| c.is_ascii_digit()) {
            return Err(bad());
        }
        TemplateId::new(rt8, rev.parse().map_err(|_| bad())?)
    }
}

impl Serialize for TemplateId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for TemplateId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<TemplateId, D::Error> {
        String::deserialize(d)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

string_id!(
    /// A ULID, generated by the supervisor when a session is journaled.
    SessionId,
    "session id",
    validate_session_id
);

/// A background job, numbered by the core's `JobManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(transparent)]
#[cfg_attr(feature = "specta", derive(specta::Type))]
pub struct JobId(pub u32);

impl fmt::Display for JobId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.0)
    }
}

string_id!(
    /// A failure signature in `catalog/signatures.toml` (`disk-full`, `steam-api-init-failed`).
    SignatureId,
    "signature id",
    validate_kebab
);

string_id!(
    /// A canary case (`d3d11tri-x64-dxmt-0.80`).
    CanaryId,
    "canary id",
    validate_canary_id
);

string_id!(
    /// `cx` | `upstream` | later `cx-self`, `arm64-fex`.
    LaneId,
    "lane id",
    validate_lane_id
);

impl LaneId {
    pub fn cx() -> LaneId {
        LaneId("cx".to_owned())
    }

    pub fn upstream() -> LaneId {
        LaneId("upstream".to_owned())
    }
}

string_id!(
    /// A Windows module name as Wine's `WINEDLLOVERRIDES` spells it (`d3d11`, `winedbg.exe`).
    /// Normalised to lowercase (Wine compares case-insensitively).
    DllName,
    "dll name",
    validate_dll_name
);

string_id!(
    /// A SteamID64. A string because it exceeds 2^53 (it can never be a TypeScript `number`).
    SteamId,
    "steam id",
    validate_steam_id
);

impl SteamId {
    /// `<acct8>`: the first 8 lowercase hex digits of sha256 of the SteamID64 as text. The
    /// account's short id in paths (`steam/accounts/<acct8>/`, [`PrefixId::steam`]), so no path
    /// shows the SteamID (ARCHITECTURE §5; contract-changes WP-1.8a item 4.1).
    pub fn acct8(&self) -> String {
        use sha2::Digest as _;
        Digest(sha2::Sha256::digest(self.as_str().as_bytes()).into()).sha8()
    }
}

string_id!(
    /// A known-issue flag from the research 05 vocabulary (`anticheat-kernel`, `needs-avx`,
    /// `cutscenes-mf-missing`, `needs-launcher:<name>`).
    IssueFlag,
    "issue flag",
    validate_issue_flag
);

string_id!(
    /// `catalog_rev`: the date plus a counter, `2026-11-01.1` (ARCHITECTURE §6).
    CatalogRev,
    "catalog rev",
    validate_catalog_rev
);

/// A sha256 digest. Serialises as 64 lowercase hex digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[cfg_attr(feature = "specta", derive(specta::Type), specta(type = String))]
pub struct Digest(pub [u8; 32]);

/// A string that is not 64 hex digits.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid sha256 {0:?}: expected 64 lowercase hex digits")]
pub struct DigestError(pub String);

impl Digest {
    /// Parses 64 **lowercase** hex digits (the catalog's canonical form; `cargo xtask check`
    /// rejects uppercase too).
    pub fn parse_hex(s: &str) -> Result<Digest, DigestError> {
        let b = s.as_bytes();
        if b.len() != 64 {
            return Err(DigestError(s.to_owned()));
        }
        let nibble = |c: u8| match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            _ => None,
        };
        let mut out = [0u8; 32];
        for (slot, &[hi, lo]) in out.iter_mut().zip(b.as_chunks::<2>().0) {
            match (nibble(hi), nibble(lo)) {
                (Some(hi), Some(lo)) => *slot = (hi << 4) | lo,
                _ => return Err(DigestError(s.to_owned())),
            }
        }
        Ok(Digest(out))
    }

    pub fn to_hex(&self) -> String {
        self.to_string()
    }

    /// The first 8 hex digits (`<sha8>` in content-addressed names, §5 rule 2).
    pub fn sha8(&self) -> String {
        let mut s = self.to_string();
        s.truncate(8);
        s
    }
}

impl fmt::Display for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for b in self.0 {
            write!(f, "{b:02x}")?;
        }
        Ok(())
    }
}

impl fmt::Debug for Digest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Digest({self})")
    }
}

impl FromStr for Digest {
    type Err = DigestError;
    fn from_str(s: &str) -> Result<Digest, DigestError> {
        Digest::parse_hex(s)
    }
}

impl Serialize for Digest {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for Digest {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Digest, D::Error> {
        let s = String::deserialize(d)?;
        Digest::parse_hex(&s).map_err(serde::de::Error::custom)
    }
}

/// The one slug rule, shared by shims (`shims/<slug>-<rt8>.app`), prefix ids (`g-<slug>-<rt8>`),
/// bundle ids (`…wintomac.lib.<slug>`) and exports: ASCII lowercase letters and digits, every other
/// run of characters becomes one `-`, at most 48 characters, never empty.
pub fn slug(title: &str) -> String {
    let mut out = String::with_capacity(title.len().min(48));
    let mut dash = false;
    for c in title.chars() {
        if c.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c.to_ascii_lowercase());
            if out.len() >= 48 {
                break;
            }
        } else {
            dash = true;
        }
    }
    if out.is_empty() {
        out.push_str("game");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn game_ids() {
        assert_eq!(GameId::steam(588430).as_str(), "steam:588430");
        assert_eq!(GameId::steam(588430).steam_appid(), Some(588430));
        let local = GameId::local("0f8fad5b-d9cb-469f-a165-70867728950e").unwrap();
        assert_eq!(local.store(), "local");
        assert_eq!(local.steam_appid(), None);
        assert!("gog:1207658924".parse::<GameId>().is_ok());
        for bad in [
            "",
            "steam",
            "steam:",
            "steam:abc",
            "steam:99999999999",
            "local:../x",
            "Steam:1",
            "x:a/b",
            ":1",
        ] {
            assert!(bad.parse::<GameId>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn artifact_ids() {
        let id: ArtifactId = "runtime/sikarugir-11.0_1".parse().unwrap();
        assert_eq!(id.kind(), ArtifactKind::Runtime);
        assert_eq!(id.name(), "sikarugir-11.0_1");
        assert_eq!(id.kind().dir(), "runtimes");
        for ok in [
            "renderer/dxmt-0.80",
            "component/depotdownloader-3.4.0",
            "imported/d3dmetal-3.0",
            "derived/dxvk-macos-1.10.3-builtin",
        ] {
            assert!(ok.parse::<ArtifactId>().is_ok(), "{ok}");
        }
        for bad in [
            "dxmt-0.80",
            "plugin/x",
            "runtime/",
            "runtime/../x",
            "runtime/A",
            "runtime/a/b",
        ] {
            assert!(bad.parse::<ArtifactId>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn derived_artifact_ids() {
        let dxvk: ArtifactId = "renderer/dxvk-macos-1.10.3-20230507".parse().unwrap();
        let id = derived_artifact_id(&dxvk, BUILTIN_STAMP).unwrap();
        assert_eq!(id.as_str(), "derived/dxvk-macos-1.10.3-20230507-builtin");
        assert_eq!(id.kind(), ArtifactKind::Derived);
        assert_eq!(
            derived_artifact_id(&dxvk, "sik-deps").unwrap().as_str(),
            "derived/dxvk-macos-1.10.3-20230507-sik-deps"
        );
        for bad in ["", "Upper", "a/b", "../x"] {
            assert!(derived_artifact_id(&dxvk, bad).is_none(), "{bad:?}");
        }
    }

    #[test]
    fn prefix_and_template_ids() {
        assert_eq!(
            PrefixId::game("fallout-shelter", "67e29fb3")
                .unwrap()
                .kind(),
            PrefixIdKind::Game
        );
        assert_eq!(
            PrefixId::steam("1a2b3c4d", "67e29fb3").unwrap().kind(),
            PrefixIdKind::Steam
        );
        assert_eq!(
            PrefixId::export("io.github.dsgallups.jmac.game.xonotic")
                .unwrap()
                .kind(),
            PrefixIdKind::Export
        );
        assert_eq!(
            PrefixId::scratch("m1-clone", "67e29fb3").unwrap().kind(),
            PrefixIdKind::Scratch
        );
        for bad in ["", "g-", "pfx", "g-a/b", "..", "g-..", "-g-x"] {
            assert!(bad.parse::<PrefixId>().is_err(), "{bad:?}");
        }
        let t = TemplateId::new("67e29fb3", 2).unwrap();
        assert_eq!(t.to_string(), "tmpl-67e29fb3-r2");
        assert_eq!(t.prefix_id().kind(), PrefixIdKind::Template);
        assert_eq!("tmpl-67e29fb3-r2".parse::<TemplateId>().unwrap(), t);
        for bad in [
            "tmpl-67E29FB3-r2",
            "tmpl-67e29fb-r2",
            "tmpl-67e29fb3-r",
            "tmpl-67e29fb3",
            "x",
        ] {
            assert!(bad.parse::<TemplateId>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn session_ids_are_ulids() {
        assert!("01JBX5ZQ8W3T9V6K2M4N7P0R1S".parse::<SessionId>().is_ok());
        for bad in [
            "01JBX5ZQ8W3T9V6K2M4N7P0R1",
            "01jbx5zq8w3t9v6k2m4n7p0r1s",
            "01JBX5ZQ8W3T9V6K2M4N7P0R1I",
            "81JBX5ZQ8W3T9V6K2M4N7P0R1S",
        ] {
            assert!(bad.parse::<SessionId>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn small_ids() {
        assert_eq!(DllName::new("D3D11").unwrap().as_str(), "d3d11");
        assert!(DllName::new("winedbg.exe").is_ok());
        assert!(DllName::new("d3d11=b").is_err());
        assert!(SteamId::new("76561197960287930").is_ok());
        assert!(SteamId::new("765611979602879301234").is_err());
        // sha256("76561197960287930") starts 9d135e26 (`printf %s … | shasum -a 256`).
        assert_eq!(
            SteamId::new("76561197960287930").unwrap().acct8(),
            "9d135e26"
        );
        assert!(IssueFlag::new("needs-launcher:ea-app").is_ok());
        // "Needs: <redist>" (contract-changes WP-3.5 CCR-3.5-4): the entry's name, slugged.
        assert!(IssueFlag::new("needs-redist:openal-2.0.7").is_ok());
        assert!(IssueFlag::new("needs-redist:OpenAL").is_err());
        assert!(SignatureId::new("Disk_Full").is_err());
        assert!(CatalogRev::new("2026-11-01.1").is_ok());
        for bad in ["2026-11-01", "2026-13-01.1", "2026-11-1.1", "2026-11-01.x"] {
            assert!(CatalogRev::new(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn digests() {
        let hex = "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e";
        let d = Digest::parse_hex(hex).unwrap();
        assert_eq!(d.to_hex(), hex);
        assert_eq!(d.sha8(), "67e29fb3");
        assert!(Digest::parse_hex(&hex.to_uppercase()).is_err());
        assert!(Digest::parse_hex(&hex[1..]).is_err());
        assert!(Digest::parse_hex(&format!("{}g", &hex[1..])).is_err());
    }

    #[test]
    fn slugs() {
        assert_eq!(slug("Fallout Shelter"), "fallout-shelter");
        assert_eq!(
            slug("  S.T.A.L.K.E.R.: Shadow of Chernobyl "),
            "s-t-a-l-k-e-r-shadow-of-chernobyl"
        );
        assert_eq!(slug("ゲーム"), "game");
        assert_eq!(slug(&"a".repeat(100)).len(), 48);
        assert!(PrefixId::game(&slug("Half-Life 2"), "67e29fb3").is_ok());
    }
}
