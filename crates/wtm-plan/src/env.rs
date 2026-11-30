//! The launch environment, built from nothing (ARCHITECTURE §11.3).
//!
//! The prefix's keys come from `PrefixEnv` (so every process in a prefix shares `WINEPREFIX`,
//! `WINESERVER`, `WINEMSYNC` and the dylib provider: the msync invariant is a type rule); the
//! session keys and everything per launch go through `PrefixEnv::compose`, which refuses a
//! changed locked key, a dropped `DYLD_*` value and a changed `winedbg.exe=d`.
//!
//! Per launch, in this order: `WINEDEBUG` (probation/diagnostics), `WINEDLLOVERRIDES` (the
//! renderer's, then the GL module's under wined3d-GL (R30, `pacing.rs`), then the config's,
//! merged onto the prefix's base overrides), the renderer's strategy (`WINEDLLPATH_<VAR>`,
//! `WINEDLLPATH`) and env quirks (`{root}` = its installed root), then the GL module's,
//! `VK_DRIVER_FILES`, `DXVK_STATE_CACHE_PATH`, MetalFX, the renderer-native frame cap
//! (`graphics.max_fps`, WP-4.1: [`frame_cap_key`]), the Metal HUD, `ROSETTA_ADVERTISE_AVX`,
//! `SteamAppId`/`SteamGameId`, then the config's own `env` entries (recipe, user). A config entry
//! for the frame cap's own key (`DXMT_CONFIG` from `graphics.dxmt_conf`, `DXVK_CONFIG`,
//! `DXVK_FRAME_RATE`, `D3DM_MAX_FPS`) is merged with the cap rather than replacing it
//! ([`merge_cap`]).

use crate::Error;
use crate::chain::{Accepted, Ctx, Driver};
use wtm_model::{
    DllOverrides, EnvOp, EnvQuirk, EnvSet, EnvSource, InstallStrategy, InstalledPrefix, Layer,
    PrefixEnv, RendererKind, Telemetry, UnixPath, WineDebug,
};

/// What the per-launch keys are made from.
pub(crate) struct Parts<'p, 'a> {
    pub chosen: Option<&'p Accepted<'a>>,
    /// The GL module a wined3d-GL launch draws through (R30 frame cap, `pacing.rs`).
    pub gl: Option<&'p Accepted<'a>>,
    /// `VK_DRIVER_FILES` when the chosen renderer brings no driver (lanes with a loader).
    pub default_driver: Option<&'p Driver>,
    pub telemetry: &'p Telemetry,
    /// `ROSETTA_ADVERTISE_AVX=1` and the layer that asked for it (`None`: the planner's own
    /// retry, §10.5).
    pub avx: Option<Option<Layer>>,
    pub steam_appid: Option<u32>,
}

/// Applies a catalog quirk to `extra`. A path op on a key the prefix already sets starts from
/// the prefix's value, so `compose` sees a prepend (D3DMetal's `DYLD_FALLBACK_LIBRARY_PATH`).
fn apply_quirk(
    extra: &mut EnvSet,
    base: &EnvSet,
    q: &EnvQuirk,
    root: &UnixPath,
    source: EnvSource,
) -> Result<(), Error> {
    if q.op != EnvOp::Set
        && extra.get(&q.key).is_none()
        && let Some(b) = base.entry(&q.key)
    {
        extra.set(q.key.clone(), b.value.clone(), b.source.clone())?;
    }
    q.apply(extra, root, source)?;
    Ok(())
}

