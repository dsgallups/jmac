//! The outcome classifier (ARCHITECTURE §7.6, §10.5) over `catalog/signatures.toml`.
//!
//! **Order** (§10.5): non-renderer causes are ruled out first. A user stop is `StoppedByUser`; a
//! wineserver that died under the session is `Crash{wineserver-died}`; then DRM signatures
//! (`SteamNotReady`), launcher signatures (`NeedsLauncher` / `LauncherHandoff`) and disk-full
//! (`Crash{disk-full}`); only then `NoWindow`, `Hung`, a hand-off, and the exit itself.
//!
//! **A Steamworks title planned without the client** ([`Evidence::without_client`]: a recipe or
//! the user set `needs_steam_client = false`, so the planner kept it in its own prefix with
//! `SteamAppId`, `crate::steam::runs_without_the_client`): its Steamworks failure lines are
//! expected, so a DRM signature does not decide the outcome there, and the session is classified
//! by what follows (a clean in-game quit is `CleanExit`, a crash a `Crash`).
//!
//! **The exit code is the Windows one** (CCR-0R.2-3): when Wine's own exception record is in the
//! session log (`wine: Unhandled page fault …, starting debugger...`, printed because
//! `winedbg.exe=d` keeps WineDbg from attaching), the code is that exception's NTSTATUS
//! (`STATUS_ACCESS_VIOLATION` = -1073741819), with which Wine terminates the process. Otherwise it
//! is the loader's exit status, which is the low byte of the Windows exit code (measured on
//! Sikarugir 11.0_1: a page fault exits 5 = 0xC0000005 & 0xFF, `ExitProcess(7)` exits 7,
//! `cmd /c exit 3` exits 3; `docs/design/interfaces/wtm-supervisor.md` "Exit code").
//!
//! **Server death** (CCR-0R.4-2 item 1, decided here): a game session whose wineserver died is
//! `Crash { signature: wineserver-died }`. Its class is `crash`, so it never advances the renderer
//! chain: the server's death says nothing about the renderer.

use wtm_model::catalog::{LogSource, SignatureClass, SignaturesFile};
use wtm_model::{Outcome, SignatureId};

/// The signature id of a session ended by its wineserver's death.
pub const WINESERVER_DIED: &str = "wineserver-died";

/// One signature that matched a log line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SigMatch {
    pub id: SignatureId,
    pub class: SignatureClass,
    pub launcher: Option<String>,
}

/// Why the watch loop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndCause {
    /// The leader exited (and the prefix went quiet).
    Exited,
    /// No window by `first_window`; the supervisor stopped it.
    NoWindow,
    /// The user (or `run --timeout`) stopped it.
    StoppedByUser,
    /// It crashed and did not exit (WineDbg-style hang); the supervisor stopped it.
    Hung,
    /// The prefix's wineserver died under it.
    ServerDied,
    /// The leader exited and game-class processes it started kept running (a launcher).
    Handoff,
}

/// What the watcher saw.
#[derive(Debug, Clone, Default)]
pub struct Evidence {
    /// The loader's exit status (`None` for a re-adopted leader, which is not our child).
    pub exit_status: Option<i32>,
    /// The NTSTATUS from Wine's exception record in the log.
    pub exception: Option<i32>,
    /// Signature matches in log order (one per line at most).
    pub matches: Vec<SigMatch>,
    pub windowed: bool,
    /// The plan runs a Steamworks title without the client on purpose (see the module docs): its
    /// DRM lines are expected and do not make the session `SteamNotReady`.
    pub without_client: bool,
}

impl Evidence {
    fn first(&self, class: SignatureClass) -> Option<&SigMatch> {
        self.matches.iter().find(|m| m.class == class)
    }

    /// The Windows exit code: the exception record's NTSTATUS, else the loader's status, else 0.
    pub fn windows_code(&self) -> i32 {
        self.exception.or(self.exit_status).unwrap_or(0)
    }

    /// The most specific failure signature for a crash: renderer, then cpu, crash, msync.
    fn crash_signature(&self) -> Option<SignatureId> {
        [
            SignatureClass::Renderer,
            SignatureClass::Cpu,
            SignatureClass::Crash,
            SignatureClass::Msync,
        ]
        .into_iter()
        .find_map(|c| self.first(c).map(|m| m.id.clone()))
    }
}

fn sig(id: &str) -> Option<SignatureId> {
    SignatureId::new(id).ok()
}

