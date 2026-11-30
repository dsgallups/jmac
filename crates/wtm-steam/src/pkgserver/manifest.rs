//! Valve's `steam_client_win64` manifest: a text KeyValues file that names every client package
//! with its `sha2` (and, for most, a smaller `zipvz` variant with `sha2vz`). wintomac serves it
//! byte for byte from `catalog/steam-client/<build>/` (ARCHITECTURE §12.2 step 9).
//!
//! The parser is the reference `tools/m0r/steam-pin/pkgserver.py` in Rust: duplicate keys keep
//! the first value, `//` starts a comment, quoted strings take `\n \t \\ \"` escapes. A package is
//! any block that has both `file` and `sha2`, at any depth below the block that carries
//! `version` (`steam_win64` has nested realm packages, `steam_win64/steamrow`).

use std::collections::BTreeMap;
use std::fmt;
use wtm_model::Digest;

/// The request path the bootstrapper fetches the manifest from (`/steam_client_win64`).
pub const MANIFEST_NAME: &str = "steam_client_win64";

/// A manifest that cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("manifest syntax: {0}")]
    Syntax(String),
    #[error("manifest has no block with a version")]
    NoVersion,
    #[error("manifest version {0:?} is not a build number")]
    BadVersion(String),
    #[error("manifest names no package")]
    NoPackages,
    #[error("package {package}: {why}")]
    BadPackage { package: String, why: String },
}

/// One downloadable form of a package (`file` with `sha2`, or `zipvz` with `sha2vz`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Variant {
    /// The request name (`bins_win64.zip.vz.<sha1>_<size>`).
    pub name: String,
    pub sha256: Digest,
    /// `true` for the `zipvz` form.
    pub vz: bool,
}

/// One package block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// Its block path below the version block (`bins_win64`, `steam_win64/steamrow`).
    pub path: String,
    /// `file` first, then `zipvz` when present.
    pub variants: Vec<Variant>,
}

impl Package {
    /// The variant to download: `zipvz` when there is one (smaller, and what the bootstrapper
    /// asks for), else `file`.
    pub fn preferred(&self) -> &Variant {
        self.variants
            .iter()
            .find(|v| v.vz)
            .unwrap_or(&self.variants[0])
    }
}

/// A parsed manifest.
#[derive(Clone, PartialEq, Eq)]
pub struct ClientManifest {
    /// The client build (`"version" "1791918634"`).
    pub version: u32,
    /// The OS block name (`win64`).
    pub os: String,
    pub packages: Vec<Package>,
    bytes: Vec<u8>,
    sha256: Digest,
}

impl fmt::Debug for ClientManifest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientManifest")
            .field("version", &self.version)
            .field("os", &self.os)
            .field("packages", &self.packages.len())
            .field("sha256", &self.sha256.to_hex())
            .finish()
    }
}

/// Request names may hold only these characters (they become file names in the cache).
pub fn safe_name(name: &str) -> bool {
    let b = name.as_bytes();
    !b.is_empty()
        && b[0].is_ascii_alphanumeric()
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'-'))
}

impl ClientManifest {
    /// Parses Valve's text. The bytes are kept: the server sends them unchanged.
    pub fn parse(text: &str) -> Result<ClientManifest, ManifestError> {
        let root = parse_kv(text)?;
        let (os, block) = root
            .entries
            .iter()
            .find_map(|(k, v)| match v {
                Value::Block(b) if matches!(b.get("version"), Some(Value::Str(_))) => {
                    Some((k.clone(), b))
                }
                _ => None,
            })
            .ok_or(ManifestError::NoVersion)?;
        let Some(Value::Str(version)) = block.get("version") else {
            return Err(ManifestError::NoVersion);
        };
        let version = version
            .parse::<u32>()
            .map_err(|_| ManifestError::BadVersion(version.clone()))?;
        let mut packages = Vec::new();
        for (k, v) in &block.entries {
            if let Value::Block(b) = v {
                walk(b, k.clone(), &mut packages)?;
            }
        }
        if packages.is_empty() {
            return Err(ManifestError::NoPackages);
        }
        Ok(ClientManifest {
            version,
            os,
            packages,
            sha256: sha256_bytes(text.as_bytes()),
            bytes: text.as_bytes().to_vec(),
        })
    }

    /// The manifest's bytes, exactly as given.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// The sha256 of [`ClientManifest::bytes`].
    pub fn sha256(&self) -> Digest {
        self.sha256
    }

    /// Every distinct variant digest, with the first request name that carries it.
    pub fn digests(&self) -> BTreeMap<Digest, &str> {
        let mut out = BTreeMap::new();
        for p in &self.packages {
            for v in &p.variants {
                out.entry(v.sha256).or_insert(v.name.as_str());
            }
        }
        out
    }
}

/// sha256 of a byte slice.
pub fn sha256_bytes(b: &[u8]) -> Digest {
    use sha2::Digest as _;
    let mut h = sha2::Sha256::new();
    h.update(b);
    Digest(h.finalize().into())
}

