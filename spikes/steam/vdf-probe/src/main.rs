//! Spike 03 (docs/spikes/03-steam.md), question 4.
//! Read-only probe of a Steam root (default: native macOS Steam). It prints structure (key names)
//! and counts only. Map keys that are ids (SteamIDs, appids, depot ids, library indices) are
//! replaced by `<id>`, and no string values are printed except Steam's own enum-like fields
//! (oslist, osarch, type, StateFlags), which hold no personal data.
//! It never reads tokens: config.vdf, local.vdf, localconfig.vdf and userdata/ are not opened.
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use keyvalues_parser::{Obj as KvObj, Value as KvValue};
use steam_vdf_parser::{Obj as SvObj, Value as SvValue};

fn is_id(k: &str) -> bool {
    !k.is_empty() && k.chars().all(|c| c.is_ascii_digit())
}
fn norm(k: &str) -> String {
    if is_id(k) { "<id>".into() } else { k.to_string() }
}

/// Collect key paths of a keyvalues-parser object (ids collapsed), up to `depth`.
fn kv_paths(o: &KvObj, prefix: &str, depth: usize, out: &mut BTreeSet<String>) {
    for (k, vs) in o.0.iter() {
        let p = format!("{prefix}/{}", norm(k));
        out.insert(p.clone());
        if depth > 1 {
            for v in vs {
                if let KvValue::Obj(c) = v {
                    kv_paths(c, &p, depth - 1, out);
                }
            }
        }
    }
}
fn sv_paths(o: &SvObj, prefix: &str, depth: usize, out: &mut BTreeSet<String>) {
    for (k, v) in o.iter() {
        let p = format!("{prefix}/{}", norm(k));
        out.insert(p.clone());
        if depth > 1 {
            if let SvValue::Obj(c) = v {
                sv_paths(c, &p, depth - 1, out);
            }
        }
    }
}
fn path<'a, 't>(o: &'a SvObj<'t>, p: &[&str]) -> Option<&'a SvValue<'t>> {
    let (first, rest) = p.split_first()?;
    let v = o.get(*first)?;
    if rest.is_empty() { Some(v) } else { v.get_path(rest) }
}
fn pstr<'a>(o: &'a SvObj<'_>, p: &[&str]) -> Option<&'a str> { path(o, p).and_then(|v| v.as_str()) }
fn pobj<'a, 't>(o: &'a SvObj<'t>, p: &[&str]) -> Option<&'a SvObj<'t>> { path(o, p).and_then(|v| v.as_obj()) }
fn kv_get<'a>(o: &'a KvObj, k: &str) -> Option<&'a KvValue<'a>> {
    o.0.get(k).and_then(|v| v.first())
}
fn kv_str<'a>(o: &'a KvObj, k: &str) -> Option<&'a str> {
    kv_get(o, k).and_then(|v| v.get_str())
}
fn kv_obj<'a>(o: &'a KvObj, k: &str) -> Option<&'a KvObj<'a>> {
    kv_get(o, k).and_then(|v| v.get_obj())
}
fn parse_text_file(p: &Path) -> Option<keyvalues_parser::Vdf<'static>> {
    let s = std::fs::read_to_string(p).ok()?;
    match keyvalues_parser::parse(&s) {
        Ok(v) => Some(v.into_vdf().into_owned()),
        Err(e) => {
            println!("  PARSE ERROR (keyvalues-parser) in {}: {e}", p.file_name()?.to_string_lossy());
            None
        }
    }
}
fn bump(m: &mut BTreeMap<String, usize>, k: impl Into<String>) {
    *m.entry(k.into()).or_default() += 1;
}
/// Normalise an oslist value ("windows,macos" etc.) to a sorted set; anything unexpected becomes <other>.
fn oslist_norm(s: &str) -> String {
    let mut v: Vec<&str> = s.split(',').map(str::trim).filter(|x| !x.is_empty()).collect();
    v.sort();
    v.dedup();
    let known = ["windows", "macos", "linux"];
    if v.iter().all(|x| known.contains(x)) {
        if v.is_empty() { "<empty>".into() } else { v.join("+") }
    } else {
        "<other>".into()
    }
}