/// `graphics.max_fps` as the renderer takes it (§11.4: "cap = a divisor of the refresh rate"):
/// the largest divisor of the main display's refresh rate (the first of `HostFacts.displays`,
/// rounded to whole hertz) not above `wanted`; `wanted` itself when the display is unknown. So 50
/// on a 120 Hz panel caps at 40 (every third refresh) and 60 on a 165 Hz panel at 55, which keeps
/// frame pacing even.
pub(crate) fn frame_cap_value(wanted: u32, displays: &[wtm_model::DisplayInfo]) -> u32 {
    let Some(d) = displays.first() else {
        return wanted;
    };
    let hz = d.refresh_milli_hz.saturating_add(500) / 1000;
    if hz == 0 || wanted == 0 {
        return wanted;
    }
    (1..=hz)
        .map(|n| hz / n)
        .filter(|f| hz % f == 0)
        .find(|f| *f <= wanted)
        .unwrap_or(wanted)
}

/// Where a renderer takes its native frame cap (§11.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct CapKey {
    pub key: &'static str,
    /// The options of an option list (`k=v;k2=v2`) that carry the cap; empty: the whole value is
    /// the cap.
    pub options: &'static [&'static str],
}

/// The renderer-native frame cap (§11.4): DXMT reads `d3d11.preferredMaxFrameRate` from
/// `DXMT_CONFIG`; DXVK-macOS 1.10.3 takes `DXVK_FRAME_RATE` (it has no `DXVK_CONFIG`); upstream
/// DXVK 3.x dropped `DXVK_FRAME_RATE` and reads `dxgi.maxFrameRate`/`d3d9.maxFrameRate` from
/// `DXVK_CONFIG` (strings of the pinned DLLs, 2026-11-03); D3DMetal `D3DM_MAX_FPS` ([I] until the
/// M2 import, WP-2.4). Others (wined3d, vkd3d, OpenGL, Vulkan) have no cap of their own: `None`.
pub(crate) fn frame_cap_key(spec: &wtm_model::RendererSpec) -> Option<CapKey> {
    let id = spec.id.as_str();
    if id.starts_with("dxmt") {
        Some(CapKey {
            key: "DXMT_CONFIG",
            options: &["d3d11.preferredMaxFrameRate"],
        })
    } else if id.starts_with("dxvk-macos") {
        Some(CapKey {
            key: "DXVK_FRAME_RATE",
            options: &[],
        })
    } else if id.starts_with("dxvk") {
        Some(CapKey {
            key: "DXVK_CONFIG",
            options: &["dxgi.maxFrameRate", "d3d9.maxFrameRate"],
        })
    } else if spec.kind == RendererKind::Imported {
        Some(CapKey {
            key: "D3DM_MAX_FPS",
            options: &[],
        })
    } else {
        None
    }
}

/// The value of `option` in an option list (`k=v;k2=v2;`).
fn option_value<'a>(list: &'a str, option: &str) -> Option<&'a str> {
    list.split(';')
        .filter_map(|p| p.split_once('='))
        .find(|(k, _)| k.trim() == option)
        .map(|(_, v)| v.trim())
}

/// `list` with `option=value`: an existing value of `option` replaced in place, else appended;
/// a trailing `;` (wtm-compat's `dxmt_conf` style) kept.
fn with_option(list: &str, option: &str, value: &str) -> String {
    let trailing = list.trim_end().ends_with(';');
    let mut parts: Vec<String> = list
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect();
    let item = format!("{option}={value}");
    match parts
        .iter_mut()
        .find(|p| p.split_once('=').is_some_and(|(k, _)| k.trim() == option))
    {
        Some(p) => *p = item,
        None => parts.push(item),
    }
    let mut out = parts.join(";");
    if trailing {
        out.push(';');
    }
    out
}

/// The cap `env` carries for `key` (the first option of an option list), as `frame_cap`
/// reports it: what the launch gets, whichever layer set it.
pub(crate) fn cap_in_env(env: &EnvSet, key: &CapKey) -> Option<u32> {
    let value = env.get(key.key)?;
    let text = match key.options.first() {
        Some(o) => option_value(value, o)?,
        None => value.trim(),
    };
    text.parse().ok()
}