fn walk(block: &Block, path: String, out: &mut Vec<Package>) -> Result<(), ManifestError> {
    if let (Some(Value::Str(file)), Some(Value::Str(sha2))) = (block.get("file"), block.get("sha2"))
    {
        let mut variants = vec![variant(&path, file, sha2, false)?];
        if let (Some(Value::Str(vz)), Some(Value::Str(sha2vz))) =
            (block.get("zipvz"), block.get("sha2vz"))
        {
            variants.push(variant(&path, vz, sha2vz, true)?);
        }
        out.push(Package {
            path: path.clone(),
            variants,
        });
    }
    for (k, v) in &block.entries {
        if let Value::Block(b) = v {
            walk(b, format!("{path}/{k}"), out)?;
        }
    }
    Ok(())
}

fn variant(package: &str, name: &str, sha: &str, vz: bool) -> Result<Variant, ManifestError> {
    if !safe_name(name) {
        return Err(ManifestError::BadPackage {
            package: package.to_owned(),
            why: format!("unsafe file name {name:?}"),
        });
    }
    let sha256 =
        Digest::parse_hex(&sha.to_ascii_lowercase()).map_err(|e| ManifestError::BadPackage {
            package: package.to_owned(),
            why: e.to_string(),
        })?;
    Ok(Variant {
        name: name.to_owned(),
        sha256,
        vz,
    })
}

// ---------------------------------------------------------------------------------------------
// text KeyValues

#[derive(Debug, Clone, PartialEq, Eq)]
enum Value {
    Str(String),
    Block(Block),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Block {
    entries: Vec<(String, Value)>,
}

impl Block {
    /// The first value of `key` (duplicate keys keep the first, as Valve's reader does).
    fn get(&self, key: &str) -> Option<&Value> {
        self.entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Tok {
    Open,
    Close,
    Str(String),
}

fn tokens(text: &str) -> Result<Vec<Tok>, ManifestError> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'/' if b.get(i + 1) == Some(&b'/') => {
                while i < b.len() && b[i] != b'\n' {
                    i += 1;
                }
            }
            b'{' => {
                out.push(Tok::Open);
                i += 1;
            }
            b'}' => {
                out.push(Tok::Close);
                i += 1;
            }
            b'"' => {
                i += 1;
                let mut s = Vec::new();
                loop {
                    let Some(&c) = b.get(i) else {
                        return Err(ManifestError::Syntax("unterminated string".into()));
                    };
                    match c {
                        b'\\' if i + 1 < b.len() => {
                            match b[i + 1] {
                                b'n' => s.push(b'\n'),
                                b't' => s.push(b'\t'),
                                b'\\' => s.push(b'\\'),
                                b'"' => s.push(b'"'),
                                other => {
                                    s.push(b'\\');
                                    s.push(other);
                                }
                            }
                            i += 2;
                        }
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => {
                            s.push(c);
                            i += 1;
                        }
                    }
                }
                out.push(Tok::Str(String::from_utf8_lossy(&s).into_owned()));
            }
            _ => {
                let start = i;
                while i < b.len()
                    && !matches!(b[i], b' ' | b'\t' | b'\r' | b'\n' | b'{' | b'}' | b'"')
                {
                    i += 1;
                }
                out.push(Tok::Str(String::from_utf8_lossy(&b[start..i]).into_owned()));
            }
        }
    }
    Ok(out)
}

