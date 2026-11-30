//! Service wiring: one module per domain, each owned by one work package (named at the top of
//! each file). `Core` delegates every `CoreApi` method to a function here.
//!
//! Owner: Core (WP-0.3). This root is pre-declared in M0 and no work package edits it; a domain
//! fills in its own `services/<domain>.rs`. A stub returns `crate::not_implemented(what, owner)`,
//! which the CLI turns into exit code 3.
//!
//! Composition happens only in [`sessions`]: it is the single place that composes `wtm-shim`,
//! `wtm-plan` and the supervisor (ARCHITECTURE §3.2). No other service reaches for them.

pub(crate) mod artifacts;
pub(crate) mod catalog;
pub(crate) mod compat;
pub(crate) mod controllers;
pub(crate) mod d3dmetal;
pub(crate) mod diag;
pub(crate) mod export;
pub(crate) mod export_prepare;
pub(crate) mod jobs;
pub(crate) mod learned;
pub(crate) mod library;
pub(crate) mod linux;
pub(crate) mod prefix;
pub(crate) mod sessions;
pub(crate) mod steam;
pub(crate) mod storage;
pub(crate) mod system;
pub(crate) mod uninstall;
pub(crate) mod update;

use crate::events::EventBus;
use crate::jobs::JobManager;
use crate::wiring::{DataRoot, Seams};
use std::sync::Arc;
use wtm_model::{
    CatalogSource, CoreError, LaunchModelDriver, LibraryProvider, LinuxRunner, PrefixProcesses,
    SecretStore, SteamAuth, SteamClientHost, UpdateSource,
};

/// What every service gets: the event bus, the job manager, the data root and the injected seams
/// (`wiring::Seams`, filled by `CoreConfig`). A service reaches a seam through the accessors
/// below, which fail `not_implemented(<what>, <owner WP>)` while the slot is empty. Cloning is
/// cheap (shared handles), for job bodies that outlive the call.
#[derive(Clone)]
pub(crate) struct Services {
    pub(crate) bus: Arc<EventBus>,
    pub(crate) jobs: JobManager,
    pub(crate) root: DataRoot,
    pub(crate) seams: Seams,
}

/// The owner named when a seam is not wired yet.
fn missing(what: &'static str, owner: &'static str) -> CoreError {
    crate::not_implemented(format!("{what} (not wired)"), owner)
}

#[allow(dead_code)] // each accessor is used once its service lands
impl Services {
    pub(crate) fn prefix_processes(&self) -> Result<Arc<dyn PrefixProcesses>, CoreError> {
        self.seams
            .prefix_processes
            .clone()
            .ok_or_else(|| missing("PrefixProcesses (the supervisor)", "WP-1.5"))
    }

    pub(crate) fn launch_driver(&self) -> Result<Arc<dyn LaunchModelDriver>, CoreError> {
        self.seams
            .launch_driver
            .clone()
            .ok_or_else(|| missing("LaunchModelDriver", "WP-1.5"))
    }

    pub(crate) fn steam_auth(&self) -> Result<Arc<dyn SteamAuth>, CoreError> {
        self.seams
            .steam_auth
            .clone()
            .ok_or_else(|| missing("SteamAuth", "WP-1.8a"))
    }

    pub(crate) fn library(&self) -> Result<Arc<dyn LibraryProvider>, CoreError> {
        self.seams
            .library
            .clone()
            .ok_or_else(|| missing("LibraryProvider", "WP-1.8a"))
    }

    pub(crate) fn steam_client(&self) -> Result<Arc<dyn SteamClientHost>, CoreError> {
        self.seams
            .steam_client
            .clone()
            .ok_or_else(|| missing("SteamClientHost", "WP-1.8b"))
    }

    pub(crate) fn secrets(&self) -> Result<Arc<dyn SecretStore>, CoreError> {
        self.seams
            .secrets
            .clone()
            .ok_or_else(|| missing("SecretStore", "WP-1.8a"))
    }

    pub(crate) fn catalog_source(&self) -> Result<Arc<dyn CatalogSource>, CoreError> {
        self.seams
            .catalog_source
            .clone()
            .ok_or_else(|| missing("CatalogSource", "WP-0.5"))
    }

    pub(crate) fn update_source(&self) -> Result<Arc<dyn UpdateSource>, CoreError> {
        self.seams
            .update_source
            .clone()
            .ok_or_else(|| missing("UpdateSource", "WP-3.8"))
    }

    pub(crate) fn linux_runner(&self) -> Result<Arc<dyn LinuxRunner>, CoreError> {
        self.seams
            .linux_runner
            .clone()
            .ok_or_else(|| missing("LinuxRunner", "WP-4.6"))
    }
}

#[cfg(test)]
impl Services {
    /// Services over a throwaway data root with `seams` injected.
    pub(crate) fn for_tests(seams: Seams) -> Services {
        let bus = EventBus::new();
        Services {
            jobs: JobManager::new(bus.clone()),
            bus,
            root: DataRoot::custom(std::env::temp_dir().join("wintomac-core-services-test")),
            seams,
        }
    }
}

/// A stub's error, naming the command and the owning work package.
macro_rules! stub {
    ($what:expr) => {
        Err($crate::not_implemented($what, OWNER))
    };
}
pub(crate) use stub;

#[cfg(test)]
mod tests {
    use super::*;

    /// An empty slot names the WP that fills it; an injected implementation is what the services
    /// get (the testkit fakes in tests, the product ones from WP-1.10 on).
    #[tokio::test]
    async fn services_reach_injected_seams_and_name_the_owner_of_an_empty_one() {
        let s = Services::for_tests(Seams::new());
        let e = s.prefix_processes().err().unwrap();
        assert!(crate::is_not_implemented(&e));
        assert!(
            e.detail.as_deref().unwrap_or("").contains("WP-1.5"),
            "{e:?}"
        );
        let secrets: Arc<dyn SecretStore> = Arc::new(wtm_testkit::fakes::FakeSecretStore::new());
        let s = Services::for_tests(Seams::new().with_secrets(secrets.clone()));
        assert!(Arc::ptr_eq(&s.secrets().unwrap(), &secrets));
    }
}
