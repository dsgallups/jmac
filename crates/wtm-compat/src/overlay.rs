//! One layer's settings, typed and validated: what `resolve()` lays over the layers below it.
//!
//! [`Overlay::from_settings`] turns the raw `[runtime]`, `[graphics]`, … sections of a file (or
//! variant) into typed values and reports every problem it finds as `"<key>: <message>"`. Every
//! field is optional: an unset field never masks a lower layer (§14). Sugar keys become what they
//! mean (`graphics.dxr` → `D3DM_SUPPORT_DXR`, `runtime.windows_version` → a registry value) and
//! keep their own key as their origin.

use crate::schema::{self, EnvValue, Settings};
use crate::{placeholder, vocab};
use std::collections::BTreeMap;
use wtm_model::{
    ArtifactId, ArtifactKind, DllName, DrivePolicyPref, ExportLaunch, FileEdit, FileFormat, GfxApi,
    Hive, LaneId, Millis, OverrideMode, RegData, RegOp, RendererId, SteamLaunch, SyncMode, UserDir,
    UserDirPolicy, VendorOverride, VulkanDriverPref,
};

/// A value and the key it was written at (its `Origin.key`, before a variant's `variant[i].`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Keyed<T> {
    pub value: T,
    pub key: String,
}

impl<T> Keyed<T> {
    pub fn new(value: T, key: impl Into<String>) -> Keyed<T> {
        Keyed {
            value,
            key: key.into(),
        }
    }
}

/// The settings one layer sets. `None` / empty = not set by this layer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Overlay {
    // [runtime]
    pub lane: Option<LaneId>,
    /// `runtime.pin`: a runtime build (`runtime/…`).
    pub runtime_pin: Option<ArtifactId>,
    pub sync: Option<SyncMode>,
    pub retina: Option<bool>,
    /// `runtime.dpi` → `LogPixels`.
    pub dpi: Option<u32>,
    pub advertise_avx: Option<bool>,
    pub needs_steam_client: Option<bool>,
    pub drives: Option<DrivePolicyPref>,
    pub user_dirs: Option<UserDirPolicy>,
    // [graphics]
    /// Per-API chains (`graphics.<api>`).
    pub chains: BTreeMap<GfxApi, Vec<RendererId>>,
    pub api_switch: Option<Vec<String>>,
    pub vulkan_driver: Option<VulkanDriverPref>,
    pub vendor_override: Option<VendorOverride>,
    pub experimental_ok: Option<bool>,
    /// `graphics.metalfx_spatial`.
    pub metalfx: Option<bool>,
    /// `graphics.max_fps`; `Some(0)` = explicitly no cap.
    pub max_fps: Option<u32>,
    pub hud: Option<bool>,
    /// `graphics.dxmt_conf`, merged per option across layers into `DXMT_CONFIG`.
    pub dxmt_conf: BTreeMap<String, String>,
    /// `graphics.d3dmetal.esync_hint` (applies only when D3DMetal is the renderer).
    pub esync_hint: Option<bool>,
    // [input]
    pub option_is_alt: Option<bool>,
    pub command_is_ctrl: Option<bool>,
    /// `input.cursor_clipping` (M4 contracts A3).
    pub cursor_clipping: Option<bool>,
    /// `[env]` and the env sugar keys: `None` unsets the variable.
    pub env: BTreeMap<String, Keyed<Option<String>>>,
    pub dll_overrides: BTreeMap<DllName, OverrideMode>,
    /// `[[registry]]` rows and `runtime.windows_version`.
    pub registry: Vec<Keyed<RegOp>>,
    /// `[[file_edit]]` rows.
    pub files: Vec<Keyed<FileEdit>>,
    pub winetricks: Option<Vec<String>>,
    // [launch]
    pub args: Option<Vec<String>>,
    /// Keys lowercased (file names compare case-insensitively).
    pub replace_exe: BTreeMap<String, String>,
    pub working_dir: Option<String>,
    pub first_window_timeout: Option<Millis>,
    pub steam_launch: Option<SteamLaunch>,
    pub export_launch: Option<ExportLaunch>,
}

impl Overlay {
    /// Whether this layer sets nothing.
    pub fn is_empty(&self) -> bool {
        self == &Overlay::default()
    }

    /// Whether the overlay sets anything the renderer choice depends on (chains, `api_switch`,
    /// the Vulkan driver, the experimental tier, the lane or a runtime pin). A variant that
    /// depends on the chosen renderer, lane or runtime may not.
    pub fn sets_routing(&self) -> bool {
        !self.chains.is_empty()
            || self.api_switch.is_some()
            || self.vulkan_driver.is_some()
            || self.experimental_ok.is_some()
            || self.lane.is_some()
            || self.runtime_pin.is_some()
    }

