//! wtm-supervisor: PrefixHost actors, wineserver ownership, sessions, the stop ladder, the
//! sweeper, the outcome classifier, log capture and caps, the HUD parser, and the
//! `WineExec` / `PrefixProcesses` / `LaunchModelDriver` implementations (ARCHITECTURE §7).
//!
//! Owner: Team Supervisor (WP-1.5) (docs/MILESTONES.md). The surface and the decisions this WP
//! took (CC-0R1-3 attribution, log-cap enforcement, the exit-code source, server death) are in
//! `docs/design/interfaces/wtm-supervisor.md`.
//!
//! - [`Supervisor`]: one PrefixHost per prefix with live processes; the only component that
//!   spawns into a prefix (§7.2). It implements `WineExec`, `PrefixProcesses` and
//!   `LaunchModelDriver`; the core's `sessions` service composes it with the shim and the plan.
//! - [`journal`]: the sessions journal and re-adoption data (§7.6).
//! - [`classify`]: the §10.5-ordered outcome classifier over `catalog/signatures.toml`.
//! - [`procs`]: process classes (§7.4 step 9) and attribution (§7.5 step 2).
//! - [`os`]: the OS facilities behind one trait, tool-based until WP-1.4's `wtm-sys` lands.
//! - [`displays`]: the display topology a wineserver started under, and whether it still stands
//!   (§7.2 "Displays").
//! - [`logcap`], [`hud`]: child-log caps (§7.7) and `hud.csv` (capped per session; the steady
//!   state and the engage hitch, WP-4.2).
//! - [`telemetry`]: what a session measures besides its outcome (WP-4.2, M4 contracts A1/A2):
//!   Game Mode edges, the launch stages, the Steam overlay diagnostic, gamepolicyd's log.
//! - [`steam`]: Steam-aware launching (WP-3.2): the Steam gate, the launch slot of the shared
//!   Steam prefix, its game-class drain, and the wineserver liveness query.
//! - [`layout`]: the installed prefix at a directory (`wintomac-prefix.toml`) until WP-1.2's
//!   reader is wired.
#![forbid(unsafe_code)]

pub mod classify;
pub mod config;
pub mod displays;
pub mod hud;
pub mod journal;
pub mod layout;
mod lock;
pub mod logcap;
pub mod os;
pub mod procs;
pub mod regfile;
mod session;
pub mod steam;
mod supervisor;
pub mod telemetry;
pub mod ulid;
pub mod winetricks;

pub use config::{Activator, DevLockPolicy, SupervisorConfig, Timings, WinetricksProvider};
pub use journal::{FileJournal, SessionJournal, SessionRecord};
pub use session::Readopted;
pub use steam::{GatePolicy, GateVerdict, LaunchSlot};
pub use supervisor::{DrainReport, Supervisor};
pub use winetricks::{PinnedFile, WinetricksTool};
