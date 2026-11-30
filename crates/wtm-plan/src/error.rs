//! The planner's error type (CLAUDE.md "Errors": one `thiserror` enum per crate, converted to
//! `CoreError` at the core boundary).

use wtm_model::{
    CoreError, EnvError, ErrorKind, GameId, PlanError, PrefixEnvError, PrefixId, UnixPath,
};

/// Why no plan (or route) could be made.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The model's planning errors (no viable renderer, a missing artifact or prefix, a sync or
    /// lane conflict, macOS too old).
    #[error(transparent)]
    Plan(#[from] PlanError),
    /// The prefix environment could not be built (catalog data that breaks a `PrefixEnv` rule).
    #[error("the prefix environment cannot be built: {0}")]
    PrefixEnv(PrefixEnvError),
    /// A recipe or user environment value breaks an `EnvSet`/`PrefixEnv::compose` rule (a locked
    /// key, a dropped `DYLD_*` value, a changed `winedbg.exe=d`).
    #[error("invalid environment: {0}")]
    Env(#[from] EnvError),
    /// A game launch without a `GameView`.
    #[error("this launch needs a game")]
    GameMissing,
    /// The game has no installation to start.
    #[error("game {0} is not installed")]
    GameNotInstalled(GameId),
    /// A session kind or tool the planner does not plan (winetricks runs through `WineExec`).
    #[error("{0} is not planned by wtm-plan")]
    Unsupported(String),
    /// No drive of a shared prefix maps the game's program, and the planner never adds one there
    /// (the Steam prefix: one letter per library folder, §9.6; a `d:` per launch would move under
    /// other running games).
    #[error(
        "{exe} is not on a drive of prefix {prefix} (it is outside every Steam library folder)"
    )]
    NotOnADrive { prefix: PrefixId, exe: UnixPath },
    /// A reroute to the Steam prefix for a game that is not a Steam title.
    #[error("{0} is not a Steam title, so it cannot move to the Steam prefix")]
    NotASteamTitle(GameId),
    /// A reroute that does not apply (already in the Steam prefix, or pinned out of it by the
    /// user).
    #[error("no reroute to the Steam prefix: {0}")]
    RerouteRefused(String),
    /// A launch argument's placeholder cannot be read (`{display.size}`, an unclosed one): the
    /// command line's (a recipe's is refused at lint time).
    #[error("launch argument `{arg}`: {why}")]
    Placeholder { arg: String, why: String },
    /// A launch argument needs the main display's size and no display is reported.
    #[error("launch argument `{arg}`: {why}")]
    NoDisplay { arg: String, why: String },
}

impl From<PrefixEnvError> for Error {
    fn from(e: PrefixEnvError) -> Error {
        match e {
            PrefixEnvError::Env(env) => Error::Env(env),
            other => Error::PrefixEnv(other),
        }
    }
}

impl From<Error> for CoreError {
    fn from(e: Error) -> CoreError {
        match e {
            Error::Plan(p) => p.into(),
            Error::GameNotInstalled(_)
            | Error::GameMissing
            | Error::NotOnADrive { .. }
            | Error::NoDisplay { .. } => CoreError::new(ErrorKind::NotFound, e.to_string()),
            Error::NotASteamTitle(_) | Error::Placeholder { .. } => {
                CoreError::new(ErrorKind::InvalidInput, e.to_string())
            }
            Error::RerouteRefused(_) => CoreError::new(ErrorKind::Conflict, e.to_string()),
            Error::Env(_) => CoreError::new(ErrorKind::InvalidInput, e.to_string()),
            Error::Unsupported(_) => CoreError::new(ErrorKind::Unsupported, e.to_string()),
            Error::PrefixEnv(_) => CoreError::new(ErrorKind::Integrity, e.to_string()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_map_to_core_kinds() {
        let e: CoreError = Error::from(PlanError::PrefixMissing).into();
        assert_eq!(e.kind, ErrorKind::NotFound);
        let e: CoreError = Error::Env(EnvError::Locked {
            key: "WINEPREFIX".into(),
        })
        .into();
        assert_eq!(e.kind, ErrorKind::InvalidInput);
        assert!(e.message.contains("WINEPREFIX"), "{}", e.message);
        let e: CoreError = Error::Unsupported("winetricks".into()).into();
        assert_eq!(e.kind, ErrorKind::Unsupported);
        let env = EnvError::BadKey { key: String::new() };
        assert_eq!(
            Error::from(PrefixEnvError::Env(env.clone())),
            Error::Env(env),
            "an env error inside a PrefixEnvError is an env error"
        );
    }
}
