//! A fake `DepotDownloader` 3.4.0 for the fallback downloader's end-to-end tests (M4 contracts G3;
//! kickoff WP-4.6 task 7). Owner: WP-4.6 (Team Steam).
//!
//! A shell script that stands in for the binary `wtm_steam::download::depotdownloader` runs: it
//! takes 3.4.0's arguments (`-app`, `-depot`, `-os`, `-osarch`, `-language`, `-dir`,
//! `-manifest-only`, `-qr`, `-username`, `-remember-password`), prints 3.4.0's lines (the QR
//! block and "Success! Next time you can login with -username …" on a first run, "Logging '<name>'
//! into Steam3..." after, progress lines), leaves the `manifest_<depot>_<gid>.txt` files of a
//! manifest-only pass, and on a download copies its payload and
//! `.DepotDownloader/depot.config` into `-dir`. Markers switch behaviours: [`FakeDepotDownloader::reject`]
//! ("Access token was rejected", exit 1) and [`FakeDepotDownloader::hang`]. [`FakeDepotDownloader::set_build`]
//! replaces the manifests, config and payload, so a test can drive an update.
//!
//! With it a core test drives install, acf, owner record and update, the `--downloader steamroom`
//! `Conflict`, verify, uninstall and the sign-out that deletes `dd-home`, with no network and no
//! Valve account. The manifest text ([`manifest_text`]) is 3.4.0's layout; `depot.config` is
//! protobuf the test builds with `wtm_steam::download::write_depot_config` (this crate does not
//! depend on `wtm-steam`).

use std::path::{Path, PathBuf};

/// One build of the fake depot: what a manifest-only pass and a download leave.
#[derive(Debug, Clone)]
pub struct FakeDdBuild {
    pub depot: u32,
    /// The manifest gid (DepotDownloader prints it as a decimal u64).
    pub gid: u64,
    /// The files (relative path with `/`, contents).
    pub files: Vec<(String, Vec<u8>)>,
    /// `.DepotDownloader/depot.config` (protobuf, `write_depot_config`).
    pub depot_config: Vec<u8>,
}

