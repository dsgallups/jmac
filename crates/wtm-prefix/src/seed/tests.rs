use super::*;
use wtm_model::{RelPath, UnixPath};

/// The shape of cnc-ddraw 7.1's `ddraw.ini` (CRLF, comments, `[ddraw]`, then per-game sections
/// that set the same keys).
const TEMPLATE: &[u8] = b"; cnc-ddraw - https://github.com/FunkyFr3sh/cnc-ddraw\r\n\
\r\n\
[ddraw]\r\n\
; Stretch to fullscreen; with 'windowed=true' that is borderless\r\n\
fullscreen=false\r\n\
\r\n\
; Run in windowed mode\r\n\
windowed=false\r\n\
\r\n\
; Maintain aspect ratio\r\n\
maintas=false\r\n\
renderer=auto\r\n\
\r\n\
; Some game\r\n\
[Barney]\r\n\
maintas=false\r\n\
windowed=false\r\n";

fn borderless() -> BTreeMap<String, String> {
    ["windowed", "fullscreen", "maintas"]
        .into_iter()
        .map(|k| (k.to_owned(), "true".to_owned()))
        .collect()
}

fn set(pairs: &[(&str, &str)]) -> BTreeMap<String, String> {
    pairs
        .iter()
        .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
        .collect()
}

#[test]
fn render_sets_the_keys_of_the_first_section_only() {
    let out = render(TEMPLATE, "ddraw", &borderless());
    let want = String::from_utf8(TEMPLATE.to_vec())
        .unwrap()
        .replacen("fullscreen=false", "fullscreen=true", 1)
        .replacen("windowed=false", "windowed=true", 1)
        .replacen("maintas=false", "maintas=true", 1);
    assert_eq!(String::from_utf8(out.clone()).unwrap(), want);
    // The per-game section keeps its own values; nothing else moved.
    assert!(want.ends_with("[Barney]\r\nmaintas=false\r\nwindowed=false\r\n"));
    assert_eq!(out.len(), TEMPLATE.len() - 3, "three `false` became `true`");
    // Idempotent.
    assert_eq!(render(&out, "ddraw", &borderless()), out);
}

#[test]
fn render_keeps_spelling_comments_and_later_sections() {
    let t = b"[DDraw]\n  Windowed = false\n;windowed=false\n# windowed=false\nwidth=0\n\
[ddraw]\nwindowed=false\n";
    let out = render(t, "ddraw", &set(&[("windowed", "true")]));
    assert_eq!(
        String::from_utf8(out).unwrap(),
        "[DDraw]\n  Windowed =true\n;windowed=false\n# windowed=false\nwidth=0\n\
[ddraw]\nwindowed=false\n",
        "the first section by any case; comments and a second section of that name stay"
    );
}

#[test]
fn render_adds_missing_keys_and_sections() {
    let s = set(&[("maintas", "true"), ("windowed", "true")]);
    assert_eq!(
        render(b"[ddraw]\nwidth=0\nwindowed=false\n", "ddraw", &s),
        b"[ddraw]\nmaintas=true\nwidth=0\nwindowed=true\n".to_vec(),
        "a key the section lacks goes right after its header"
    );
    assert_eq!(
        render(b"; nothing\r\n", "ddraw", &s),
        b"; nothing\r\n[ddraw]\r\nmaintas=true\r\nwindowed=true\r\n".to_vec(),
        "a missing section is appended, in the template's line ending"
    );
    assert_eq!(
        render(b"[ddraw]", "ddraw", &s),
        b"[ddraw]\nmaintas=true\nwindowed=true\n".to_vec()
    );
    assert_eq!(
        render(b"x=1", "ddraw", &s),
        b"x=1\n[ddraw]\nmaintas=true\nwindowed=true\n".to_vec()
    );
    assert_eq!(
        render(b"", "ddraw", &s),
        b"[ddraw]\nmaintas=true\nwindowed=true\n".to_vec()
    );
}

struct World {
    d: tempfile::TempDir,
    pfx: std::path::PathBuf,
}

