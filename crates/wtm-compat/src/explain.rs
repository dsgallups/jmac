//! Flat views of a configuration: every effective value as `(key, value, layer, origin)`, and the
//! same keys for what one layer sets. Keys are the recipe file's own (`runtime.sync`,
//! `graphics.d3d11`, `env.DXVK_HUD`), so "Why?" points at the key an author writes; values use the
//! CLI spellings (`key()` methods, `true`/`false`, comma-joined lists).

use crate::overlay::Overlay;
use wtm_model::{
    DrivePolicyPref, EffectiveConfig, ExportLaunch, FileEdit, Layer, Origin, RegData, RegOp,
    SteamLaunch, UserDirPolicy, VendorOverride, VulkanDriverPref,
};

/// One effective value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValueRow {
    pub key: String,
    pub value: String,
    pub layer: Layer,
    pub origin: Origin,
}

/// Keys whose value is merged from several layers into one `Effective` (`runtime.lane` with
/// `runtime.pin`; the `[launch]` fields): their layer is that of the highest contributing field.
pub fn is_composite(key: &str) -> bool {
    key == "runtime.lane" || key == "runtime.pin" || key.starts_with("launch.")
}

/// The text of an unset environment variable or a deleted value.
pub const UNSET: &str = "(unset)";

fn b(v: bool) -> String {
    v.to_string()
}

fn drives(d: DrivePolicyPref) -> String {
    match d {
        DrivePolicyPref::Scoped => "scoped",
        DrivePolicyPref::Open => "open",
    }
    .to_owned()
}