/// Classifies a session (see the module docs for the order).
pub fn classify(cause: EndCause, ev: &Evidence) -> Outcome {
    let code = ev.windows_code();
    match cause {
        EndCause::StoppedByUser => return Outcome::StoppedByUser,
        EndCause::ServerDied => {
            return Outcome::Crash {
                code: if code == 0 { -1 } else { code },
                signature: sig(WINESERVER_DIED),
            };
        }
        _ => {}
    }
    if !ev.without_client && ev.first(SignatureClass::Drm).is_some() {
        return Outcome::SteamNotReady;
    }
    if let Some(m) = ev.first(SignatureClass::Launcher) {
        return match (&m.launcher, cause) {
            (_, EndCause::Handoff) => Outcome::LauncherHandoff,
            (Some(l), _) => Outcome::NeedsLauncher {
                launcher: l.clone(),
            },
            (None, _) => Outcome::LauncherHandoff,
        };
    }
    if let Some(m) = ev.first(SignatureClass::DiskFull) {
        return Outcome::Crash {
            code: if code == 0 { -1 } else { code },
            signature: Some(m.id.clone()),
        };
    }
    match cause {
        EndCause::NoWindow => Outcome::NoWindow,
        EndCause::Hung => Outcome::Hung,
        EndCause::Handoff => Outcome::LauncherHandoff,
        _ if code == 0 => Outcome::CleanExit { code: 0 },
        _ => Outcome::Crash {
            code,
            signature: ev.crash_signature(),
        },
    }
}

/// NTSTATUS values Wine terminates a process with after an unhandled exception.
const STATUS_ACCESS_VIOLATION: u32 = 0xC000_0005;
const STATUS_ILLEGAL_INSTRUCTION: u32 = 0xC000_001D;
const STATUS_INTEGER_DIVIDE_BY_ZERO: u32 = 0xC000_0094;
const STATUS_PRIVILEGED_INSTRUCTION: u32 = 0xC000_0096;
const STATUS_STACK_OVERFLOW: u32 = 0xC000_00FD;
const EXCEPTION_WINE_STUB: u32 = 0x8000_0100;

/// The NTSTATUS of Wine's exception record (`kernelbase`'s `format_exception_msg`), if `line`
/// is one: `wine: Unhandled page fault on read access to …, starting debugger...`.
pub fn exception_code(line: &str) -> Option<i32> {
    let i = line
        .find("Unhandled ")
        .or_else(|| line.find("Unimplemented function"))?;
    let rest = &line[i..];
    let code = if rest.starts_with("Unhandled page fault") {
        STATUS_ACCESS_VIOLATION
    } else if rest.starts_with("Unhandled illegal instruction") {
        STATUS_ILLEGAL_INSTRUCTION
    } else if rest.starts_with("Unhandled division by zero") {
        STATUS_INTEGER_DIVIDE_BY_ZERO
    } else if rest.starts_with("Unhandled privileged instruction") {
        STATUS_PRIVILEGED_INSTRUCTION
    } else if rest.starts_with("Unhandled stack overflow") {
        STATUS_STACK_OVERFLOW
    } else if rest.starts_with("Unimplemented function") {
        EXCEPTION_WINE_STUB
    } else {
        let hex = rest.strip_prefix("Unhandled exception 0x")?;
        let h: String = hex.chars().take_while(char::is_ascii_hexdigit).collect();
        u32::from_str_radix(&h, 16).ok()?
    };
    // Only Wine's own record (it ends with "starting debugger"), not a program printing the word.
    if !line.contains("starting debugger") && !line.starts_with("wine: ") {
        return None;
    }
    Some(i32::from_ne_bytes(code.to_ne_bytes()))
}

/// Matches one log line against the signatures of `source`.
pub fn match_line(sigs: &SignaturesFile, source: LogSource, line: &str) -> Option<SigMatch> {
    sigs.first_match(source, line).map(|s| SigMatch {
        id: s.id.clone(),
        class: s.class,
        launcher: s.launcher.clone(),
    })
}