impl World {
    fn new() -> World {
        let d = tempfile::tempdir().unwrap();
        let pfx = d.path().join("pfx");
        std::fs::create_dir_all(pfx.join("drive_c/windows/syswow64")).unwrap();
        std::fs::create_dir_all(d.path().join("store/v1")).unwrap();
        std::fs::create_dir_all(d.path().join("store/v2")).unwrap();
        std::fs::write(d.path().join("store/v1/ddraw.ini"), TEMPLATE).unwrap();
        std::fs::write(d.path().join("store/v2/ddraw.ini"), TEMPLATE).unwrap();
        World { d, pfx }
    }

    fn seed(&self, store: &str, set: BTreeMap<String, String>) -> SeedFile {
        SeedFile {
            path: RelPath::new("drive_c/windows/syswow64/ddraw.ini").unwrap(),
            template: UnixPath::new(self.d.path().join(store).join("ddraw.ini")).unwrap(),
            section: "ddraw".into(),
            set,
        }
    }

    fn dest(&self) -> std::path::PathBuf {
        self.pfx.join("drive_c/windows/syswow64/ddraw.ini")
    }

    fn read(&self) -> Vec<u8> {
        std::fs::read(self.dest()).unwrap()
    }

    fn rel(&self) -> RelPath {
        RelPath::new("drive_c/windows/syswow64/ddraw.ini").unwrap()
    }

    /// The user sets `fullscreen`, `windowed` and `maintas` back to `false` in the product's
    /// borderless file: cnc-ddraw's stock values, which is the template byte for byte.
    fn set_stock_values_by_hand(&self) {
        let reverted = String::from_utf8(self.read())
            .unwrap()
            .replacen("\nfullscreen=true\r", "\nfullscreen=false\r", 1)
            .replacen("\nwindowed=true\r", "\nwindowed=false\r", 1)
            .replacen("\nmaintas=true\r", "\nmaintas=false\r", 1);
        assert_eq!(reverted.as_bytes(), TEMPLATE);
        std::fs::write(self.dest(), &reverted).unwrap();
    }
}

fn digest(bytes: &[u8]) -> Digest {
    sha256(bytes)
}

#[test]
fn ensure_writes_an_absent_file_once() {
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let mut rec = Record::default();
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Wrote);
    let want = render(TEMPLATE, "ddraw", &borderless());
    assert_eq!(w.read(), want);
    assert_eq!(rec.last_written(&w.rel()), Some(&digest(&want)), "recorded");
    let modified = std::fs::metadata(w.dest()).unwrap().modified().unwrap();
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Current);
    assert_eq!(
        std::fs::metadata(w.dest()).unwrap().modified().unwrap(),
        modified,
        "an up-to-date file is not rewritten"
    );
    assert!(
        !w.pfx
            .join("drive_c/windows/syswow64/ddraw.ini.tmp")
            .exists(),
        "no temp file left"
    );
}

#[test]
fn ensure_replaces_the_programs_own_default() {
    // cnc-ddraw writes its template when a load finds no ini (a prefix that ran it before the
    // seed existed): still the product's to replace, as nothing of the product's is recorded.
    let w = World::new();
    std::fs::write(w.dest(), TEMPLATE).unwrap();
    let s = w.seed("store/v1", borderless());
    let mut rec = Record::default();
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Wrote);
    assert_eq!(w.read(), render(TEMPLATE, "ddraw", &borderless()));
}

