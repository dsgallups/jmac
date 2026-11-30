//! Template identity, revision, place and deadlines (ARCHITECTURE §9.1).
//!
//! One template per (runtime digest, template revision): `templates/tmpl-<rt8>-r<rev>/`, holding
//! `pfx/`, `validation.toml` (the `ValidationReport`) and `wintomac-prefix.toml` (the commit
//! marker, written last). Building one is `wtm_prefix::template::build_template`.

use crate::error::RuntimeError;
use std::path::{Path, PathBuf};
use std::time::Duration;
use wtm_model::{ArtifactRef, RuntimeSpec, TemplateId};

/// The template profile revision (`profile_rev`, §9.1 step 3). Bump it whenever the profile or
/// the canary set changes: a new revision is a new template, and prefixes keep the one they were
/// cloned from.
///
/// - 1: AeDebug, `winemenubuilder.exe`, `Left/RightOptionIsAlt`, real user folders.
/// - 2: the rest of §11.4's `Global` native-feel defaults written out (`Left/RightCommandIsCtrl`,
///   `RetinaMode`, `LogPixels`).
/// - 3: wine-mono's support package registered after `wineboot -i` (`regsvr32 mscoree.dll`), so
///   the .NET Framework and XNA setup keys exist (WP-3.3; contract-changes "WP-3.4" item 5).
/// - 4: AeDebug `Auto=1` (Wine's default) in both registry views, still no debugger, and
///   `winedbg.exe` disabled in the prefix's own DLL overrides: with `Auto=0` a crashing program
///   that has `user32` loaded showed Wine's "Exception raised … Do you wish to debug it?" prompt
///   and waited for an answer (contract-changes "M4: follow-up, Wine's crash prompt").
///
/// A prefix of an older revision is brought up to this one at its next launch
/// (`wtm_prefix::profile::upgrade`, M4 WP-4.7 task 10), so a bump never needs a reset; each
/// revision's registry values and Wine steps are listed in `wtm_prefix::profile`, which must
/// change with this number. A bump is a new template id (`tmpl-<rt8>-r<rev>`), so each runtime's
/// template is built again the next time one is needed (a new prefix, `template build`,
/// onboarding); the older revision's directory is left where it is.
pub const TEMPLATE_REV: u32 = 4;

/// One deadline for the `BuildTemplate` steps that run Wine together (`wineboot -i` and the
/// canaries, §9.1); a kept template's validation of new canaries gets the same.
pub const BUILD_DEADLINE: Duration = Duration::from_secs(180);

/// The media pre-warm probe's deadline (§9.1 "Media pre-warm").
pub const PREWARM_DEADLINE: Duration = Duration::from_secs(120);

/// The `ValidationReport` file beside the template's `pfx/`.
pub const VALIDATION_FILE: &str = "validation.toml";

/// `tmpl-<rt8>-r<TEMPLATE_REV>` for a runtime.
pub fn template_id(runtime: &ArtifactRef) -> TemplateId {
    TemplateId::for_runtime(runtime, TEMPLATE_REV)
}

/// `<data>/templates`.
pub fn templates_dir(data: &Path) -> PathBuf {
    data.join("templates")
}

/// `<data>/templates/<id>`.
pub fn template_dir(data: &Path, id: &TemplateId) -> PathBuf {
    templates_dir(data).join(id.to_string())
}

/// The longest path of a runtime's `kernel32.dll` that Wine boots from (CCR-3.6-5;
/// contract-changes "WP-3.6" item 11): 251 characters boot, 252 do not (`wineboot -i`: `could not
/// load kernel32.dll, status c0000135`), measured on 2026-11-04. That 252 plus the 8 of `\??\unix`
/// is `MAX_PATH` is an inference.
pub const MAX_KERNEL32_PATH: usize = 251;

/// The longest builtin DLL file name the catalog's runtimes ship (55 characters, contract-changes
/// "WP-3.6" item 11). A DLL beside `kernel32.dll` whose path passes [`MAX_KERNEL32_PATH`] does not
/// stop the boot; it fails later, in a game that loads it [I].
pub const LONGEST_DLL_NAME: usize = 55;

/// Where runtime `spec`'s 64-bit `kernel32.dll` lands under the data root `data`.
pub fn kernel32_path(data: &Path, spec: &RuntimeSpec) -> PathBuf {
    crate::trees::store_path(data, &spec.artifact)
        .join(spec.layout.root.as_str())
        .join(spec.layout.lib_wine.as_str())
        .join("x86_64-windows")
        .join("kernel32.dll")
}