/// Whether a `wine.log` line says the prefix's wineserver is gone (an orphaned client).
pub fn says_server_died(sigs: &SignaturesFile, line: &str) -> bool {
    sigs.first_match(LogSource::WineLog, line)
        .is_some_and(|s| s.id.as_str() == "wineserver-died-orphan")
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn catalog_signatures() -> SignaturesFile {
        let text = include_str!("../../../catalog/signatures.toml");
        toml::from_str(text).unwrap()
    }

    fn m(id: &str, class: SignatureClass, launcher: Option<&str>) -> SigMatch {
        SigMatch {
            id: SignatureId::new(id).unwrap(),
            class,
            launcher: launcher.map(str::to_owned),
        }
    }

    #[test]
    fn exception_records_give_the_ntstatus() {
        let pf = "wine: Unhandled page fault on read access to 0000000000000000 at address 0000000140008A6F (thread 00e0), starting debugger...";
        assert_eq!(exception_code(pf), Some(-1_073_741_819));
        assert_eq!(
            exception_code(
                "wine: Unhandled exception 0xc0000409 in thread 24 at address 0x1, starting debugger..."
            ),
            Some(i32::from_ne_bytes(0xC000_0409u32.to_ne_bytes()))
        );
        assert_eq!(
            exception_code(
                "wine: Unhandled stack overflow at address 0 (thread 0024), starting debugger..."
            ),
            Some(i32::from_ne_bytes(0xC000_00FDu32.to_ne_bytes()))
        );
        assert_eq!(exception_code("crashtest: dereferencing NULL (read)"), None);
        assert_eq!(exception_code("my game: Unhandled thing happened"), None);
    }

    #[test]
    fn the_order_rules_out_non_renderer_causes_first() {
        let renderer = m("dxvk-error", SignatureClass::Renderer, None);
        let drm = m("steam-api-init-failed", SignatureClass::Drm, None);
        let disk = m("disk-full", SignatureClass::DiskFull, None);
        let ea = m("ea-app-handoff", SignatureClass::Launcher, Some("ea-app"));
        let ev = |matches: Vec<SigMatch>, status: Option<i32>, exception: Option<i32>| Evidence {
            exit_status: status,
            exception,
            matches,
            windowed: false,
            without_client: false,
        };
        // A renderer failure with a non-zero code is a crash carrying the renderer signature.
        assert_eq!(
            classify(EndCause::Exited, &ev(vec![renderer.clone()], Some(3), None)),
            Outcome::Crash {
                code: 3,
                signature: Some(renderer.id.clone())
            }
        );
        // DRM before renderer, even with a renderer line and a crash code.
        assert_eq!(
            classify(
                EndCause::Exited,
                &ev(vec![renderer.clone(), drm.clone()], Some(1), None)
            ),
            Outcome::SteamNotReady
        );
        // Disk full before renderer.
        assert_eq!(
            classify(
                EndCause::NoWindow,
                &ev(vec![renderer.clone(), disk.clone()], None, None)
            ),
            Outcome::Crash {
                code: -1,
                signature: Some(disk.id.clone())
            }
        );
        assert_eq!(
            classify(EndCause::Exited, &ev(vec![ea.clone()], Some(0), None)),
            Outcome::NeedsLauncher {
                launcher: "ea-app".into()
            }
        );
        assert_eq!(
            classify(EndCause::Handoff, &ev(vec![ea], Some(0), None)),
            Outcome::LauncherHandoff
        );
        assert_eq!(
            classify(EndCause::Handoff, &ev(vec![], Some(0), None)),
            Outcome::LauncherHandoff
        );
        // The exception record wins over the loader's status (the Windows code).
        assert_eq!(
            classify(
                EndCause::Exited,
                &ev(
                    vec![m("page-fault", SignatureClass::Crash, None)],
                    Some(5),
                    Some(-1_073_741_819)
                )
            ),
            Outcome::Crash {
                code: -1_073_741_819,
                signature: Some(SignatureId::new("page-fault").unwrap())
            }
        );
        assert_eq!(
            classify(EndCause::Exited, &ev(vec![], Some(0), None)),
            Outcome::CleanExit { code: 0 }
        );
        assert_eq!(
            classify(EndCause::Exited, &ev(vec![], Some(7), None)),
            Outcome::Crash {
                code: 7,
                signature: None
            }
        );
        assert_eq!(
            classify(EndCause::NoWindow, &ev(vec![], None, None)),
            Outcome::NoWindow
        );
        assert_eq!(
            classify(EndCause::Hung, &ev(vec![], None, None)),
            Outcome::Hung
        );
        // A user stop wins over everything; a dead server is a crash that never advances.
        assert_eq!(
            classify(EndCause::StoppedByUser, &ev(vec![drm], Some(1), None)),
            Outcome::StoppedByUser
        );
        assert_eq!(
            classify(EndCause::ServerDied, &ev(vec![renderer], None, None)),
            Outcome::Crash {
                code: -1,
                signature: Some(SignatureId::new(WINESERVER_DIED).unwrap())
            }
        );
    }

    /// Red Eclipse 2's shape (recipe `needs_steam_client = false`): Steamworks logs its failed init
    /// and the game plays on. The line is expected, so what follows decides the outcome.
    #[test]
    fn a_title_planned_without_the_client_is_classified_past_its_drm_lines() {
        let drm = m("steam-api-init-failed", SignatureClass::Drm, None);
        let renderer = m("dxvk-error", SignatureClass::Renderer, None);
        let disk = m("disk-full", SignatureClass::DiskFull, None);
        let ev = |matches: Vec<SigMatch>, status: Option<i32>, without_client: bool| Evidence {
            exit_status: status,
            exception: None,
            matches,
            windowed: true,
            without_client,
        };
        assert_eq!(
            classify(EndCause::Exited, &ev(vec![drm.clone()], Some(0), true)),
            Outcome::CleanExit { code: 0 }
        );
        assert_eq!(
            classify(
                EndCause::Exited,
                &ev(vec![drm.clone(), renderer.clone()], Some(3), true)
            ),
            Outcome::Crash {
                code: 3,
                signature: Some(renderer.id.clone())
            },
            "a crash keeps its renderer signature, never the DRM line"
        );
        assert_eq!(
            classify(EndCause::NoWindow, &ev(vec![drm.clone()], None, true)),
            Outcome::NoWindow
        );
        assert_eq!(
            classify(
                EndCause::Exited,
                &ev(vec![drm.clone(), disk.clone()], Some(0), true)
            ),
            Outcome::Crash {
                code: -1,
                signature: Some(disk.id.clone())
            }
        );
        // Planned with the client (or a DRM-free route), the same line is SteamNotReady.
        assert_eq!(
            classify(EndCause::Exited, &ev(vec![drm.clone()], Some(0), false)),
            Outcome::SteamNotReady
        );
        assert_eq!(
            classify(EndCause::StoppedByUser, &ev(vec![drm], Some(0), true)),
            Outcome::StoppedByUser
        );
    }

    #[test]
    fn catalog_lines_match_their_signatures() {
        let sigs = catalog_signatures();
        let pf = "wine: Unhandled page fault on read access to 0000000000000000 at address 0000000140008A6F (thread 00e0), starting debugger...";
        assert_eq!(
            match_line(&sigs, LogSource::WineLog, pf).map(|m| m.id.to_string()),
            Some("page-fault".into())
        );
        let orphan =
            "err:sync:server_register_wait Failed to send server register wait: 0x10000003";
        assert!(says_server_died(&sigs, orphan));
        assert!(!says_server_died(&sigs, pf));
        assert_eq!(
            match_line(
                &sigs,
                LogSource::WineserverLog,
                "Assertion failed: (info->count), function enum_tcp_connections, file sock.c, line 4526."
            )
            .map(|m| m.id.to_string()),
            Some(WINESERVER_DIED.into())
        );
        // The id the classifier uses for a dead server exists in the catalog, class crash.
        let died = sigs
            .signatures
            .iter()
            .find(|s| s.id.as_str() == WINESERVER_DIED)
            .unwrap();
        assert_eq!(died.class, SignatureClass::Crash);
        assert_eq!(match_line(&sigs, LogSource::WineLog, "PASS hello"), None);
    }

    /// WP-4.2 task 19: Steamworks' `SteamAPI_Init() failed` alone is DRM; a renderer's own DLL
    /// that fails to initialise is renderer-class, a game's own DLL is not.
    #[test]
    fn steamworks_plain_lines_and_renderer_dll_init_failures() {
        let sigs = catalog_signatures();
        let id = |line: &str| {
            match_line(&sigs, LogSource::WineLog, line).map(|m| (m.id.to_string(), m.class))
        };
        for line in [
            "SteamAPI_Init() failed; no appID found.",
            "SteamAPI_Init() failed; SteamAPI_IsSteamRunning() did not locate a running instance of Steam.",
            "[S_API FAIL] SteamAPI_Init() failed; SteamAPI_IsSteamRunning() failed.",
        ] {
            assert_eq!(
                id(line),
                Some(("steam-api-init-failed".into(), SignatureClass::Drm)),
                "{line}"
            );
        }
        for line in [
            "0024:err:module:loader_init \"winemetal.dll\" failed to initialize, aborting",
            "0024:err:module:loader_init L\"d3d11.dll\" failed to initialize, aborting",
            "0030:err:module:loader_init \"dxgi.dll\" failed to initialize, aborting",
        ] {
            assert_eq!(
                id(line),
                Some(("renderer-dll-init-failed".into(), SignatureClass::Renderer)),
                "{line}"
            );
        }
        // A game's own DLL, or a name that only ends like a renderer's.
        assert_eq!(
            id("0024:err:module:loader_init \"steam_api64.dll\" failed to initialize, aborting"),
            None
        );
        assert_eq!(
            id("0024:err:module:loader_init \"myd3d11.dll\" failed to initialize, aborting"),
            None
        );
    }
}