fn user_dirs(u: &UserDirPolicy) -> String {
    match u {
        UserDirPolicy::RealDirs => "real".to_owned(),
        UserDirPolicy::LinkedToHome { which } => format!(
            "linked:{}",
            which
                .iter()
                .map(|d| format!("{d:?}").to_ascii_lowercase())
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

fn vulkan(v: VulkanDriverPref) -> String {
    match v {
        VulkanDriverPref::Moltenvk => "moltenvk",
        VulkanDriverPref::MoltenvkFork => "moltenvk-fork",
        VulkanDriverPref::Kosmickrisp => "kosmickrisp",
    }
    .to_owned()
}

fn vendor(v: &VendorOverride) -> String {
    match &v.device_id {
        Some(d) => format!("{}:{d}", v.vendor_id),
        None => v.vendor_id.clone(),
    }
}

fn steam(s: SteamLaunch) -> String {
    match s {
        SteamLaunch::Direct => "direct",
        SteamLaunch::Applaunch => "applaunch",
    }
    .to_owned()
}

fn export(e: ExportLaunch) -> String {
    match e {
        ExportLaunch::Exec => "exec",
        ExportLaunch::Spawn => "spawn",
    }
    .to_owned()
}

fn reg_key(op: &RegOp) -> String {
    format!("registry.{}\\{}\\{}", op.hive.root(), op.key, op.value)
}

fn reg_value(op: &RegOp) -> String {
    match &op.data {
        None => UNSET.to_owned(),
        Some(RegData::Sz(s)) => format!("sz:{s}"),
        Some(RegData::ExpandSz(s)) => format!("expand_sz:{s}"),
        Some(RegData::MultiSz(v)) => format!("multi_sz:{}", v.join(",")),
        Some(RegData::Dword(n)) => format!("dword:{n}"),
        Some(RegData::Qword(n)) => format!("qword:{n}"),
        Some(RegData::Binary(bytes)) => format!(
            "binary:{}",
            bytes.iter().map(|x| format!("{x:02x}")).collect::<String>()
        ),
    }
}

fn file_key(f: &FileEdit) -> String {
    format!(
        "file_edit.{}#{}#{}",
        f.path,
        f.section.as_deref().unwrap_or(""),
        f.key
    )
}

fn file_value(f: &FileEdit) -> String {
    f.value.clone().unwrap_or_else(|| UNSET.to_owned())
}

fn ms_as_s(ms: u64) -> String {
    (ms / 1000).to_string()
}

/// Every effective value of `c`, in a fixed order.
pub fn values(c: &EffectiveConfig) -> Vec<ValueRow> {
    let mut out = Vec::new();
    let mut row = |key: String, value: String, layer: &Layer, origin: &Origin| {
        out.push(ValueRow {
            key,
            value,
            layer: layer.clone(),
            origin: origin.clone(),
        });
    };
    macro_rules! eff {
        ($key:expr, $e:expr, $f:expr) => {{
            let e = &$e;
            row($key.to_string(), $f(&e.value), &e.layer, &e.origin);
        }};
    }
    eff!("runtime.lane", c.lane, |v: &wtm_model::LanePreference| v
        .lane
        .to_string());
    eff!("runtime.pin", c.lane, |v: &wtm_model::LanePreference| v
        .runtime
        .as_ref()
        .map_or_else(|| "none".to_owned(), ToString::to_string));
    eff!("runtime.sync", c.sync, |v: &wtm_model::SyncMode| v
        .key()
        .to_owned());
    let nf = &c.native_feel;
    eff!("runtime.retina", nf.retina, |v: &bool| b(*v));
    eff!("runtime.dpi", nf.log_pixels, |v: &u32| v.to_string());
    eff!("runtime.advertise_avx", nf.advertise_avx, |v: &bool| b(*v));
    eff!(
        "runtime.needs_steam_client",
        c.needs_steam_client,
        |v: &bool| b(*v)
    );
    eff!("runtime.drives", c.drives, |v: &DrivePolicyPref| drives(*v));
    eff!("runtime.user_dirs", c.user_dirs, user_dirs);
    let g = &c.graphics;
    for (api, chain) in &g.chains {
        eff!(format!("graphics.{}", api.as_str()), chain, |v: &Vec<
            wtm_model::RendererId,
        >| v
            .iter()
            .map(|r| r.as_str())
            .collect::<Vec<_>>()
            .join(","));
    }
    eff!("graphics.api_switch", g.api_switch, |v: &Vec<String>| v
        .join(","));
    eff!(
        "graphics.vulkan_driver",
        g.vulkan_driver,
        |v: &VulkanDriverPref| vulkan(*v)
    );
    eff!(
        "graphics.vendor_override",
        g.vendor_override,
        |v: &Option<VendorOverride>| v.as_ref().map_or_else(|| "none".to_owned(), vendor)
    );
    eff!("graphics.experimental_ok", g.experimental_ok, |v: &bool| b(
        *v
    ));
    eff!("graphics.metalfx_spatial", g.metalfx, |v: &bool| b(*v));
    eff!("graphics.max_fps", g.max_fps, |v: &Option<u32>| v
        .map_or_else(|| "none".to_owned(), |n| n.to_string()));
    eff!("graphics.hud", nf.hud, |v: &bool| b(*v));
    eff!("input.option_is_alt", nf.option_is_alt, |v: &bool| b(*v));
    eff!("input.command_is_ctrl", nf.command_is_ctrl, |v: &bool| b(
        *v
    ));
    // M4 contracts A3, E9: printed only once a layer sets it.
    if let Some(on) = nf.cursor_clipping.value {
        row(
            "input.cursor_clipping".to_owned(),
            b(on),
            &nf.cursor_clipping.layer,
            &nf.cursor_clipping.origin,
        );
    }
    for e in &c.env {
        eff!(
            format!("env.{}", e.value.key),
            e,
            |v: &wtm_model::EnvSetting| v.value.clone().unwrap_or_else(|| UNSET.to_owned())
        );
    }
    for d in &c.dll_overrides {
        eff!(
            format!("dll_overrides.{}", d.value.name),
            d,
            |v: &wtm_model::DllOverride| v.mode.as_str().to_owned()
        );
    }
    for r in &c.registry {
        eff!(reg_key(&r.value), r, reg_value);
    }
    for f in &c.files {
        eff!(file_key(&f.value), f, file_value);
    }
    eff!("winetricks.verbs", c.winetricks, |v: &Vec<String>| v
        .join(","));
    let l = &c.launch;
    eff!("launch.args", l, |v: &wtm_model::LaunchArgs| v
        .args
        .join(" "));
    for (from, to) in &l.value.replace_exe {
        row(
            format!("launch.replace_exe.{from}"),
            to.clone(),
            &l.layer,
            &l.origin,
        );
    }
    if let Some(w) = &l.value.working_dir {
        row("launch.working_dir".into(), w.clone(), &l.layer, &l.origin);
    }
    if let Some(t) = l.value.first_window_timeout {
        row(
            "launch.first_window_timeout_s".into(),
            ms_as_s(t.0),
            &l.layer,
            &l.origin,
        );
    }
    eff!("steam.launch", c.steam_launch, |v: &SteamLaunch| steam(*v));
    eff!("export.launch", c.export_launch, |v: &ExportLaunch| export(
        *v
    ));
    out
}

/// The keys one layer sets and their values, as [`values`] spells them. Env sugar appears under
/// its variable (`env.D3DM_SUPPORT_DXR`); `graphics.dxmt_conf` and `graphics.d3dmetal.esync_hint`
/// become environment values only when resolved (they merge across layers or depend on the
/// renderer), so they are not listed.
pub fn overlay_values(o: &Overlay) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut put = |k: &str, v: String| out.push((k.to_owned(), v));
    if let Some(l) = &o.lane {
        put("runtime.lane", l.to_string());
    }
    if o.lane.is_some() || o.runtime_pin.is_some() {
        put(
            "runtime.pin",
            o.runtime_pin
                .as_ref()
                .map_or_else(|| "none".to_owned(), ToString::to_string),
        );
    }
    if let Some(v) = o.sync {
        put("runtime.sync", v.key().to_owned());
    }
    if let Some(v) = o.retina {
        put("runtime.retina", b(v));
    }
    if let Some(v) = o.dpi {
        put("runtime.dpi", v.to_string());
    }
    if let Some(v) = o.advertise_avx {
        put("runtime.advertise_avx", b(v));
    }
    if let Some(v) = o.needs_steam_client {
        put("runtime.needs_steam_client", b(v));
    }
    if let Some(v) = o.drives {
        put("runtime.drives", drives(v));
    }
    if let Some(v) = &o.user_dirs {
        put("runtime.user_dirs", user_dirs(v));
    }
    for (api, chain) in &o.chains {
        put(
            &format!("graphics.{}", api.as_str()),
            chain
                .iter()
                .map(|r| r.as_str())
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    if let Some(v) = &o.api_switch {
        put("graphics.api_switch", v.join(","));
    }
    if let Some(v) = o.vulkan_driver {
        put("graphics.vulkan_driver", vulkan(v));
    }
    if let Some(v) = &o.vendor_override {
        put("graphics.vendor_override", vendor(v));
    }
    if let Some(v) = o.experimental_ok {
        put("graphics.experimental_ok", b(v));
    }
    if let Some(v) = o.metalfx {
        put("graphics.metalfx_spatial", b(v));
    }
    if let Some(v) = o.max_fps {
        put(
            "graphics.max_fps",
            if v == 0 {
                "none".to_owned()
            } else {
                v.to_string()
            },
        );
    }
    if let Some(v) = o.hud {
        put("graphics.hud", b(v));
    }
    if let Some(v) = o.option_is_alt {
        put("input.option_is_alt", b(v));
    }
    if let Some(v) = o.command_is_ctrl {
        put("input.command_is_ctrl", b(v));
    }
    if let Some(v) = o.cursor_clipping {
        put("input.cursor_clipping", b(v));
    }
    for (k, v) in &o.env {
        put(
            &format!("env.{k}"),
            v.value.clone().unwrap_or_else(|| UNSET.to_owned()),
        );
    }
    for (name, mode) in &o.dll_overrides {
        put(&format!("dll_overrides.{name}"), mode.as_str().to_owned());
    }
    for r in &o.registry {
        put(&reg_key(&r.value), reg_value(&r.value));
    }
    for f in &o.files {
        put(&file_key(&f.value), file_value(&f.value));
    }
    if let Some(v) = &o.winetricks {
        put("winetricks.verbs", v.join(","));
    }
    if let Some(v) = &o.args {
        put("launch.args", v.join(" "));
    }
    for (from, to) in &o.replace_exe {
        put(&format!("launch.replace_exe.{from}"), to.clone());
    }
    if let Some(v) = &o.working_dir {
        put("launch.working_dir", v.clone());
    }
    if let Some(v) = o.first_window_timeout {
        put("launch.first_window_timeout_s", ms_as_s(v.0));
    }
    if let Some(v) = o.steam_launch {
        put("steam.launch", steam(v));
    }
    if let Some(v) = o.export_launch {
        put("export.launch", export(v));
    }
    out
}
