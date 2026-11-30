//! `prefix_ops`: the prefix's desired state for this launch (ARCHITECTURE §9.2, §11.4).
//!
//! The list is the *whole* desired state relative to the prefix's template, not a diff against
//! what the prefix last applied: `reconcile()` (WP-1.2) diffs it against `AppliedState` and the
//! `OverlayManifest`, applies only what changed, records the list as the new `AppliedState`, and
//! **undoes** an applied op that the list drops (a registry value goes back to the template
//! profile's, a link is reverted). So an op that is already applied stays in the list, or the
//! next reconcile would undo it. The default path (Sikarugir, `EnvPrepend`, `Global` settings)
//! has an empty list and no pre-launch Wine round trip (§11.5).
//!
//! - **Links:** the chosen `PrefixLink` renderer's links (WineMetalGL, cnc-ddraw, native DXVK),
//!   plus the GL module's under wined3d-GL (R30, `pacing.rs`). A link in the overlay manifest
//!   that this launch does not use and that no applied op made (reconcile reverts those itself)
//!   is unlinked, so renderer switches are safe.
//! - **Seeds:** the config file each of those links declares (`DllLinkSpec::config`: cnc-ddraw's
//!   `ddraw.ini` beside its DLL, borderless fullscreen by default), right after the links. When a
//!   launch no longer wants it, reconcile removes it if it is still the product's.
//! - **Registry:** the native-feel keys (`RetinaMode`, `LogPixels`, Option/Command mapping, and
//!   `UseConfinementCursorClipping` once a layer sets `input.cursor_clipping`) when
//!   a layer above `Global` sets them (the template profile writes the `Global` values, and a
//!   dropped value returns to them), plus the config's registry ops. In the shared Steam prefix
//!   these are the per-launch deltas (§9.6: the Mac Driver reads them once per process), which
//!   reconcile applies through `OnlineRegExe` while the client's server runs, and undoes at the
//!   next launch that does not want them.
//! - **Files** from the config, **user folders** when the policy differs, and the **drive** the
//!   program's DOS path needs (`program.rs`; never in the Steam prefix).

use crate::chain::Accepted;
use wtm_model::{
    DllLink, Effective, EffectiveConfig, Hive, InstallStrategy, InstalledPrefix, Layer, PrefixOp,
    RegData, RegOp, SeedFile,
};

const MAC_DRIVER: &str = "Software\\Wine\\Mac Driver";
const DESKTOP: &str = "Control Panel\\Desktop";

fn yn(b: bool) -> RegData {
    RegData::Sz(if b { "y" } else { "n" }.to_owned())
}

fn reg(key: &str, value: &str, data: RegData) -> RegOp {
    RegOp {
        hive: Hive::User,
        key: key.to_owned(),
        value: value.to_owned(),
        data: Some(data),
    }
}

/// The native-feel registry values with the layer that decided each (§11.4). Retina defaults
/// `LogPixels` to 192 unless a layer set it.
fn native_feel(config: &EffectiveConfig) -> Vec<(RegOp, &Layer)> {
    let nf = &config.native_feel;
    let mut out = vec![(
        reg(MAC_DRIVER, "RetinaMode", yn(nf.retina.value)),
        &nf.retina.layer,
    )];
    let dpi: &Effective<u32> = &nf.log_pixels;
    let (pixels, layer) = if nf.retina.value && dpi.layer == Layer::Global {
        (192, &nf.retina.layer)
    } else {
        (dpi.value, &dpi.layer)
    };
    out.push((reg(DESKTOP, "LogPixels", RegData::Dword(pixels)), layer));
    for side in ["Left", "Right"] {
        out.push((
            reg(
                MAC_DRIVER,
                &format!("{side}OptionIsAlt"),
                yn(nf.option_is_alt.value),
            ),
            &nf.option_is_alt.layer,
        ));
        out.push((
            reg(
                MAC_DRIVER,
                &format!("{side}CommandIsCtrl"),
                yn(nf.command_is_ctrl.value),
            ),
            &nf.command_is_ctrl.layer,
        ));
    }
    // The mouse seam (M4 contracts A3, WP-4.1 task 10): only when a layer sets it; unset by
    // default, so no op and the Mac Driver's own default (M2's knob was not run; row 50 decides).
    if let Some(on) = nf.cursor_clipping.value {
        out.push((
            reg(MAC_DRIVER, "UseConfinementCursorClipping", yn(on)),
            &nf.cursor_clipping.layer,
        ));
    }
    out
}

/// Whether an applied op made the overlay link `name`/`arch` (reconcile reverts those itself
/// when the list drops them).
fn linked_by_an_op(prefix: &InstalledPrefix, l: &wtm_model::OverlayLink) -> bool {
    prefix
        .meta
        .applied
        .ops
        .iter()
        .any(|o| matches!(o, PrefixOp::Link(a) if a.name == l.name && a.arch == l.arch))
}

/// The desired links of the chosen renderer, each with the config file it declares.
fn links(chosen: Option<&Accepted<'_>>) -> Vec<(DllLink, Option<SeedFile>)> {
    let Some(a) = chosen else {
        return Vec::new();
    };
    let (InstallStrategy::PrefixLink { links, .. }, Some(root)) = (&a.choice.strategy, &a.root)
    else {
        return Vec::new();
    };
    links
        .iter()
        .map(|l| (l.resolve(root, None), l.resolve_config(root)))
        .collect()
}

/// The ops of this launch, in a fixed order: unlinks, links, the links' config files, registry,
/// files, user folders, then `extra` (the program's drive). `gl`: the GL module a wined3d-GL
/// launch draws through.
pub(crate) fn prefix_ops(
    config: &EffectiveConfig,
    prefix: &InstalledPrefix,
    chosen: Option<&Accepted<'_>>,
    gl: Option<&Accepted<'_>>,
    extra: Vec<PrefixOp>,
) -> Vec<PrefixOp> {
    let mut ops = Vec::new();
    let mut want = links(chosen);
    for l in links(gl) {
        if !want
            .iter()
            .any(|(w, _)| w.name == l.0.name && w.arch == l.0.arch)
        {
            want.push(l);
        }
    }
    for have in &prefix.meta.overlay.links {
        let wanted = want
            .iter()
            .any(|(l, _)| l.name == have.name && l.arch == have.arch);
        if !wanted && !linked_by_an_op(prefix, have) {
            ops.push(PrefixOp::Unlink {
                name: have.name.clone(),
                arch: have.arch,
            });
        }
    }
    let (want, seeds): (Vec<DllLink>, Vec<Option<SeedFile>>) = want.into_iter().unzip();
    ops.extend(want.into_iter().map(PrefixOp::Link));
    for s in seeds.into_iter().flatten() {
        let op = PrefixOp::Seed(s);
        if !ops.contains(&op) {
            ops.push(op);
        }
    }
    for (r, layer) in native_feel(config) {
        if *layer != Layer::Global {
            ops.push(PrefixOp::Registry(r));
        }
    }
    for r in &config.registry {
        let op = PrefixOp::Registry(r.value.clone());
        if !ops.contains(&op) {
            ops.push(op);
        }
    }
    for f in &config.files {
        let op = PrefixOp::File(f.value.clone());
        if !ops.contains(&op) {
            ops.push(op);
        }
    }
    if config.user_dirs.value != prefix.meta.user_dirs {
        ops.push(PrefixOp::UserDirs {
            policy: config.user_dirs.value.clone(),
        });
    }
    for op in extra {
        if !ops.contains(&op) {
            ops.push(op);
        }
    }
    ops
}
