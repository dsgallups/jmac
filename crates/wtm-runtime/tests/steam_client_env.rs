//! Contract: the Steam client's environment is renderer-neutral (research 09 §1 "Layer 1" step 1;
//! M4 WP-4.7 task 13).
//!
//! A game that Valve's Play button starts inherits the client's Unix environment, and Wine reads
//! `WINEDLLOVERRIDES` before `AppDefaults\<exe>\DllOverrides`. So if the client's environment
//! named a renderer DLL, it would beat the per-exe floor for every game started from Play, and a
//! renderer directory on `WINEDLLPATH*` would reach every game the same way. This builds the
//! client's environment exactly as the client host composes it (`wtm_steam::client::run`: the
//! prefix's `PrefixEnv` for the runtime, then the catalog's `[client] env` of `steam.toml` as `Steam`
//! keys) for every runtime of the catalog, on a fake data root, and checks it.

use std::collections::BTreeSet;
use std::path::Path;
use wtm_model::{
    DllOverrides, EnvSet, EnvSource, InstalledPrefix, PrefixEnv, PrefixId, PrefixRole,
};
use wtm_model::{SyncMode, UnixPath};
use wtm_testkit::fixtures;

fn catalog() -> wtm_model::catalog::Catalog {
    wtm_catalog::compiled().unwrap().catalog().clone()
}

/// The client's process environment on runtime `id` under `data` (see the module docs).
fn client_env(c: &wtm_model::catalog::Catalog, id: &str, data: &Path) -> EnvSet {
    let rt = fixtures::installed_runtime(c, id, &|r| Some(fixtures::artifact_root(data, r)))
        .unwrap_or_else(|e| panic!("{id}: {e}"));
    let meta = fixtures::prefix_meta(
        PrefixId::steam_local(&rt.spec.artifact.sha8()).unwrap(),
        PrefixRole::SteamClient { account: None },
        &rt,
        if rt.spec.caps.msync {
            SyncMode::Msync
        } else {
            SyncMode::Server
        },
    );
    let dir = data.join("prefixes").join(meta.id.as_str());
    let prefix = InstalledPrefix::at(meta, UnixPath::new(dir).unwrap());
    let env = PrefixEnv::new(&prefix, &rt, &rt.requires).unwrap();
    let mut extra = EnvSet::new();
    for (k, v) in &c.steam.client.env {
        extra.set(k.clone(), v.clone(), EnvSource::Steam).unwrap();
    }
    env.compose(&fixtures::test_session(data), &extra).unwrap()
}

#[test]
fn the_steam_client_env_names_no_renderer_dll() {
    let c = catalog();
    let renderer_dlls: BTreeSet<String> = wtm_runtime::floor::renderer_dlls(&c)
        .into_iter()
        .map(|d| d.as_str().to_owned())
        .collect();
    let d = tempfile::tempdir().unwrap();
    let mut checked = 0;
    for spec in c.runtime_specs() {
        let id = spec.artifact.id.to_string();
        let env = client_env(&c, &id, d.path());
        let overrides = env.get("WINEDLLOVERRIDES").unwrap_or_default();
        let parsed = DllOverrides::parse_wine_string(overrides)
            .unwrap_or_else(|e| panic!("{id}: WINEDLLOVERRIDES={overrides}: {e:?}"));
        let named: Vec<&str> = parsed
            .0
            .keys()
            .map(|n| n.as_str())
            .filter(|n| renderer_dlls.contains(*n))
            .collect();
        assert!(
            named.is_empty(),
            "{id}: the Steam client's WINEDLLOVERRIDES ({overrides}) names renderer DLLs {named:?}; \
             they would beat the AppDefaults floor for every game started from Play"
        );
        // No renderer prepended to the loader path either (Sikarugir's `WINEDLLPATH_<VAR>` puts a
        // renderer's builtins in front of Wine's own). A plain `WINEDLLPATH` only adds DLL names
        // Wine does not ship (research 09 §1 Layer 1 step 4 puts WineMetalGL's there), so it is
        // not checked here.
        for e in env.iter() {
            assert!(
                !e.key.starts_with("WINEDLLPATH_"),
                "{id}: the Steam client env sets {}={}",
                e.key,
                e.value
            );
        }
        checked += 1;
    }
    assert!(checked >= 3, "every catalog runtime is checked ({checked})");
}

/// The catalog's Steam `[client] env` itself may not carry a loader variable: a key added there would
/// reach every game started from Play.
#[test]
fn the_catalog_steam_env_carries_no_loader_variable() {
    let c = catalog();
    for k in c.steam.client.env.keys() {
        assert!(
            k != "WINEDLLOVERRIDES" && !k.starts_with("WINEDLLPATH_"),
            "steam.toml [client] env sets {k}"
        );
    }
}