fn parse_kv(text: &str) -> Result<Block, ManifestError> {
    let mut stack: Vec<(String, Block)> = vec![(String::new(), Block::default())];
    let mut key: Option<String> = None;
    for t in tokens(text)? {
        match t {
            Tok::Str(s) => match key.take() {
                None => key = Some(s),
                Some(k) => {
                    if let Some((_, top)) = stack.last_mut() {
                        top.entries.push((k, Value::Str(s)));
                    }
                }
            },
            Tok::Open => {
                let k = key
                    .take()
                    .ok_or_else(|| ManifestError::Syntax("'{' without a key".into()))?;
                stack.push((k, Block::default()));
            }
            Tok::Close => {
                if let Some(k) = key {
                    return Err(ManifestError::Syntax(format!(
                        "key {k:?} without a value before '}}'"
                    )));
                }
                if stack.len() == 1 {
                    return Err(ManifestError::Syntax("unbalanced '}'".into()));
                }
                let Some((k, b)) = stack.pop() else {
                    return Err(ManifestError::Syntax("unbalanced '}'".into()));
                };
                if let Some((_, top)) = stack.last_mut() {
                    top.entries.push((k, Value::Block(b)));
                }
            }
        }
    }
    if key.is_some() || stack.len() != 1 {
        return Err(ManifestError::Syntax("unexpected end of input".into()));
    }
    stack
        .pop()
        .map(|(_, b)| b)
        .ok_or_else(|| ManifestError::Syntax("empty".into()))
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) const PIN: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../catalog/steam-client/1791918634/steam_client_win64.manifest"
    ));
    const LIVE: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../catalog/steam-client/1792618285/steam_client_win64.manifest"
    ));

    #[test]
    fn pkgserver_manifest_reads_the_pinned_builds() {
        let m = ClientManifest::parse(PIN).unwrap();
        assert_eq!(m.version, 1_791_918_634);
        assert_eq!(m.os, "win64");
        // 20 package blocks (WP-0R.4), steam_win64 with two nested realm packages.
        assert_eq!(m.packages.len(), 20, "{:?}", m.packages);
        assert!(m.packages.iter().any(|p| p.path == "steam_win64/steamrow"));
        assert_eq!(
            m.sha256().to_hex(),
            "af872daa428cdabfdd4e4299466908f9df64dca02d272013ceda9007c82a7fe3"
        );
        assert_eq!(m.bytes(), PIN.as_bytes());
        let live = ClientManifest::parse(LIVE).unwrap();
        assert_eq!(live.version, 1_792_618_285);
        assert_eq!(
            live.sha256().to_hex(),
            "0b12d3072042b2f2aa7b5bc0677c686210465438de981340bb46ac717b1caab8"
        );
    }

    #[test]
    fn pkgserver_manifest_prefers_zipvz_and_keeps_file_only_packages() {
        let m = ClientManifest::parse(PIN).unwrap();
        let cef = m
            .packages
            .iter()
            .find(|p| p.path == "bins_cef_win64")
            .unwrap();
        assert!(cef.preferred().vz);
        assert!(cef.preferred().name.starts_with("bins_cef_win64.zip.vz."));
        let hw = m
            .packages
            .iter()
            .find(|p| p.path == "bins_hardware_win64")
            .unwrap();
        assert_eq!(hw.variants.len(), 1);
        assert!(!hw.preferred().vz);
        // steam_win64's zipvz is the same bytes as the realm package's: one digest, two names.
        let d = m.digests();
        let row = m
            .packages
            .iter()
            .find(|p| p.path == "steam_win64/steamrow")
            .unwrap();
        let top = m.packages.iter().find(|p| p.path == "steam_win64").unwrap();
        assert_eq!(row.preferred().sha256, top.preferred().sha256);
        assert_ne!(row.preferred().name, top.preferred().name);
        assert!(d.len() < m.packages.iter().map(|p| p.variants.len()).sum());
    }

    #[test]
    fn pkgserver_manifest_refuses_bad_input() {
        assert_eq!(
            ClientManifest::parse("\"a\" { \"b\" \"c\" }").unwrap_err(),
            ManifestError::NoVersion
        );
        assert!(matches!(
            ClientManifest::parse("\"w\" { \"version\" \"x1\" }"),
            Err(ManifestError::BadVersion(_))
        ));
        assert_eq!(
            ClientManifest::parse("\"w\" { \"version\" \"1\" }").unwrap_err(),
            ManifestError::NoPackages
        );
        assert!(matches!(
            ClientManifest::parse("\"w\" { \"version\" \"1\" "),
            Err(ManifestError::Syntax(_))
        ));
        assert!(matches!(
            ClientManifest::parse("}"),
            Err(ManifestError::Syntax(_))
        ));
        let traversal = "\"w\" { \"version\" \"1\" \"p\" { \"file\" \"../x\" \"sha2\" \"00\" } }";
        assert!(matches!(
            ClientManifest::parse(traversal),
            Err(ManifestError::BadPackage { .. })
        ));
        let short = "\"w\" { \"version\" \"1\" \"p\" { \"file\" \"x.zip\" \"sha2\" \"00\" } }";
        assert!(matches!(
            ClientManifest::parse(short),
            Err(ManifestError::BadPackage { .. })
        ));
    }

    #[test]
    fn pkgserver_manifest_tokenizer_handles_comments_escapes_and_bare_words() {
        let text = "// header\n\"w\"\n{\n \"version\" 7 // trailing\n \"p\" { file \"a\\\"b.zip\" \
                    \"sha2\" \"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\" }\n \
                    \"version\" \"9\"\n}\n";
        // `a"b.zip` is not a safe name, so the escape is parsed and then refused.
        assert!(matches!(
            ClientManifest::parse(text),
            Err(ManifestError::BadPackage { .. })
        ));
        let ok = text.replace("a\\\"b.zip", "ab.zip");
        let m = ClientManifest::parse(&ok).unwrap();
        assert_eq!(m.version, 7, "duplicate keys keep the first value");
        assert_eq!(m.packages[0].variants[0].name, "ab.zip");
        assert_eq!(m.packages[0].variants[0].sha256, Digest([0xaa; 32]));
    }

    #[test]
    fn safe_names() {
        assert!(safe_name("bins_win64.zip.vz.62fe_354"));
        for bad in ["", ".hidden", "a/b", "../x", "a b", "a\\b", "-x"] {
            assert!(!safe_name(bad), "{bad}");
        }
    }
}