    /// Sets an environment variable (`None` unsets it) at `env.<key>`.
    pub fn set_env(&mut self, key: &str, value: Option<String>) {
        self.env
            .insert(key.to_owned(), Keyed::new(value, format!("env.{key}")));
    }

    /// Converts and validates one layer's sections, appending `"<key>: <message>"` for every
    /// problem.
    pub fn from_settings(s: &Settings, problems: &mut Vec<String>) -> Overlay {
        let mut o = Overlay::default();
        let mut p = Problems(problems);
        if let Some(r) = &s.runtime {
            runtime(&mut o, r, &mut p);
        }
        if let Some(g) = &s.graphics {
            graphics(&mut o, g, &mut p);
        }
        if let Some(i) = &s.input {
            o.option_is_alt = i.option_is_alt;
            o.command_is_ctrl = i.command_is_ctrl;
            o.cursor_clipping = i.cursor_clipping;
        }
        if let Some(e) = &s.env {
            env(&mut o, e, &mut p);
        }
        if let Some(d) = &s.dll_overrides {
            dlls(&mut o, d, &mut p);
        }
        for (i, row) in s.registry.iter().enumerate() {
            let key = format!("registry[{i}]");
            if let Some(op) = registry_row(row, &key, &mut p) {
                o.registry.push(Keyed::new(op, key));
            }
        }
        for (i, row) in s.file_edit.iter().enumerate() {
            let key = format!("file_edit[{i}]");
            if let Some(f) = file_edit_row(row, &key, &mut p) {
                o.files.push(Keyed::new(f, key));
            }
        }
        if let Some(w) = &s.winetricks {
            for v in &w.verbs {
                if let Some(why) = crate::winetricks::refusal(v) {
                    p.push("winetricks.verbs", why);
                }
            }
            o.winetricks = Some(w.verbs.clone());
        }
        if let Some(l) = &s.launch {
            launch(&mut o, l, &mut p);
        }
        if let Some(st) = &s.steam
            && let Some(v) = &st.launch
        {
            o.steam_launch = match v.as_str() {
                "direct" => Some(SteamLaunch::Direct),
                "applaunch" => Some(SteamLaunch::Applaunch),
                _ => p.bad("steam.launch", v, "direct | applaunch"),
            };
        }
        if let Some(ex) = &s.export
            && let Some(v) = &ex.launch
        {
            o.export_launch = match v.as_str() {
                "exec" => Some(ExportLaunch::Exec),
                "spawn" => Some(ExportLaunch::Spawn),
                _ => p.bad("export.launch", v, "exec | spawn"),
            };
        }
        o
    }
}

struct Problems<'a>(&'a mut Vec<String>);

impl Problems<'_> {
    fn push(&mut self, key: &str, msg: impl Into<String>) {
        self.0.push(format!("{key}: {}", msg.into()));
    }

    /// Reports an out-of-vocabulary value and yields nothing.
    fn bad<T>(&mut self, key: &str, value: &str, expected: &str) -> Option<T> {
        self.push(key, format!("`{value}` is not one of {expected}"));
        None
    }
}