/// `manifest_<depot>_<gid>.txt` as DepotDownloader 3.4.0 writes it (CRLF, a fixed date, one row
/// per file and per parent folder, `\` separators).
pub fn manifest_text(b: &FakeDdBuild) -> String {
    let mut rows: Vec<String> = Vec::new();
    let mut dirs: Vec<String> = Vec::new();
    for (path, _) in &b.files {
        let parts: Vec<&str> = path.split('/').collect();
        for i in 1..parts.len() {
            let d = parts[..i].join("\\");
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    let total: usize = b.files.iter().map(|(_, c)| c.len()).sum();
    for d in &dirs {
        rows.push(format!(
            "{:>14} {:>6} {} {:>5} {d}",
            0,
            0,
            "0".repeat(40),
            40
        ));
    }
    for (path, content) in &b.files {
        rows.push(format!(
            "{:>14} {:>6} {} {:>5} {}",
            content.len(),
            1,
            "a".repeat(40),
            0,
            path.replace('/', "\\")
        ));
    }
    let mut t = format!(
        "Content Manifest for Depot {} \r\n\r\nManifest ID / date     : {} / 09/15/2026 10:00:00 \r\nTotal number of files  : {} \r\nTotal number of chunks : {} \r\nTotal bytes on disk    : {total} \r\nTotal bytes compressed : {total} \r\n\r\n\r\n          Size Chunks File SHA                                 Flags Name\r\n",
        b.depot,
        b.gid,
        b.files.len(),
        b.files.len()
    );
    for r in rows {
        t.push_str(&r);
        t.push_str("\r\n");
    }
    t
}

/// The fake binary and its fixture folder (removed on drop).
#[derive(Debug)]
pub struct FakeDepotDownloader {
    dir: tempfile::TempDir,
}

impl FakeDepotDownloader {
    /// A fake whose depot is `build`. The account name it "remembers" is `fakeuser`.
    pub fn new(build: &FakeDdBuild) -> std::io::Result<FakeDepotDownloader> {
        let dir = tempfile::tempdir()?;
        let fx = dir.path().join("fixture");
        std::fs::create_dir_all(&fx)?;
        let f = FakeDepotDownloader { dir };
        f.set_build(build)?;
        let script = format!(
            r#"#!/bin/sh
F='{fx}'
echo "$@" >> "$F/argv.log"
dir=""; mo=0; qr=0; user=""
while [ $# -gt 0 ]; do
  case "$1" in
    -dir) dir="$2"; shift;;
    -manifest-only) mo=1;;
    -qr) qr=1;;
    -username) user="$2"; shift;;
  esac
  shift
done
if [ -f "$F/reject" ]; then echo "Access token was rejected (AccessDenied)."; exit 1; fi
if [ $qr = 1 ]; then
  echo "Use the Steam Mobile App to sign in with this QR code:"
  echo "██████  ██"
  echo "Success! Next time you can login with -username fakeuser -remember-password instead of -qr."
fi
if [ -n "$user" ]; then echo "Logging '$user' into Steam3..."; fi
mkdir -p "$dir"
if [ $mo = 1 ]; then cp "$F"/build/manifest_*.txt "$dir/"; exit 0; fi
if [ -f "$F/hang" ]; then exec sleep 30; fi
echo " 50.00% payload"
cp -R "$F/build/payload/." "$dir/"
mkdir -p "$dir/.DepotDownloader"
cp "$F/build/depot.config" "$dir/.DepotDownloader/depot.config"
echo "100.00% payload"
exit 0
"#,
            fx = fx.display()
        );
        let exe = f.exe();
        std::fs::write(&exe, script)?;
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o755))?;
        Ok(f)
    }

    /// Replaces the depot's build (an update: new gid, files and config).
    pub fn set_build(&self, b: &FakeDdBuild) -> std::io::Result<()> {
        let build = self.fixture().join("build");
        if build.exists() {
            std::fs::remove_dir_all(&build)?;
        }
        let payload = build.join("payload");
        std::fs::create_dir_all(&payload)?;
        for (path, content) in &b.files {
            let p = payload.join(path);
            if let Some(parent) = p.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(p, content)?;
        }
        std::fs::write(
            build.join(format!("manifest_{}_{}.txt", b.depot, b.gid)),
            manifest_text(b),
        )?;
        std::fs::write(build.join("depot.config"), &b.depot_config)
    }

    /// The fake binary.
    pub fn exe(&self) -> PathBuf {
        self.dir.path().join("DepotDownloader")
    }

    /// Its fixture folder (`argv.log`, the markers, the build).
    pub fn fixture(&self) -> PathBuf {
        self.dir.path().join("fixture")
    }

    /// Every run's arguments, one line each.
    pub fn runs(&self) -> Vec<String> {
        std::fs::read_to_string(self.fixture().join("argv.log"))
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect()
    }

    /// From now on, every run answers "Access token was rejected" and exits 1.
    pub fn reject(&self) -> std::io::Result<()> {
        std::fs::write(self.fixture().join("reject"), b"")
    }

    /// From now on, a download sleeps for 30 s (a deadline or a cancel ends it).
    pub fn hang(&self) -> std::io::Result<()> {
        std::fs::write(self.fixture().join("hang"), b"")
    }

    /// The fixture folder of a dir this fake uses (for a test's own assertions).
    pub fn path(&self) -> &Path {
        self.dir.path()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn build() -> FakeDdBuild {
        FakeDdBuild {
            depot: 588_431,
            gid: 7_604_377_918_839_582_995,
            files: vec![
                ("Game.exe".into(), b"MZ fake".to_vec()),
                ("bin/steam_api64.dll".into(), b"api".to_vec()),
            ],
            depot_config: b"cfg".to_vec(),
        }
    }

    #[test]
    fn fake_dd_manifest_text_has_3_4_0s_header_and_rows() {
        let t = manifest_text(&build());
        assert!(t.starts_with("Content Manifest for Depot 588431 \r\n"));
        assert!(t.contains("Manifest ID / date     : 7604377918839582995 / "));
        assert!(t.contains("Total bytes on disk    : 10 \r\n"));
        assert!(t.contains("    40 bin\r\n"), "{t}");
        assert!(t.contains("     0 bin\\steam_api64.dll\r\n"), "{t}");
    }

    #[test]
    fn fake_dd_runs_like_3_4_0() {
        let f = FakeDepotDownloader::new(&build()).unwrap();
        let out = tempfile::tempdir().unwrap();
        let dest = out.path().join("common/Game");
        let run = |args: &[&str]| {
            std::process::Command::new(f.exe())
                .args(args)
                .output()
                .unwrap()
        };
        let d = dest.to_str().unwrap();
        let o = run(&["-app", "1", "-dir", d, "-manifest-only", "-qr"]);
        assert!(o.status.success());
        let text = String::from_utf8_lossy(&o.stdout);
        assert!(text.contains("QR code") && text.contains("-username fakeuser"));
        assert!(
            dest.join("manifest_588431_7604377918839582995.txt")
                .is_file()
        );
        let o = run(&["-app", "1", "-dir", d, "-username", "fakeuser"]);
        assert!(o.status.success());
        assert!(dest.join("bin/steam_api64.dll").is_file());
        assert_eq!(
            std::fs::read(dest.join(".DepotDownloader/depot.config")).unwrap(),
            b"cfg"
        );
        assert_eq!(f.runs().len(), 2);
        f.reject().unwrap();
        let o = run(&["-app", "1", "-dir", d]);
        assert!(!o.status.success());
        assert!(String::from_utf8_lossy(&o.stdout).contains("Access token was rejected"));
    }
}