#[test]
fn ensure_keeps_the_stock_values_the_user_set_back_once_the_product_wrote_the_file() {
    // Setting `fullscreen`, `windowed` and `maintas` back to `false` (cnc-ddraw's exclusive
    // fullscreen) gives the template byte for byte; once the product wrote the file, that is the
    // user's choice, not cnc-ddraw's own default.
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let mut rec = Record::default();
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Wrote);
    w.set_stock_values_by_hand();
    assert_eq!(ensure(&w.pfx, &s, &[&s], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), TEMPLATE);
    // So it is when the applied op is the one a new artifact version replaces.
    let v2 = w.seed("store/v2", borderless());
    assert_eq!(ensure(&w.pfx, &v2, &[&s], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), TEMPLATE);
    // And with no record (a prefix seeded before it existed), an applied seed of the path says
    // the product wrote the file.
    let mut none = Record::default();
    assert_eq!(ensure(&w.pfx, &s, &[&s], &mut none).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), TEMPLATE);
    // An applied seed of another path says nothing about this file: with no record of it, the
    // template is cnc-ddraw's own default.
    let elsewhere = SeedFile {
        path: RelPath::new("drive_c/windows/system32/ddraw.ini").unwrap(),
        ..s.clone()
    };
    let mut none = Record::default();
    assert_eq!(
        ensure(&w.pfx, &s, &[&elsewhere], &mut none).unwrap(),
        Seeded::Wrote
    );
    assert_eq!(w.read(), render(TEMPLATE, "ddraw", &borderless()));
}

/// The gap of "M4: Core, cnc-ddraw borderless default" §7: the seed is dropped (the renderer
/// changed away) and comes back, so no seed of the path is applied any more; the record still
/// says what the product wrote.
#[test]
fn ensure_keeps_the_stock_values_after_the_seed_was_dropped_and_re_added() {
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let mut rec = Record::default();
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Wrote);
    w.set_stock_values_by_hand();
    // Dropped: the user's file stays, and so does the record's entry.
    assert!(!undo(&w.pfx, &s, &rec).unwrap());
    assert_eq!(w.read(), TEMPLATE);
    let written = digest(&render(TEMPLATE, "ddraw", &borderless()));
    assert_eq!(rec.last_written(&w.rel()), Some(&written));
    // Re-added, with nothing of the path applied.
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), TEMPLATE, "the user's stock values are kept");
    assert_eq!(rec.last_written(&w.rel()), Some(&written), "unchanged");
}

#[test]
fn ensure_rewrites_only_what_the_product_last_wrote() {
    let w = World::new();
    let old = w.seed("store/v1", set(&[("windowed", "true")]));
    let mut rec = Record::default();
    assert_eq!(ensure(&w.pfx, &old, &[], &mut rec).unwrap(), Seeded::Wrote);
    // A new artifact version with new keys, after a drop that left the file (nothing applied):
    // the file is what the product last wrote, so it is rewritten.
    let new = w.seed("store/v2", borderless());
    assert_eq!(ensure(&w.pfx, &new, &[], &mut rec).unwrap(), Seeded::Wrote);
    let want = render(TEMPLATE, "ddraw", &borderless());
    assert_eq!(w.read(), want);
    assert_eq!(rec.last_written(&w.rel()), Some(&digest(&want)));
    // The old rendering is no longer the product's once it wrote another: put back by hand, it
    // is the user's.
    std::fs::write(w.dest(), render(TEMPLATE, "ddraw", &old.set)).unwrap();
    assert_eq!(
        ensure(&w.pfx, &new, &[&old], &mut rec).unwrap(),
        Seeded::Kept
    );
    assert_eq!(w.read(), render(TEMPLATE, "ddraw", &old.set));
}

#[test]
fn with_no_record_an_earlier_rendering_is_the_products_only_through_its_applied_op() {
    // A prefix seeded before the record existed: what the product wrote is known only from the
    // applied ops (`Record::adopt`).
    let w = World::new();
    let old = w.seed("store/v1", set(&[("windowed", "true")]));
    std::fs::write(w.dest(), render(TEMPLATE, "ddraw", &old.set)).unwrap();
    let new = w.seed("store/v2", borderless());
    assert_eq!(
        ensure(&w.pfx, &new, &[], &mut Record::default()).unwrap(),
        Seeded::Kept,
        "without the op it replaces, the old rendering is not known to be the product's"
    );
    let elsewhere = SeedFile {
        path: RelPath::new("drive_c/windows/system32/ddraw.ini").unwrap(),
        ..old.clone()
    };
    assert_eq!(
        ensure(&w.pfx, &new, &[&elsewhere], &mut Record::default()).unwrap(),
        Seeded::Kept,
        "an applied op of another path says nothing about this file"
    );
    let mut rec = Record::default();
    assert_eq!(
        ensure(&w.pfx, &new, &[&old], &mut rec).unwrap(),
        Seeded::Wrote
    );
    assert_eq!(w.read(), render(TEMPLATE, "ddraw", &borderless()));
    assert_eq!(
        rec.last_written(&w.rel()),
        Some(&digest(&render(TEMPLATE, "ddraw", &borderless())))
    );
}