fn runtime(o: &mut Overlay, r: &schema::RuntimeSection, p: &mut Problems<'_>) {
    if let Some(v) = &r.lane {
        o.lane = LaneId::new(v.as_str())
            .map_err(|e| p.push("runtime.lane", e.to_string()))
            .ok();
    }
    if let Some(v) = &r.pin {
        match ArtifactId::new(v.as_str()) {
            Ok(id) if id.kind() == ArtifactKind::Runtime => o.runtime_pin = Some(id),
            Ok(_) => p.push(
                "runtime.pin",
                format!("`{v}` is not a runtime (`runtime/<name>`)"),
            ),
            Err(e) => p.push("runtime.pin", e.to_string()),
        }
    }
    if let Some(v) = &r.sync {
        o.sync = match v.as_str() {
            "msync" => Some(SyncMode::Msync),
            "server" => Some(SyncMode::Server),
            "esync" => {
                p.push(
                    "runtime.sync",
                    "esync exists on no lane (msync or server); for D3DMetal's ESYNC behaviour \
                     see graphics.d3dmetal.esync_hint",
                );
                None
            }
            "none" => p.bad("runtime.sync", v, "msync | server (\"none\" is `server`)"),
            _ => p.bad("runtime.sync", v, "msync | server"),
        };
    }
    o.retina = r.retina;
    if let Some(d) = r.dpi {
        if (72..=480).contains(&d) {
            o.dpi = Some(d);
        } else {
            p.push("runtime.dpi", format!("{d} is outside 72..=480"));
        }
    }
    o.advertise_avx = r.advertise_avx;
    o.needs_steam_client = r.needs_steam_client;
    if let Some(v) = &r.drives {
        o.drives = match v.as_str() {
            "scoped" => Some(DrivePolicyPref::Scoped),
            "open" => Some(DrivePolicyPref::Open),
            _ => p.bad("runtime.drives", v, "scoped | open"),
        };
    }
    if let Some(dirs) = &r.user_dirs {
        let mut which = Vec::new();
        for d in dirs {
            match user_dir(d) {
                Some(u) if which.contains(&u) => {
                    p.push("runtime.user_dirs", format!("`{d}` is listed twice"))
                }
                Some(u) => which.push(u),
                None => {
                    p.bad::<()>(
                        "runtime.user_dirs",
                        d,
                        "desktop | documents | downloads | music | pictures | videos",
                    );
                }
            }
        }
        which.sort();
        o.user_dirs = Some(if which.is_empty() {
            UserDirPolicy::RealDirs
        } else {
            UserDirPolicy::LinkedToHome { which }
        });
    }
    if let Some(v) = &r.windows_version {
        if vocab::WINDOWS_VERSIONS.contains(&v.as_str()) {
            o.registry.push(Keyed::new(
                RegOp {
                    hive: Hive::User,
                    key: "Software\\Wine".into(),
                    value: "Version".into(),
                    data: Some(RegData::Sz(v.clone())),
                },
                "runtime.windows_version",
            ));
        } else {
            p.bad::<()>(
                "runtime.windows_version",
                v,
                &vocab::WINDOWS_VERSIONS.join(" | "),
            );
        }
    }
    if let Some(t) = &r.cpu_topology {
        match cpu_topology(t) {
            Ok(()) => sugar(
                o,
                "WINE_CPU_TOPOLOGY",
                Some(t.clone()),
                "runtime.cpu_topology",
            ),
            Err(e) => p.push("runtime.cpu_topology", e),
        }
    }
    if let Some(b) = r.large_address_aware {
        sugar(
            o,
            "WINE_LARGE_ADDRESS_AWARE",
            b.then(|| "1".to_owned()),
            "runtime.large_address_aware",
        );
    }
}

fn user_dir(s: &str) -> Option<UserDir> {
    Some(match s {
        "desktop" => UserDir::Desktop,
        "documents" => UserDir::Documents,
        "downloads" => UserDir::Downloads,
        "music" => UserDir::Music,
        "pictures" => UserDir::Pictures,
        "videos" => UserDir::Videos,
        _ => return None,
    })
}

/// `<count>:<cpu>,<cpu>,…`, with `count` distinct CPU numbers.
fn cpu_topology(t: &str) -> Result<(), String> {
    let bad = || format!("`{t}` is not `<count>:<cpu>,<cpu>,…` (`4:0,1,2,3`)");
    let (n, cpus) = t.split_once(':').ok_or_else(bad)?;
    let n: usize = n.parse().map_err(|_| bad())?;
    let mut seen = Vec::new();
    for c in cpus.split(',') {
        let c: u16 = c.parse().map_err(|_| bad())?;
        if seen.contains(&c) {
            return Err(format!("`{t}` lists cpu {c} twice"));
        }
        seen.push(c);
    }
    if n == 0 || n != seen.len() {
        return Err(format!(
            "`{t}`: the count {n} differs from the {} cpus listed",
            seen.len()
        ));
    }
    Ok(())
}

fn sugar(o: &mut Overlay, var: &str, value: Option<String>, key: &str) {
    o.env.insert(var.to_owned(), Keyed::new(value, key));
}

impl Overlay {
    /// `graphics.dxr` as a layer sets it (`D3DM_SUPPORT_DXR=1`, `false` unsets it), for a user
    /// layer built outside a TOML file (the overrides sheet, M4 contracts D1).
    pub fn set_dxr(&mut self, on: bool) {
        sugar(
            self,
            "D3DM_SUPPORT_DXR",
            on.then(|| "1".to_owned()),
            "graphics.dxr",
        );
    }

    /// `graphics.d3dmetal.mtl4` as a layer sets it (`D3DM_MTL4=1`, `false` unsets it; A4).
    pub fn set_d3dmetal_mtl4(&mut self, on: bool) {
        sugar(
            self,
            "D3DM_MTL4",
            on.then(|| "1".to_owned()),
            "graphics.d3dmetal.mtl4",
        );
    }
}