fn main() {
    let root: PathBuf = std::env::args().nth(1).map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var("HOME").unwrap()).join("Library/Application Support/Steam")
    });
    println!("# vdf-probe (structure and counts only)");

    // 1. loginusers.vdf
    println!("\n## config/loginusers.vdf");
    if let Some(v) = parse_text_file(&root.join("config/loginusers.vdf")) {
        let mut paths = BTreeSet::new();
        let n = v.value.get_obj().map(|o| o.0.len()).unwrap_or(0);
        if let Some(o) = v.value.get_obj() {
            kv_paths(o, &format!("/{}", v.key), 3, &mut paths);
        }
        println!("  root key: {:?}; users: {n}", v.key);
        for p in paths { println!("  {p}"); }
    }

    // 2. libraryfolders.vdf (both copies)
    let mut library_roots: Vec<PathBuf> = vec![];
    for rel in ["config/libraryfolders.vdf", "steamapps/libraryfolders.vdf"] {
        println!("\n## {rel}");
        if let Some(v) = parse_text_file(&root.join(rel)) {
            let mut paths = BTreeSet::new();
            let o = v.value.get_obj().unwrap();
            kv_paths(o, &format!("/{}", v.key), 3, &mut paths);
            let mut napps = 0usize;
            for (_k, vs) in o.0.iter() {
                if let Some(KvValue::Obj(f)) = vs.first() {
                    if let Some(apps) = kv_obj(f, "apps") { napps += apps.0.len(); }
                    if rel.starts_with("steamapps") {
                        if let Some(p) = kv_str(f, "path") { library_roots.push(PathBuf::from(p)); }
                    }
                }
            }
            println!("  root key: {:?}; folders: {}; apps listed: {napps}", v.key, o.0.len());
            for p in paths { println!("  {p}"); }
        }
    }
    if library_roots.is_empty() { library_roots.push(root.clone()); }

    // 3. appmanifest_*.acf in every library
    println!("\n## steamapps/appmanifest_*.acf");
    let mut acf_keys = BTreeSet::new();
    let mut state_flags = BTreeMap::new();
    let mut installed: Vec<(u32, String)> = vec![]; // (appid, installdir) kept in memory only
    let (mut n_acf, mut n_dir_ok, mut n_depots, mut n_sv_agree) = (0, 0, 0, 0);
    for lib in &library_roots {
        let sa = lib.join("steamapps");
        let Ok(rd) = std::fs::read_dir(&sa) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            if !(name.starts_with("appmanifest_") && name.ends_with(".acf")) { continue; }
            n_acf += 1;
            let Some(v) = parse_text_file(&e.path()) else { continue };
            let o = v.value.get_obj().unwrap();
            kv_paths(o, &format!("/{}", v.key), 3, &mut acf_keys);
            bump(&mut state_flags, kv_str(o, "StateFlags").unwrap_or("<none>"));
            if let Some(d) = kv_obj(o, "InstalledDepots") { n_depots += d.0.len(); }
            let appid: u32 = kv_str(o, "appid").and_then(|s| s.parse().ok()).unwrap_or(0);
            let idir = kv_str(o, "installdir").unwrap_or("").to_string();
            if !idir.is_empty() && sa.join("common").join(&idir).is_dir() { n_dir_ok += 1; }
            installed.push((appid, idir));
            // cross-check with steam-vdf-parser's text parser
            let s = std::fs::read_to_string(e.path()).unwrap();
            if let Ok(sv) = steam_vdf_parser::parse_text(&s) {
                if sv.get_str(&["appid"]).and_then(|x| x.parse::<u32>().ok()) == Some(appid) { n_sv_agree += 1; }
            }
        }
    }
    println!("  files: {n_acf}; installdir exists under common/: {n_dir_ok}; InstalledDepots entries: {n_depots}; steam-vdf-parser text parse agrees on appid: {n_sv_agree}");
    println!("  StateFlags: {state_flags:?}");
    for p in acf_keys { println!("  {p}"); }

    // 4. appinfo.vdf
    println!("\n## appcache/appinfo.vdf");
    let data = std::fs::read(root.join("appcache/appinfo.vdf")).unwrap();
    let magic = u32::from_le_bytes(data[0..4].try_into().unwrap());
    let universe = u32::from_le_bytes(data[4..8].try_into().unwrap());
    let t0 = Instant::now();
    let parsed = steam_vdf_parser::parse_appinfo(&data);
    let dt = t0.elapsed();
    match parsed {
        Err(e) => println!("  PARSE ERROR: {e}"),
        Ok(vdf) => {
            let root_o = vdf.as_obj().unwrap();
            let apps: Vec<(&str, &SvObj)> = root_o.iter()
                .filter(|(k, _)| is_id(k))
                .filter_map(|(k, v)| v.as_obj().map(|o| (k.as_ref(), o)))
                .collect();
            println!("  bytes: {}; magic: 0x{magic:08x}; universe: {universe}; parse: {:.1} ms; apps: {}; non-id root keys: {}",
                data.len(), dt.as_secs_f64() * 1000.0, apps.len(), root_o.len() - apps.len());
            let mut top = BTreeSet::new();
            let mut types = BTreeMap::new();
            let mut oslists = BTreeMap::new();
            let mut launch_os = BTreeMap::new();
            let mut depot_os = BTreeMap::new();
            let mut depot_arch = BTreeMap::new();
            let (mut with_common, mut with_launch, mut with_installdir, mut with_depots, mut with_branch_buildid) = (0, 0, 0, 0, 0);
            for (_id, o) in &apps {
                sv_paths(o, "", 3, &mut top);
                let ai = o.get("appinfo").and_then(|v| v.as_obj());
                let Some(ai) = ai else { continue };
                if let Some(c) = ai.get("common").and_then(|v| v.as_obj()) {
                    with_common += 1;
                    bump(&mut types, c.get("type").and_then(|v| v.as_str()).unwrap_or("<none>").to_ascii_lowercase());
                    bump(&mut oslists, c.get("oslist").and_then(|v| v.as_str()).map(oslist_norm).unwrap_or("<absent>".into()));
                }
                if let Some(cfg) = ai.get("config").and_then(|v| v.as_obj()) {
                    if cfg.get("installdir").is_some() { with_installdir += 1; }
                    if let Some(l) = cfg.get("launch").and_then(|v| v.as_obj()) {
                        with_launch += 1;
                        for (_n, e) in l.iter() {
                            let os = e.get_str(&["config", "oslist"]).map(oslist_norm).unwrap_or("<any>".into());
                            bump(&mut launch_os, os);
                        }
                    }
                }
                if let Some(d) = ai.get("depots").and_then(|v| v.as_obj()) {
                    with_depots += 1;
                    if path(d, &["branches", "public", "buildid"]).is_some() { with_branch_buildid += 1; }
                    for (k, e) in d.iter() {
                        if !is_id(k) { continue; }
                        bump(&mut depot_os, e.get_str(&["config", "oslist"]).map(oslist_norm).unwrap_or("<any>".into()));
                        bump(&mut depot_arch, match e.get_path(&["config", "osarch"]) { Some(SvValue::Str(s)) => s.to_string(), Some(SvValue::I32(i)) => format!("{i} (int)"), Some(_) => "<other type>".into(), None => "<any>".into() });
                    }
                }
            }
            println!("  apps with appinfo/common: {with_common}; config/installdir: {with_installdir}; config/launch: {with_launch}; depots: {with_depots}; depots/branches/public/buildid: {with_branch_buildid}");
            println!("  common/type: {types:?}");
            println!("  common/oslist: {oslists:?}");
            println!("  config/launch/<n>/config/oslist (per launch entry): {launch_os:?}");
            println!("  depots/<id>/config/oslist (per depot): {depot_os:?}");
            println!("  depots/<id>/config/osarch (per depot): {depot_arch:?}");
            println!("  key paths (depth 3, ids collapsed):");
            for p in top { println!("   {p}"); }

            // join installed apps with appinfo
            println!("\n## installed apps x appinfo");
            let by_id: BTreeMap<u32, &SvObj> = apps.iter().filter_map(|(k, o)| Some((k.parse().ok()?, *o))).collect();
            let mut found = 0; let mut inst_os = BTreeMap::new(); let mut inst_dir_match = 0;
            let mut inst_win_depot = 0; let mut inst_win_launch = 0;
            for (appid, idir) in &installed {
                let Some(o) = by_id.get(appid) else { continue };
                found += 1;
                bump(&mut inst_os, pstr(o, &["appinfo", "common", "oslist"]).map(oslist_norm).unwrap_or("<absent>".into()));
                if pstr(o, &["appinfo", "config", "installdir"]) == Some(idir.as_str()) { inst_dir_match += 1; }
                if let Some(d) = pobj(o, &["appinfo", "depots"]) {
                    if d.iter().any(|(k, e)| is_id(k) && e.get_str(&["config", "oslist"]).map(|s| s.contains("windows")).unwrap_or(false)) { inst_win_depot += 1; }
                }
                if let Some(l) = pobj(o, &["appinfo", "config", "launch"]) {
                    if l.iter().any(|(_n, e)| e.get_str(&["config", "oslist"]).map(|s| s.contains("windows")).unwrap_or(false)) { inst_win_launch += 1; }
                }
            }
            println!("  installed: {}; found in appinfo: {found}; acf installdir == appinfo config/installdir: {inst_dir_match}", installed.len());
            println!("  installed common/oslist: {inst_os:?}");
            println!("  installed with a windows-only-or-windows depot: {inst_win_depot}; with a windows launch entry: {inst_win_launch}");
        }
    }

    // 5. packageinfo.vdf
    println!("\n## appcache/packageinfo.vdf");
    let data = std::fs::read(root.join("appcache/packageinfo.vdf")).unwrap();
    let magic = u32::from_le_bytes(data[0..4].try_into().unwrap());
    let t0 = Instant::now();
    match steam_vdf_parser::parse_packageinfo(&data) {
        Err(e) => println!("  bytes: {}; magic: 0x{magic:08x}; PARSE ERROR: {e}", data.len()),
        Ok(v) => {
            let o = v.as_obj().unwrap();
            let mut paths = BTreeSet::new();
            sv_paths(o, "", 3, &mut paths);
            println!("  bytes: {}; magic: 0x{magic:08x}; parse: {:.1} ms; packages: {}", data.len(), t0.elapsed().as_secs_f64() * 1000.0, o.len());
            for p in paths { println!("   {p}"); }
        }
    }
}