/// How deep a data root is for one runtime (CCR-3.6-5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Depth {
    /// Every builtin DLL's path fits.
    Fits,
    /// `kernel32.dll` fits, so Wine boots, but the longest-named DLL beside it would not [I].
    Tight { len: usize },
    /// `kernel32.dll` does not fit: Wine cannot boot from this root.
    TooDeep { len: usize },
}

/// [`Depth`] of `data` for runtime `spec`, from the path length alone (nothing is read).
pub fn depth(data: &Path, spec: &RuntimeSpec) -> Depth {
    let len = kernel32_path(data, spec).as_os_str().len();
    let longest = len - "kernel32.dll".len() + LONGEST_DLL_NAME;
    if len > MAX_KERNEL32_PATH {
        Depth::TooDeep { len }
    } else if longest > MAX_KERNEL32_PATH {
        Depth::Tight { len }
    } else {
        Depth::Fits
    }
}

/// Refuses, by name, a data root Wine cannot boot `spec` from (`BuildTemplate`'s first check).
pub fn require_shallow_root(data: &Path, spec: &RuntimeSpec) -> Result<(), RuntimeError> {
    match depth(data, spec) {
        Depth::TooDeep { len } => Err(RuntimeError::DataRootTooDeep {
            id: spec.artifact.id.to_string(),
            path: kernel32_path(data, spec),
            len,
            max: MAX_KERNEL32_PATH,
        }),
        Depth::Fits | Depth::Tight { .. } => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wtm_model::{ArtifactId, Digest};

    #[test]
    fn template_ids_and_paths_follow_section_5() {
        let r = ArtifactRef {
            id: ArtifactId::new("runtime/sikarugir-11.0_1").unwrap(),
            version: "11.0_1".into(),
            sha256: Digest::parse_hex(
                "67e29fb3d74f363af39c69ba11f9b13a79812c5db07cf4748672658e4a200a0e",
            )
            .unwrap(),
        };
        let id = template_id(&r);
        assert_eq!(id.to_string(), format!("tmpl-67e29fb3-r{TEMPLATE_REV}"));
        assert_eq!(
            template_dir(Path::new("/d"), &id),
            Path::new("/d/templates").join(id.to_string())
        );
    }

    fn sik(c: &wtm_model::catalog::Catalog) -> RuntimeSpec {
        c.runtime_specs()
            .into_iter()
            .find(|s| s.artifact.id.as_str() == "runtime/sikarugir-11.0_1")
            .unwrap()
    }

    /// CCR-3.6-5: a root that puts `kernel32.dll` past 251 characters is refused by name; one
    /// within it whose longest DLL would not fit is `Tight`; today's production root fits.
    #[test]
    fn a_data_root_too_deep_for_wine_is_refused_by_name() {
        let c = wtm_catalog::compiled().unwrap().catalog().clone();
        let spec = sik(&c);
        let prod = Path::new("/Users/someone/Library/Application Support/jmac");
        assert_eq!(depth(prod, &spec), Depth::Fits);
        require_shallow_root(prod, &spec).unwrap();
        let base = kernel32_path(Path::new("/"), &spec).as_os_str().len() - 1;
        // A root of n characters ("/" + n-1) puts kernel32.dll at base + n.
        let root = |n: usize| PathBuf::from(format!("/{}", "a".repeat(n - 1)));
        let at = |len: usize| root(len - base - 1);
        assert_eq!(kernel32_path(&at(251), &spec).as_os_str().len(), 251);
        assert!(matches!(depth(&at(251), &spec), Depth::Tight { len: 251 }));
        require_shallow_root(&at(251), &spec).unwrap();
        assert_eq!(depth(&at(252), &spec), Depth::TooDeep { len: 252 });
        let e = require_shallow_root(&at(252), &spec).unwrap_err();
        let msg = e.to_string();
        assert!(
            msg.contains("too deep for Wine") && msg.contains("252"),
            "{msg}"
        );
        assert_eq!(
            wtm_model::CoreError::from(e).kind,
            wtm_model::ErrorKind::InvalidInput
        );
        let fits = 251 - LONGEST_DLL_NAME + "kernel32.dll".len();
        assert_eq!(depth(&at(fits), &spec), Depth::Fits);
        assert!(matches!(depth(&at(fits + 1), &spec), Depth::Tight { .. }));
    }
}