fn graphics(o: &mut Overlay, g: &schema::GraphicsSection, p: &mut Problems<'_>) {
    let chains = [
        (GfxApi::D3d12, &g.d3d12),
        (GfxApi::D3d11, &g.d3d11),
        (GfxApi::D3d10, &g.d3d10),
        (GfxApi::D3d9, &g.d3d9),
        (GfxApi::D3d8, &g.d3d8),
        (GfxApi::D3d7, &g.d3d7),
        (GfxApi::Ddraw, &g.ddraw),
        (GfxApi::OpenGl, &g.opengl),
        (GfxApi::Vulkan, &g.vulkan),
    ];
    for (api, ids) in chains {
        let Some(ids) = ids else { continue };
        let key = format!("graphics.{}", api.as_str());
        if ids.is_empty() {
            p.push(
                &key,
                "an empty chain: leave the key out to keep the default",
            );
            continue;
        }
        let mut chain: Vec<RendererId> = Vec::new();
        for id in ids {
            match RendererId::new(id.as_str()) {
                Ok(r) if chain.contains(&r) => p.push(&key, format!("`{id}` is listed twice")),
                Ok(r) => chain.push(r),
                Err(e) => p.push(&key, e.to_string()),
            }
        }
        if chain.len() == ids.len() {
            o.chains.insert(api, chain);
        }
    }
    if let Some(args) = &g.api_switch {
        if args
            .iter()
            .all(|a| a.starts_with('-') && !a.contains(char::is_whitespace))
        {
            o.api_switch = Some(args.clone());
        } else {
            p.push(
                "graphics.api_switch",
                "each item is one command-line switch (`-dx11`, `-force-d3d11`)",
            );
        }
    }
    if let Some(v) = &g.vulkan_driver {
        o.vulkan_driver = match v.as_str() {
            "moltenvk" => Some(VulkanDriverPref::Moltenvk),
            "moltenvk-fork" => Some(VulkanDriverPref::MoltenvkFork),
            "kosmickrisp" => Some(VulkanDriverPref::Kosmickrisp),
            _ => p.bad(
                "graphics.vulkan_driver",
                v,
                "moltenvk | moltenvk-fork | kosmickrisp",
            ),
        };
    }
    if let Some(v) = &g.vendor_override {
        let hex4 = |s: &str| s.len() == 4 && s.bytes().all(|c| c.is_ascii_hexdigit());
        let device_ok = v.device_id.as_deref().is_none_or(hex4);
        if hex4(&v.vendor_id) && device_ok {
            o.vendor_override = Some(VendorOverride {
                vendor_id: v.vendor_id.to_ascii_lowercase(),
                device_id: v.device_id.as_ref().map(|d| d.to_ascii_lowercase()),
            });
        } else {
            p.push(
                "graphics.vendor_override",
                "vendor_id and device_id are four hex digits (`10de`)",
            );
        }
    }
    o.experimental_ok = g.experimental_ok;
    o.metalfx = g.metalfx_spatial;
    if let Some(n) = g.max_fps {
        if n <= 1000 {
            o.max_fps = Some(n);
        } else {
            p.push("graphics.max_fps", format!("{n} is above 1000"));
        }
    }
    o.hud = g.hud;
    if let Some(b) = g.dxr {
        sugar(
            o,
            "D3DM_SUPPORT_DXR",
            b.then(|| "1".to_owned()),
            "graphics.dxr",
        );
    }
    if let Some(conf) = &g.dxmt_conf {
        for (k, v) in conf {
            let v = v.render();
            let bad_key = k.is_empty() || k.contains([';', '=', '\n', '\0']);
            let bad_value = v.is_empty() || v.contains([';', '\n', '\0']);
            if bad_key || bad_value {
                p.push(
                    &format!("graphics.dxmt_conf.{k}"),
                    "option names and values may not be empty or contain `;` or a newline \
                     (names not `=` either)",
                );
                continue;
            }
            o.dxmt_conf.insert(k.clone(), v);
        }
    }
    if let Some(d) = &g.d3dmetal {
        o.esync_hint = d.esync_hint;
        if let Some(b) = d.mtl4 {
            sugar(
                o,
                "D3DM_MTL4",
                b.then(|| "1".to_owned()),
                "graphics.d3dmetal.mtl4",
            );
        }
    }
}

