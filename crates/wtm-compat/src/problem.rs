//! Lint and parse findings.

use std::fmt;

/// How bad a finding is: an error stops the build (`build.rs`) and fails `recipe lint`; a warning
/// is reported only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Level {
    Error,
    Warning,
}

impl Level {
    pub fn key(self) -> &'static str {
        match self {
            Level::Error => "error",
            Level::Warning => "warning",
        }
    }
}

/// One finding about one file. The message is a single line (CLI values never contain a newline).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Problem {
    /// The file as reported (`recipes/steam/588430.toml`, or the path that was linted).
    pub file: String,
    pub level: Level,
    pub message: String,
}

impl Problem {
    pub fn error(file: &str, message: impl Into<String>) -> Problem {
        Problem::new(file, Level::Error, message)
    }

    pub fn warning(file: &str, message: impl Into<String>) -> Problem {
        Problem::new(file, Level::Warning, message)
    }

    fn new(file: &str, level: Level, message: impl Into<String>) -> Problem {
        let message: String = message.into();
        Problem {
            file: file.to_owned(),
            level,
            message: message.replace(['\n', '\r'], " "),
        }
    }

    pub fn is_error(&self) -> bool {
        self.level == Level::Error
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}: {}", self.file, self.level.key(), self.message)
    }
}
