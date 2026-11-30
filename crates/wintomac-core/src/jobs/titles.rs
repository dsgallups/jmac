//! Plain words for jobs and their steps (contract-changes "M4.5: polish" item 1).
//!
//! The core labels jobs and steps as it names things (`Installing runtime/sikarugir-11.0_1`,
//! `template`): the CLI prints that, and the journal and the logs keep it. The app's job rows
//! (`/downloads`, `/welcome`) and notifications show titles instead: an artifact by its catalog
//! name (`name` in `catalog/*.toml`), a game by its title, a step in a few plain words, never an
//! id or a path. A step this module has no words for gets none: the row then shows only
//! "Step 2 of 5".

use wtm_model::{ArtifactId, JobKindTag};

/// An artifact as a person reads it: the catalog's `name` (`DXMT 0.80`), else the id's name part
/// (`dxmt-0.80`, for an artifact the catalog does not list).
pub(crate) fn artifact(id: &ArtifactId) -> String {
    wtm_catalog::compiled()
        .ok()
        .and_then(|c| c.catalog().artifact_name(id).map(str::to_owned))
        .unwrap_or_else(|| id.name().to_owned())
}

/// The plain words of the step `label` of a job of `kind` (`None` when the job is unknown), or
/// an empty string when there are none.
pub(crate) fn step(kind: Option<JobKindTag>, label: &str) -> String {
    // An install step names the artifact it installs (onboarding, Verify All).
    if label.contains('/')
        && let Ok(id) = ArtifactId::new(label)
    {
        return artifact(&id);
    }
    match kind {
        // A graphics check's steps are its cases (`d3d11-triangle`).
        Some(JobKindTag::RunCanaries) => return "Checking graphics".into(),
        // A benchmark's are `<case> setup` and `<case> <run>`.
        Some(JobKindTag::Bench) => return "Measuring frame times".into(),
        _ => {}
    }
    if label.starts_with("client package ") {
        return "Downloading Steam".into();
    }
    let words = match label {
        // An artifact's install transaction (`wtm-fetch`).
        "reserve" => "Making room",
        "fetch" | "download" => "Downloading",
        "verify" | "post-verify" => "Checking files",
        "pre-scan" => "Checking the download",
        "extract" => "Unpacking",
        "commit" => "Finishing",
        "prepare" => "Preparing",
        // Onboarding and the template build.
        "template" => "Preparing the game engine",
        "media pre-warm" => "Preparing video playback",
        "canaries" => "Checking graphics",
        "runtime facts" => "Checking the game engine",
        // A Steam install (`steam/web.rs` `INSTALL_STEPS`), adoption and the library refresh.
        "scan" => "Checking the game",
        "acf" => "Adding the game to Steam",
        "settings" => "Applying settings",
        "dependencies" => "Installing what the game needs",
        "match" => "Finding your games",
        "library" => "Reading your Steam library",
        "store" => "Reading store details",
        // The Steam client's setup.
        "client packages" => "Downloading Steam",
        "SteamSetup.exe /S" => "Installing Steam",
        "first client start (pinned)" => "Starting Steam for the first time",
        // A Windows installer (`library/installer.rs`).
        "prefix" => "Getting ready",
        "installer" => "Running the installer",
        // A reset, a diagnostics report, freeing space.
        "reset" => "Resetting",
        "doctor" => "Checking this Mac",
        "collect" => "Collecting logs",
        "write" => "Writing the report",
        "archives" => "Clearing downloads",
        "snapshots" => "Clearing restore points",
        "caches" => "Clearing caches",
        "logs" => "Clearing logs",
        // The D3DMetal import (`wtm-render` `d3dmetal::import::STEPS`).
        "hash" => "Checking the download",
        "mount" => "Opening the disk image",
        "check" => "Checking Apple's signature",
        "copy" => "Copying D3DMetal",
        _ => "",
    };
    words.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The catalog's names, and the id's name part for an artifact it does not list.
    #[test]
    fn titles_name_artifacts_by_the_catalog() {
        let id = |s: &str| ArtifactId::new(s).unwrap();
        assert_eq!(
            artifact(&id("runtime/sikarugir-11.0_1")),
            "Sikarugir 11.0 engine"
        );
        assert_eq!(
            artifact(&id("component/steamsetup-20240520")),
            "Valve's Steam installer"
        );
        assert_eq!(artifact(&id("renderer/dxmt-0.80")), "DXMT 0.80");
        assert_eq!(artifact(&id("renderer/not-in-it-1.0")), "not-in-it-1.0");
    }

    /// A step is plain words or nothing: never its key, an id or a path.
    #[test]
    fn titles_give_steps_plain_words_or_none() {
        assert_eq!(
            step(None, "runtime/sikarugir-11.0_1"),
            "Sikarugir 11.0 engine"
        );
        assert_eq!(
            step(Some(JobKindTag::Onboard), "component/steamsetup-20240520"),
            "Valve's Steam installer"
        );
        assert_eq!(
            step(Some(JobKindTag::Onboard), "template"),
            "Preparing the game engine"
        );
        assert_eq!(
            step(Some(JobKindTag::Onboard), "canaries"),
            "Checking graphics"
        );
        assert_eq!(
            step(Some(JobKindTag::RunCanaries), "d3d11-triangle"),
            "Checking graphics"
        );
        assert_eq!(
            step(
                Some(JobKindTag::SteamProvisionClient),
                "client package bins_osx.zip"
            ),
            "Downloading Steam"
        );
        assert_eq!(
            step(Some(JobKindTag::SteamInstall), "acf"),
            "Adding the game to Steam"
        );
        assert_eq!(step(Some(JobKindTag::ScanGame), "some new step"), "");
        for label in [
            "reserve",
            "fetch",
            "verify",
            "pre-scan",
            "extract",
            "post-verify",
            "commit",
            "prepare",
            "template",
            "media pre-warm",
            "canaries",
            "scan",
            "download",
            "acf",
            "settings",
            "dependencies",
            "match",
            "library",
            "store",
            "prefix",
            "installer",
            "reset",
            "doctor",
            "collect",
            "write",
            "archives",
            "snapshots",
            "caches",
            "logs",
            "hash",
            "mount",
            "check",
            "copy",
            "client packages",
            "SteamSetup.exe /S",
            "first client start (pinned)",
            "runtime facts",
        ] {
            let words = step(Some(JobKindTag::InstallArtifact), label);
            assert!(!words.is_empty(), "{label} has words");
            assert_ne!(words, label, "{label} is not shown as its key");
            let lower = words.to_lowercase();
            assert!(
                !lower.contains("prefix") && !lower.contains("wine") && !words.contains('/'),
                "{label}: {words}"
            );
        }
    }
}