fn env(o: &mut Overlay, e: &BTreeMap<String, EnvValue>, p: &mut Problems<'_>) {
    let check_key = |k: &str, at: &str, p: &mut Problems<'_>| -> bool {
        if !vocab::is_env_key(k) {
            p.push(at, format!("`{k}` is not an environment variable name"));
            return false;
        }
        if let Some(why) = vocab::env_reserved(k) {
            p.push(at, format!("`{k}` may not be set by a recipe: {why}"));
            return false;
        }
        true
    };
    for (k, v) in e {
        if k == "env_unset" {
            match v {
                EnvValue::List(keys) => {
                    for u in keys {
                        if !check_key(u, "env.env_unset", p) {
                            continue;
                        }
                        if e.contains_key(u) {
                            p.push("env.env_unset", format!("`{u}` is both set and unset"));
                            continue;
                        }
                        o.env
                            .insert(u.clone(), Keyed::new(None, "env.env_unset".to_owned()));
                    }
                }
                _ => p.push("env.env_unset", "a list of variable names"),
            }
            continue;
        }
        let at = format!("env.{k}");
        match v {
            EnvValue::Str(s) => {
                if !check_key(k, &at, p) {
                    continue;
                }
                if s.contains(['\n', '\0']) {
                    p.push(&at, "a value may not contain a newline or NUL");
                    continue;
                }
                o.env.insert(k.clone(), Keyed::new(Some(s.clone()), at));
            }
            _ => p.push(&at, "environment values are strings (`DXVK_ASYNC = \"1\"`)"),
        }
    }
}

/// A mode as `WINEDLLOVERRIDES` or research 05 spells it.
fn override_mode(s: &str) -> Option<OverrideMode> {
    Some(match s.trim() {
        "native" => OverrideMode::Native,
        "builtin" => OverrideMode::Builtin,
        "native,builtin" => OverrideMode::NativeBuiltin,
        "builtin,native" => OverrideMode::BuiltinNative,
        "disabled" => OverrideMode::Disabled,
        other => return OverrideMode::from_wine(other),
    })
}

fn dlls(o: &mut Overlay, d: &BTreeMap<String, String>, p: &mut Problems<'_>) {
    for (name, mode) in d {
        let at = format!("dll_overrides.{name}");
        let n = match DllName::new(name.as_str()) {
            Ok(n) => n,
            Err(e) => {
                p.push(&at, e.to_string());
                continue;
            }
        };
        if vocab::LOCKED_DLLS.contains(&n.as_str()) {
            p.push(
                &at,
                format!("`{n}=d` is fixed for every process (§11.3) and may not change"),
            );
            continue;
        }
        if o.dll_overrides.contains_key(&n) {
            p.push(&at, "listed twice (names compare case-insensitively)");
            continue;
        }
        match override_mode(mode) {
            Some(m) => {
                o.dll_overrides.insert(n, m);
            }
            None => p.push(
                &at,
                format!(
                    "`{mode}` is not a mode (native | builtin | native,builtin | builtin,native | \
                     disabled, or n | b | n,b | b,n | d)"
                ),
            ),
        }
    }
}

/// Splits `HKCU\Software\…` into the hive and the path below the root.
pub fn split_reg_key(key: &str) -> Result<(Hive, String), String> {
    let (root, rest) = key
        .split_once('\\')
        .ok_or_else(|| format!("`{key}` has no root (`HKCU\\…`, `HKLM\\…`, `HKU\\.Default\\…`)"))?;
    let (hive, rest) = match root.to_ascii_uppercase().as_str() {
        "HKCU" | "HKEY_CURRENT_USER" => (Hive::User, rest),
        "HKLM" | "HKEY_LOCAL_MACHINE" => (Hive::System, rest),
        "HKU" | "HKEY_USERS" => match rest.split_once('\\') {
            Some((d, r)) if d.eq_ignore_ascii_case(".default") => (Hive::UserDefault, r),
            _ => return Err(format!("`{key}`: only HKU\\.Default is supported")),
        },
        _ => {
            return Err(format!(
                "`{key}`: unknown root `{root}` (HKCU, HKLM or HKU\\.Default)"
            ));
        }
    };
    if rest.is_empty() || rest.split('\\').any(str::is_empty) {
        return Err(format!("`{key}` has an empty path component"));
    }
    Ok((hive, rest.to_owned()))
}

/// Registry values another key owns, with that key.
fn reserved_reg(hive: Hive, key: &str, value: &str) -> Option<&'static str> {
    if hive != Hive::User {
        return None;
    }
    let (k, v) = (key.to_ascii_lowercase(), value.to_ascii_lowercase());
    match (k.as_str(), v.as_str()) {
        ("software\\wine\\mac driver", "retinamode") => Some("runtime.retina"),
        ("software\\wine\\mac driver", "leftoptionisalt" | "rightoptionisalt") => {
            Some("input.option_is_alt")
        }
        ("software\\wine\\mac driver", "leftcommandisctrl" | "rightcommandisctrl") => {
            Some("input.command_is_ctrl")
        }
        ("software\\wine\\mac driver", "useconfinementcursorclipping") => {
            Some("input.cursor_clipping")
        }
        ("control panel\\desktop", "logpixels") => Some("runtime.dpi"),
        ("software\\wine", "version") => Some("runtime.windows_version"),
        _ => None,
    }
}