#[test]
fn adopt_takes_the_applied_renderings_where_the_record_has_none() {
    let w = World::new();
    let old = w.seed("store/v1", set(&[("windowed", "true")]));
    let new = w.seed("store/v2", borderless());
    let elsewhere = SeedFile {
        path: RelPath::new("drive_c/windows/system32/ddraw.ini").unwrap(),
        ..old.clone()
    };
    let mut rec = Record::default();
    assert!(rec.adopt(&[&old, &new, &elsewhere]));
    // Of two of one path, the last (what the build before the record wrote last).
    assert_eq!(
        rec.last_written(&w.rel()),
        Some(&digest(&render(TEMPLATE, "ddraw", &borderless())))
    );
    assert_eq!(
        rec.last_written(&elsewhere.path),
        Some(&digest(&render(TEMPLATE, "ddraw", &old.set)))
    );
    // An entry the record has is never replaced.
    let mut rec = Record::default();
    rec.wrote(&w.rel(), b"what the product wrote");
    assert!(!rec.adopt(&[&new]));
    assert_eq!(
        rec.last_written(&w.rel()),
        Some(&digest(b"what the product wrote"))
    );
    // One whose template is gone is skipped.
    let gone = w.seed("store/gone", borderless());
    let mut rec = Record::default();
    assert!(!rec.adopt(&[&gone]));
    assert_eq!(rec, Record::default());
}

/// Review of 9cc52bb, finding 2: a prefix seeded before the record (`5dc85d3`) whose applied
/// seed's template has left the store, so `adopt` cannot say what the product wrote: the stock
/// values the user set back by hand are still the user's when a new version is desired.
#[test]
fn ensure_keeps_the_stock_values_when_the_applied_seed_cannot_be_adopted() {
    let w = World::new();
    let old = w.seed("store/v1", borderless());
    std::fs::write(w.dest(), TEMPLATE).unwrap();
    std::fs::remove_file(w.d.path().join("store/v1/ddraw.ini")).unwrap();
    let new = w.seed("store/v2", borderless());
    let mut rec = Record::default();
    assert_eq!(
        ensure(&w.pfx, &new, &[&old], &mut rec).unwrap(),
        Seeded::Kept
    );
    assert_eq!(w.read(), TEMPLATE, "the user's stock values are kept");
    assert_eq!(rec, Record::default(), "nothing adopted, nothing written");
}

/// Review of 9cc52bb, finding 1: a crash between the file's write and the record's leaves the
/// record of an earlier rendering; the next check finds the file current and records it, so a
/// later drop still knows the file is the product's.
#[test]
fn ensure_records_a_file_it_finds_current_so_a_stale_record_is_made_right() {
    let w = World::new();
    let v1 = w.seed("store/v1", set(&[("windowed", "true")]));
    let v2 = w.seed("store/v2", borderless());
    let mut rec = Record::default();
    assert_eq!(ensure(&w.pfx, &v1, &[], &mut rec).unwrap(), Seeded::Wrote);
    let stale = rec.clone();
    assert_eq!(
        ensure(&w.pfx, &v2, &[&v1], &mut rec).unwrap(),
        Seeded::Wrote
    );
    // The crash: the record on disk is still v1's.
    let mut rec = stale;
    assert_eq!(
        ensure(&w.pfx, &v2, &[&v1], &mut rec).unwrap(),
        Seeded::Current
    );
    let want = render(TEMPLATE, "ddraw", &borderless());
    assert_eq!(rec.last_written(&w.rel()), Some(&digest(&want)));
    assert!(undo(&w.pfx, &v2, &rec).unwrap(), "the product's file goes");
    assert!(!w.dest().exists());
}

