//! A scripted [`Probe`] for the crate's tests.

use crate::flood::Flood;
use crate::probe::{DisplayInfo, MacInfo, Probe};
use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

#[derive(Debug, Clone)]
pub(crate) struct FakeProbe {
    pub(crate) macos: Result<MacInfo, String>,
    pub(crate) rosetta: bool,
    pub(crate) fs: String,
    pub(crate) free: u64,
    pub(crate) locked: bool,
    pub(crate) displays: Vec<DisplayInfo>,
    pub(crate) images: Vec<(u32, String)>,
    pub(crate) live: BTreeMap<u32, String>,
    /// pid → process group.
    pub(crate) groups: BTreeMap<u32, i32>,
    pub(crate) cwds: Vec<(u32, String)>,
    pub(crate) floods: Vec<Flood>,
}

impl Default for FakeProbe {
    fn default() -> FakeProbe {
        FakeProbe {
            macos: Ok(MacInfo {
                version: "26.6.2".into(),
                build: "25G83".into(),
            }),
            rosetta: true,
            fs: "apfs".into(),
            free: 200 << 30,
            locked: false,
            displays: vec![DisplayInfo {
                name: "Color LCD".into(),
                resolution: "1728 x 1117 @ 120.00Hz".into(),
                main: true,
            }],
            images: Vec::new(),
            live: BTreeMap::new(),
            groups: BTreeMap::new(),
            cwds: Vec::new(),
            floods: Vec::new(),
        }
    }
}

impl Probe for FakeProbe {
    fn macos(&self) -> Result<MacInfo, String> {
        self.macos.clone()
    }
    fn rosetta(&self) -> crate::rosetta::Verdict {
        let state = if self.rosetta {
            crate::rosetta::State::Installed
        } else {
            crate::rosetta::State::Missing
        };
        crate::rosetta::Verdict {
            state,
            detail: "the fake probe".into(),
        }
    }
    fn fs_type(&self, _: &Path) -> Result<String, String> {
        Ok(self.fs.clone())
    }
    fn free_bytes(&self, _: &Path) -> Result<u64, String> {
        Ok(self.free)
    }
    fn screen_locked(&self) -> Result<bool, String> {
        Ok(self.locked)
    }
    fn displays(&self) -> Result<Vec<DisplayInfo>, String> {
        Ok(self.displays.clone())
    }
    fn images(&self) -> Result<Vec<(u32, String)>, String> {
        Ok(self.images.clone())
    }
    fn cwds(&self) -> Result<Vec<(u32, String)>, String> {
        Ok(self.cwds.clone())
    }
    fn processes(&self) -> Result<BTreeMap<u32, String>, String> {
        Ok(self.live.clone())
    }
    fn process_groups(&self) -> Result<BTreeMap<u32, i32>, String> {
        Ok(self.groups.clone())
    }
    fn floods(&self, _: Duration) -> Result<Vec<Flood>, String> {
        Ok(self.floods.clone())
    }
}

/// Writes a minimal `wintomac-prefix.toml` and `pfx/drive_c/windows/system32` under `dir`.
pub(crate) fn write_prefix(dir: &Path, id: &str) {
    std::fs::create_dir_all(dir.join("pfx/drive_c/windows/system32")).unwrap();
    std::fs::write(
        dir.join("wintomac-prefix.toml"),
        format!("schema = 1\nid = \"{id}\"\nrole = \"game\"\n"),
    )
    .unwrap();
}