/// The config's own entry `e` for the cap's key meets the cap (`graphics.max_fps` at
/// `cap_layer`, already in `extra`): an entry from a layer above `max_fps`'s keeps the options
/// (or the value) it sets, and `max_fps` fills in the rest; otherwise the cap wins (a tie too:
/// `max_fps` is the dedicated setting). An unset (`None`) above `max_fps` removes the key.
/// `graphics.dxmt_conf` reaches here as one `DXMT_CONFIG` entry at the highest layer of its
/// options (wtm-compat merges them), so that layer stands for each of them.
fn merge_cap(
    extra: &mut EnvSet,
    key: &CapKey,
    cap: u32,
    cap_layer: &Layer,
    e: &wtm_model::Effective<wtm_model::EnvSetting>,
) -> Result<(), Error> {
    let above = e.layer.rank() > cap_layer.rank();
    let layer = if above {
        e.layer.clone()
    } else {
        cap_layer.clone()
    };
    match &e.value.value {
        None => {
            if above {
                extra.remove(key.key);
            }
        }
        Some(v) if key.options.is_empty() => {
            if above {
                extra.set(key.key, v.clone(), EnvSource::Config { layer })?;
            }
        }
        Some(v) => {
            let mut list = v.clone();
            for o in key.options {
                if !(above && option_value(v, o).is_some()) {
                    list = with_option(&list, o, &cap.to_string());
                }
            }
            extra.set(key.key, list, EnvSource::Config { layer })?;
        }
    }
    Ok(())
}