/// Review of 9cc52bb, finding 4: with a record that cannot be read, nothing found is the
/// product's.
#[test]
fn the_unreadable_stand_in_takes_no_file_for_the_products() {
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let want = render(TEMPLATE, "ddraw", &borderless());
    let mut rec = Record::unreadable();
    assert!(rec.is_unreadable());
    // Absent: written. Already the rendering: current.
    assert_eq!(ensure(&w.pfx, &s, &[&s], &mut rec).unwrap(), Seeded::Wrote);
    assert_eq!(w.read(), want);
    assert_eq!(
        ensure(&w.pfx, &s, &[&s], &mut rec).unwrap(),
        Seeded::Current
    );
    // A dropped seed's file stays, even one that holds the rendering.
    assert!(!undo(&w.pfx, &s, &rec).unwrap());
    assert_eq!(w.read(), want);
    // The template is kept, even with no seed of the path applied (it may be the user's stock
    // values), and so is an applied op's earlier rendering.
    std::fs::write(w.dest(), TEMPLATE).unwrap();
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), TEMPLATE);
    let old = w.seed("store/v2", set(&[("windowed", "true")]));
    let earlier = render(TEMPLATE, "ddraw", &old.set);
    std::fs::write(w.dest(), &earlier).unwrap();
    assert_eq!(ensure(&w.pfx, &s, &[&old], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), earlier);
    assert!(!undo(&w.pfx, &old, &rec).unwrap());
    // Never saved: the file it stands in for stays as it is.
    std::fs::create_dir_all(w.pfx.join(".wintomac")).unwrap();
    std::fs::write(w.pfx.join(RECORD), b"").unwrap();
    rec.save(&w.pfx).unwrap();
    assert_eq!(std::fs::read(w.pfx.join(RECORD)).unwrap(), b"");
}

#[test]
fn ensure_never_overwrites_the_users_file() {
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let mut rec = Record::default();
    // An edit of the product's file (or cnc-ddraw saving the window state on exit).
    let mut edited = render(TEMPLATE, "ddraw", &borderless());
    edited.extend_from_slice(b"posX=10\r\n");
    std::fs::write(w.dest(), &edited).unwrap();
    assert_eq!(ensure(&w.pfx, &s, &[&s], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), edited);
    // A file of the user's own, e.g. a windowed one.
    let own = b"[ddraw]\r\nwindowed=true\r\nfullscreen=false\r\n";
    std::fs::write(w.dest(), own).unwrap();
    assert_eq!(ensure(&w.pfx, &s, &[&s], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), own);
    // And after a drop, with nothing of the path applied.
    assert_eq!(ensure(&w.pfx, &s, &[], &mut rec).unwrap(), Seeded::Kept);
    assert_eq!(w.read(), own);
    // A symlink in its place is the user's too, and stays a link.
    std::fs::remove_file(w.dest()).unwrap();
    let theirs = w.d.path().join("theirs.ini");
    std::fs::write(&theirs, TEMPLATE).unwrap();
    std::os::unix::fs::symlink(&theirs, w.dest()).unwrap();
    assert_eq!(ensure(&w.pfx, &s, &[&s], &mut rec).unwrap(), Seeded::Kept);
    assert!(
        std::fs::symlink_metadata(w.dest())
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read(&theirs).unwrap(), TEMPLATE);
}

#[test]
fn ensure_needs_the_template() {
    let w = World::new();
    let s = w.seed("store/gone", borderless());
    let mut rec = Record::default();
    let e = ensure(&w.pfx, &s, &[], &mut rec).unwrap_err();
    assert!(matches!(e, PrefixError::NotFound(_)), "{e:?}");
    assert!(e.to_string().contains("store/gone/ddraw.ini"), "{e}");
    assert!(!w.dest().exists(), "nothing written");
    assert_eq!(rec, Record::default(), "nothing recorded");
}