fn int_value(v: &toml::Value, max: u64) -> Option<u64> {
    let n = match v {
        toml::Value::Integer(n) => u64::try_from(*n).ok()?,
        toml::Value::String(s) => match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
            Some(h) => u64::from_str_radix(h, 16).ok()?,
            None => s.parse().ok()?,
        },
        _ => return None,
    };
    (n <= max).then_some(n)
}

fn registry_row(row: &schema::RegistryRow, at: &str, p: &mut Problems<'_>) -> Option<RegOp> {
    let (hive, key) = match split_reg_key(&row.key) {
        Ok(x) => x,
        Err(e) => {
            p.push(at, e);
            return None;
        }
    };
    if let Some(owner) = reserved_reg(hive, &key, &row.name) {
        p.push(
            at,
            format!("`{}` is set by `{owner}`; use that key", row.name),
        );
        return None;
    }
    let value = row.value.as_ref();
    let data = match (row.kind.as_str(), value) {
        ("delete", None) => None,
        ("delete", Some(_)) => {
            p.push(at, "a `delete` row has no value");
            return None;
        }
        (_, None) => {
            p.push(at, format!("a `{}` row needs a value", row.kind));
            return None;
        }
        ("sz", Some(toml::Value::String(s))) => Some(RegData::Sz(s.clone())),
        ("expand_sz", Some(toml::Value::String(s))) => Some(RegData::ExpandSz(s.clone())),
        ("multi_sz", Some(toml::Value::Array(items))) => {
            let strings: Option<Vec<String>> = items
                .iter()
                .map(|i| i.as_str().map(str::to_owned))
                .collect();
            match strings {
                Some(s) => Some(RegData::MultiSz(s)),
                None => {
                    p.push(at, "a `multi_sz` value is a list of strings");
                    return None;
                }
            }
        }
        ("dword", Some(v)) => match int_value(v, u64::from(u32::MAX)) {
            Some(n) => Some(RegData::Dword(u32::try_from(n).unwrap_or(u32::MAX))),
            None => {
                p.push(
                    at,
                    "a `dword` value is 0..=0xffffffff (an integer, or a decimal or 0x string)",
                );
                return None;
            }
        },
        ("qword", Some(v)) => match int_value(v, u64::MAX) {
            Some(n) => Some(RegData::Qword(n)),
            None => {
                p.push(
                    at,
                    "a `qword` value is a non-negative integer, or a decimal or 0x string",
                );
                return None;
            }
        },
        ("binary", Some(toml::Value::String(s))) => {
            let hex: String = s.chars().filter(|c| !matches!(c, ' ' | ',')).collect();
            let bytes: Option<Vec<u8>> = hex
                .len()
                .is_multiple_of(2)
                .then(|| {
                    (0..hex.len())
                        .step_by(2)
                        .map(|i| u8::from_str_radix(hex.get(i..i + 2)?, 16).ok())
                        .collect()
                })
                .flatten();
            match bytes {
                Some(b) => Some(RegData::Binary(b)),
                None => {
                    p.push(at, "a `binary` value is hex bytes (`de ad be ef`)");
                    return None;
                }
            }
        }
        ("sz" | "expand_sz" | "multi_sz" | "binary", Some(_)) => {
            p.push(at, format!("the value does not fit type `{}`", row.kind));
            return None;
        }
        (other, _) => {
            p.bad::<()>(
                &format!("{at}.type"),
                other,
                "sz | expand_sz | multi_sz | dword | qword | binary | delete",
            );
            return None;
        }
    };
    Some(RegOp {
        hive,
        key,
        value: row.name.clone(),
        data,
    })
}

/// A path inside the install dir or the prefix: relative, `/`-separated, no `..`.
fn relative_ok(s: &str) -> bool {
    let s = s.replace('\\', "/");
    !s.is_empty()
        && !s.starts_with('/')
        && !s.as_bytes().get(1).is_some_and(|c| *c == b':')
        && s.split('/').all(|c| !c.is_empty() && c != "..")
}