/// The complete, ordered environment of one launch.
pub(crate) fn build(
    ctx: &Ctx<'_>,
    prefix: &InstalledPrefix,
    parts: &Parts<'_, '_>,
) -> Result<EnvSet, Error> {
    let rt = ctx.runtime;
    let config = &ctx.inputs.config;
    let prefix_env = PrefixEnv::new(prefix, rt, &rt.requires)?;
    let base = prefix_env.as_env_set();
    let mut extra = EnvSet::new();

    if parts.telemetry.wine_debug != WineDebug::Quiet {
        extra.set(
            "WINEDEBUG",
            parts.telemetry.wine_debug.value(),
            EnvSource::Diagnostics,
        )?;
    }

    let mut overrides = DllOverrides::default();
    let mut source: Option<EnvSource> = None;
    for a in parts.chosen.into_iter().chain(parts.gl) {
        let before = overrides.clone();
        overrides.merge(&a.spec.dll_overrides);
        if let InstallStrategy::PrefixLink { overrides: o, .. } = &a.choice.strategy {
            overrides.merge(o);
        }
        if overrides != before {
            source = Some(EnvSource::Renderer {
                renderer: a.spec.id.clone(),
            });
        }
    }
    for o in &config.dll_overrides {
        overrides.insert(o.value.name.clone(), o.value.mode);
        source = Some(EnvSource::Config {
            layer: o.layer.clone(),
        });
    }
    if let Some(source) = source {
        extra.set("WINEDLLOVERRIDES", overrides.to_wine_string(), source)?;
    }

    for a in parts.chosen.into_iter().chain(parts.gl) {
        let src = EnvSource::Renderer {
            renderer: a.spec.id.clone(),
        };
        if let Some(root) = &a.root {
            match &a.choice.strategy {
                InstallStrategy::EnvPrepend { var, dir } => {
                    extra.set(var.env_key(), root.join(dir).as_str(), src.clone())?;
                }
                InstallStrategy::AddOnlyPath { dir } => {
                    let q = EnvQuirk {
                        key: "WINEDLLPATH".into(),
                        value: root.join(dir).as_str().to_owned(),
                        op: EnvOp::PrependPath,
                    };
                    apply_quirk(&mut extra, base, &q, root, src.clone())?;
                }
                InstallStrategy::PrefixLink { .. }
                | InstallStrategy::RuntimeClone { .. }
                | InstallStrategy::EnvOnly {} => {}
            }
        }
        for q in &a.spec.env {
            match &a.root {
                Some(root) => apply_quirk(&mut extra, base, q, root, src.clone())?,
                // A builtin has no root; its quirks never name one.
                None if !q.value.contains("{root}") => {
                    let root = UnixPath::new("/").map_err(|_| Error::Unsupported(q.key.clone()))?;
                    apply_quirk(&mut extra, base, q, &root, src.clone())?;
                }
                None => {}
            }
        }
    }

    let icd = parts.chosen.and_then(|a| a.icd.clone()).or_else(|| {
        parts
            .default_driver
            .and_then(|d| d.icd.clone().map(|p| (d.id.clone(), p)))
    });
    if let Some((driver, path)) = icd {
        extra.set(
            "VK_DRIVER_FILES",
            path.as_str(),
            EnvSource::Renderer { renderer: driver },
        )?;
    }

    // `graphics.max_fps` where the chosen renderer takes a cap of its own (§11.4).
    let max_fps = &config.graphics.max_fps;
    let cap = parts.chosen.and_then(|a| {
        let key = frame_cap_key(a.spec)?;
        let wanted = max_fps.value?;
        Some((key, frame_cap_value(wanted, &ctx.inputs.host.displays)))
    });
    if let Some(a) = parts.chosen {
        let id = a.spec.id.as_str();
        if id.starts_with("dxvk") {
            extra.set(
                "DXVK_STATE_CACHE_PATH",
                format!("{}/cache/dxvk", prefix.dir),
                EnvSource::Plan,
            )?;
        }
        let metalfx = &config.graphics.metalfx;
        if metalfx.value {
            let key = if id.starts_with("dxmt") {
                Some("DXMT_METALFX_SPATIAL_SWAPCHAIN")
            } else if a.spec.kind == RendererKind::Imported {
                Some("D3DM_ENABLE_METALFX")
            } else {
                None
            };
            if let Some(key) = key {
                extra.set(
                    key,
                    "1",
                    EnvSource::Config {
                        layer: metalfx.layer.clone(),
                    },
                )?;
            }
        }
        if let Some((key, cap)) = &cap {
            let value = if key.options.is_empty() {
                cap.to_string()
            } else {
                key.options
                    .iter()
                    .map(|o| format!("{o}={cap}"))
                    .collect::<Vec<_>>()
                    .join(";")
            };
            extra.set(
                key.key,
                value,
                EnvSource::Config {
                    layer: max_fps.layer.clone(),
                },
            )?;
        }
    }

    if parts.telemetry.hud {
        let hud = &config.native_feel.hud;
        let src = if hud.value {
            EnvSource::Config {
                layer: hud.layer.clone(),
            }
        } else {
            EnvSource::Diagnostics
        };
        extra.set("MTL_HUD_ENABLED", "1", src)?;
    }
    if parts.telemetry.hud_log {
        extra.set("MTL_HUD_LOG_ENABLED", "1", EnvSource::Diagnostics)?;
    }

    if let Some(layer) = &parts.avx {
        let src = match layer {
            Some(l) => EnvSource::Config { layer: l.clone() },
            None => EnvSource::Plan,
        };
        extra.set("ROSETTA_ADVERTISE_AVX", "1", src)?;
    }

    if let Some(appid) = parts.steam_appid {
        extra.set("SteamAppId", appid.to_string(), EnvSource::Steam)?;
        extra.set("SteamGameId", appid.to_string(), EnvSource::Steam)?;
    }

    for e in &config.env {
        if let Some((key, cap)) = &cap
            && e.value.key == key.key
        {
            merge_cap(&mut extra, key, *cap, &max_fps.layer, e)?;
            continue;
        }
        let src = EnvSource::Config {
            layer: e.layer.clone(),
        };
        match &e.value.value {
            Some(v) => {
                extra.set(e.value.key.clone(), v.clone(), src)?;
            }
            None => {
                extra.remove(&e.value.key);
            }
        }
    }

    Ok(prefix_env.compose(&ctx.inputs.host.session, &extra)?)
}