#[test]
fn undo_removes_only_what_the_product_last_wrote() {
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let mut rec = Record::default();
    assert!(!undo(&w.pfx, &s, &rec).unwrap(), "nothing there");
    ensure(&w.pfx, &s, &[], &mut rec).unwrap();
    let entry = rec.clone();
    assert!(undo(&w.pfx, &s, &rec).unwrap());
    assert!(!w.dest().exists());
    assert_eq!(rec, entry, "the record keeps its entry");
    // The user's file stays.
    std::fs::write(w.dest(), b"[ddraw]\r\nwindowed=true\r\n").unwrap();
    assert!(!undo(&w.pfx, &s, &rec).unwrap());
    assert!(w.dest().exists());
    // The product's goes even when its template is gone: the record knows it.
    std::fs::remove_file(w.dest()).unwrap();
    ensure(&w.pfx, &s, &[], &mut rec).unwrap();
    std::fs::remove_file(w.d.path().join("store/v1/ddraw.ini")).unwrap();
    assert!(undo(&w.pfx, &s, &rec).unwrap());
    assert!(!w.dest().exists());
}

#[test]
fn undo_with_no_record_removes_only_the_ops_rendering() {
    // A prefix seeded before the record existed, whose template `adopt` could not read: as
    // before the record.
    let w = World::new();
    let s = w.seed("store/v1", borderless());
    let none = Record::default();
    std::fs::write(w.dest(), render(TEMPLATE, "ddraw", &borderless())).unwrap();
    assert!(undo(&w.pfx, &s, &none).unwrap());
    assert!(!w.dest().exists());
    std::fs::write(w.dest(), TEMPLATE).unwrap();
    assert!(
        !undo(&w.pfx, &s, &none).unwrap(),
        "the user's stock values stay"
    );
    std::fs::write(w.dest(), render(TEMPLATE, "ddraw", &borderless())).unwrap();
    std::fs::remove_file(w.d.path().join("store/v1/ddraw.ini")).unwrap();
    assert!(
        !undo(&w.pfx, &s, &none).unwrap(),
        "its rendering is unknown once the template is gone"
    );
    assert!(w.dest().exists());
}

#[test]
fn the_record_round_trips_and_refuses_what_it_cannot_read() {
    let w = World::new();
    assert_eq!(Record::load(&w.pfx).unwrap(), Record::default(), "none yet");
    assert!(!w.pfx.join(RECORD).exists(), "loading writes nothing");
    let mut rec = Record::default();
    rec.wrote(&w.rel(), b"abc");
    rec.save(&w.pfx).unwrap();
    assert_eq!(Record::load(&w.pfx).unwrap(), rec);
    let text = std::fs::read_to_string(w.pfx.join(RECORD)).unwrap();
    assert!(text.starts_with("schema = 1\n"), "{text}");
    assert!(
        text.contains(
            "\"drive_c/windows/syswow64/ddraw.ini\" = \
             \"ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad\""
        ),
        "the path and the sha256 of what was written: {text}"
    );
    // Another schema is refused, as is a record that does not parse.
    std::fs::write(w.pfx.join(RECORD), text.replace("schema = 1", "schema = 2")).unwrap();
    let e = Record::load(&w.pfx).unwrap_err();
    assert!(matches!(e, PrefixError::Unsupported(_)), "{e:?}");
    std::fs::write(w.pfx.join(RECORD), "schema = 1\nextra = true\n").unwrap();
    let e = Record::load(&w.pfx).unwrap_err();
    assert!(matches!(e, PrefixError::Integrity(_)), "{e:?}");
    // A power-loss truncation (reconcile goes on with `Record::unreadable`, reconcile::tests).
    std::fs::write(w.pfx.join(RECORD), "").unwrap();
    let e = Record::load(&w.pfx).unwrap_err();
    assert!(matches!(e, PrefixError::Integrity(_)), "{e:?}");
    // The stand-in's flag is never stored, and a stored one is not read.
    let mut stand_in = Record::unreadable();
    stand_in.wrote(&w.rel(), b"abc");
    assert!(!toml::to_string(&stand_in).unwrap().contains("unreadable"));
    std::fs::write(w.pfx.join(RECORD), "schema = 1\nunreadable = true\n").unwrap();
    let e = Record::load(&w.pfx).unwrap_err();
    assert!(matches!(e, PrefixError::Integrity(_)), "{e:?}");
}