fn file_edit_row(row: &schema::FileEditRow, at: &str, p: &mut Problems<'_>) -> Option<FileEdit> {
    let path = row.path.replace('\\', "/");
    let lower = path.to_ascii_lowercase();
    let rest = if let Some(r) = path.strip_prefix("%USERPROFILE%/") {
        Some(r)
    } else if lower.starts_with("c:/") {
        path.get(3..)
    } else {
        None
    };
    let Some(rest) = rest.filter(|r| relative_ok(r)) else {
        p.push(
            at,
            format!(
                "`{}` is not `%USERPROFILE%/…` or `C:/…` without `..` (edits stay inside the \
                 prefix)",
                row.path
            ),
        );
        return None;
    };
    let _ = rest;
    let format = match row.format.as_str() {
        "ini" => FileFormat::Ini,
        "xml" => FileFormat::Xml,
        other => return p.bad(&format!("{at}.format"), other, "ini | xml"),
    };
    if row.key.is_empty() || row.section.as_deref() == Some("") {
        p.push(at, "`key` (and `section`, when given) may not be empty");
        return None;
    }
    Some(FileEdit {
        path,
        format,
        section: row.section.clone(),
        key: row.key.clone(),
        value: row.value.clone(),
    })
}

fn launch(o: &mut Overlay, l: &schema::LaunchSection, p: &mut Problems<'_>) {
    if let Some(args) = &l.args {
        let mut ok = true;
        for a in args {
            if vocab::FORBIDDEN_ARGS.contains(&a.as_str()) {
                p.push(
                    "launch.args",
                    format!("`{a}` is never passed (an unauthenticated DevTools port, §12.2)"),
                );
                ok = false;
            } else if a.contains(['\n', '\0']) {
                p.push(
                    "launch.args",
                    "an argument may not contain a newline or NUL",
                );
                ok = false;
            } else if let Err(e) = placeholder::placeholders(a) {
                // Filled at plan time (`wtm-plan`); a typo would reach the game verbatim.
                p.push("launch.args", format!("`{a}`: {e}"));
                ok = false;
            }
        }
        if ok {
            o.args = Some(args.clone());
        }
    }
    if let Some(map) = &l.replace_exe {
        let exe = |s: &str| relative_ok(s) && s.to_ascii_lowercase().ends_with(".exe");
        for (from, to) in map {
            let at = format!("launch.replace_exe.{from}");
            if !exe(from) || !exe(to) {
                p.push(
                    &at,
                    "both sides are `.exe` paths relative to the install dir",
                );
                continue;
            }
            let key = from.replace('\\', "/").to_ascii_lowercase();
            if o.replace_exe.contains_key(&key) {
                p.push(&at, "listed twice (file names compare case-insensitively)");
                continue;
            }
            o.replace_exe.insert(key, to.replace('\\', "/"));
        }
    }
    if let Some(w) = &l.working_dir {
        if relative_ok(w) {
            o.working_dir = Some(w.replace('\\', "/"));
        } else {
            p.push(
                "launch.working_dir",
                "relative to the install dir, without `..`",
            );
        }
    }
    if let Some(s) = l.first_window_timeout_s {
        if (1..=600).contains(&s) {
            o.first_window_timeout = Some(Millis::from_secs(u64::from(s)));
        } else {
            p.push(
                "launch.first_window_timeout_s",
                format!("{s} is outside 1..=600"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(text: &str) -> (Overlay, Vec<String>) {
        let s: Settings = toml::from_str(text).unwrap();
        let mut problems = Vec::new();
        let o = Overlay::from_settings(&s, &mut problems);
        (o, problems)
    }

    #[test]
    fn sugar_keys_keep_their_own_origin() {
        let (o, problems) = parse(
            r#"
            [runtime]
            windows_version = "win10"
            cpu_topology = "4:0,1,2,3"
            large_address_aware = true
            [graphics]
            dxr = false
            dxmt_conf = { "d3d11.preferredMaxFrameRate" = 60 }
            "#,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(o.env["WINE_CPU_TOPOLOGY"].key, "runtime.cpu_topology");
        assert_eq!(
            o.env["WINE_LARGE_ADDRESS_AWARE"].value.as_deref(),
            Some("1")
        );
        assert_eq!(o.env["D3DM_SUPPORT_DXR"].value, None, "dxr = false unsets");
        assert_eq!(o.registry[0].key, "runtime.windows_version");
        assert_eq!(o.registry[0].value.key, "Software\\Wine");
        assert_eq!(o.dxmt_conf["d3d11.preferredMaxFrameRate"], "60");
    }

    #[test]
    fn esync_is_rejected_with_a_pointer() {
        let (o, problems) = parse("[runtime]\nsync = \"esync\"\n");
        assert_eq!(o.sync, None);
        assert_eq!(problems.len(), 1);
        assert!(
            problems[0].contains("graphics.d3dmetal.esync_hint"),
            "{problems:?}"
        );
    }

    #[test]
    fn reserved_env_and_locked_dlls_and_forbidden_args() {
        let (_, problems) = parse(
            r#"
            [env]
            WINEPREFIX = "/tmp/x"
            DYLD_LIBRARY_PATH = "/x"
            DXVK_HUD = "fps"
            env_unset = ["DXVK_HUD", "WINEDEBUG"]
            [dll_overrides]
            "winedbg.exe" = "builtin"
            d3d11 = "sometimes"
            [launch]
            args = ["-cef-enable-debugging"]
            "#,
        );
        let joined = problems.join("\n");
        for needle in [
            "env.WINEPREFIX",
            "env.DYLD_LIBRARY_PATH",
            "`DXVK_HUD` is both set and unset",
            "`WINEDEBUG` may not be set",
            "dll_overrides.winedbg.exe",
            "dll_overrides.d3d11: `sometimes`",
            "launch.args",
        ] {
            assert!(joined.contains(needle), "{needle} missing in\n{joined}");
        }
    }

    /// `{display.width}`/`{display.height}` pass as written (`wtm-plan` fills them); another
    /// name in the `display.` namespace, or an unclosed one, is a problem; other brace text is
    /// literal.
    #[test]
    fn launch_args_take_known_placeholders_only() {
        let (o, problems) = parse(
            r#"
            [launch]
            args = ["-windowed", "-noborder", "-w", "{display.width}", "-h", "{display.height}", '{"a":1}']
            "#,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(
            o.args.as_deref().unwrap_or_default(),
            [
                "-windowed",
                "-noborder",
                "-w",
                "{display.width}",
                "-h",
                "{display.height}",
                r#"{"a":1}"#
            ]
        );
        for bad in ["{display.size}", "-w={display.width"] {
            let (o, problems) = parse(&format!("[launch]\nargs = [\"-w\", \"{bad}\"]\n"));
            let joined = problems.join("\n");
            assert!(
                joined.contains("launch.args") && joined.contains("placeholder"),
                "{bad}: {joined}"
            );
            assert!(o.args.is_none(), "{bad}: a bad list sets nothing");
        }
    }

    #[test]
    fn registry_rows() {
        let (o, problems) = parse(
            r#"
            [[registry]]
            key = 'HKCU\Software\Wine\Direct3D'
            name = "VideoMemorySize"
            type = "sz"
            value = "8192"
            [[registry]]
            key = 'HKEY_LOCAL_MACHINE\Software\X'
            name = "N"
            type = "dword"
            value = "0x10"
            [[registry]]
            key = 'HKU\.Default\Software\X'
            name = "B"
            type = "binary"
            value = "de ad"
            [[registry]]
            key = 'HKCU\Software\X'
            name = "Gone"
            type = "delete"
            "#,
        );
        assert!(problems.is_empty(), "{problems:?}");
        assert_eq!(o.registry.len(), 4);
        assert_eq!(o.registry[1].value.hive, Hive::System);
        assert_eq!(o.registry[1].value.data, Some(RegData::Dword(16)));
        assert_eq!(o.registry[2].value.hive, Hive::UserDefault);
        assert_eq!(
            o.registry[2].value.data,
            Some(RegData::Binary(vec![0xde, 0xad]))
        );
        assert_eq!(o.registry[3].value.data, None);

        let (_, problems) = parse(
            r#"
            [[registry]]
            key = 'HKCU\Software\Wine\Mac Driver'
            name = "RetinaMode"
            type = "sz"
            value = "y"
            [[registry]]
            key = 'Software\X'
            type = "sz"
            value = "x"
            [[registry]]
            key = 'HKCU\Software\X'
            type = "dword"
            value = -1
            "#,
        );
        assert_eq!(problems.len(), 3, "{problems:?}");
        assert!(problems[0].contains("runtime.retina"));
    }

    #[test]
    fn file_edits_stay_inside_the_prefix() {
        let (o, problems) = parse(
            r#"
            [[file_edit]]
            path = "%USERPROFILE%/AppData/LocalLow/Bethesda/FalloutShelter/settings.ini"
            format = "ini"
            section = "Display"
            key = "Fullscreen"
            value = "0"
            [[file_edit]]
            path = "C:/../etc/passwd"
            format = "ini"
            key = "x"
            [[file_edit]]
            path = "/Users/x/a.ini"
            format = "ini"
            key = "x"
            "#,
        );
        assert_eq!(o.files.len(), 1);
        assert_eq!(problems.len(), 2, "{problems:?}");
    }
}
