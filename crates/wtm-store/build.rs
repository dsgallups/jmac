//! Embeds `migrations/NNNN_<domain>.sql` into the binary, in file-name order.
//!
//! Each domain owns its own migration file (MILESTONES "Ownership rules"), so the runner discovers
//! the files instead of listing them: a WP adds `0020_prefix.sql` and nothing else changes. A
//! file whose name is not `NNNN_<snake_case>.sql`, or two files with the same `NNNN`, fail the
//! build.
//!
//! The M4 contracts (B1) reserve four versions, each for one owner's domain: a file with one of
//! them must carry that domain. `0080` is M5's `export` (WP-5.1, MILESTONES "M5"), so like the
//! M4 files it must not reference a `0100`/`0110` table (a fresh root applies it first).

use std::fmt::Write as _;
use std::path::Path;

/// Reserved migration versions and the domain each must carry.
const RESERVED: [(u32, &str); 4] = [
    (60, "learned"),  // WP-4.1
    (70, "protondb"), // WP-4.3
    (80, "export"),   // WP-5.1 (M5)
    (90, "storage"),  // WP-4.10
];

fn main() {
    let dir = Path::new(&std::env::var("CARGO_MANIFEST_DIR").unwrap_or_else(|_| ".".into()))
        .join("migrations");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files = Vec::new();
    let entries = match std::fs::read_dir(&dir) {
        Ok(e) => e,
        Err(e) => panic!("cannot read {}: {e}", dir.display()),
    };
    for entry in entries {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => panic!("cannot read {}: {e}", dir.display()),
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Some(stem) = name.strip_suffix(".sql") else {
            panic!("migrations/{name}: only NNNN_<domain>.sql files belong here");
        };
        let (num, domain) = match stem.split_once('_') {
            Some(x) => x,
            None => panic!("migrations/{name}: expected NNNN_<domain>.sql"),
        };
        if num.len() != 4 || !num.bytes().all(|b| b.is_ascii_digit()) {
            panic!("migrations/{name}: the version must be four digits");
        }
        if domain.is_empty()
            || !domain
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            panic!("migrations/{name}: the domain must be snake_case");
        }
        let version: u32 = match num.parse() {
            Ok(v) => v,
            Err(e) => panic!("migrations/{name}: {e}"),
        };
        if let Some((_, want)) = RESERVED.iter().find(|(v, _)| *v == version)
            && *want != domain
        {
            panic!("migrations/{name}: {num} is reserved for {num}_{want}.sql (M4 contracts B1)")
        }
        println!("cargo:rerun-if-changed={}", entry.path().display());
        files.push((version, stem.to_owned(), entry.path()));
    }
    files.sort();
    for w in files.windows(2) {
        if w[0].0 == w[1].0 {
            panic!("migrations: {} and {} share a version", w[0].1, w[1].1);
        }
    }
    let mut out = String::from(
        "/// Every embedded migration as `(version, name, sql)`, in version order.\n\
         pub(crate) const MIGRATIONS: &[(u32, &str, &str)] = &[\n",
    );
    for (version, name, path) in &files {
        let _ = writeln!(
            out,
            "    ({version}, {name:?}, include_str!({:?})),",
            path.display().to_string()
        );
    }
    out.push_str("];\n");
    let out_dir = std::env::var("OUT_DIR").unwrap_or_else(|_| ".".into());
    if let Err(e) = std::fs::write(Path::new(&out_dir).join("migrations.rs"), out) {
        panic!("cannot write migrations.rs: {e}");
    }
}
