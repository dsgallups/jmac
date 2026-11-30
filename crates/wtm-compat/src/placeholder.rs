//! Launch-argument placeholders (`recipes/README.md` "Placeholders"; contract-changes "M3
//! overnight: small", item 1).
//!
//! `{display.width}` and `{display.height}` in `launch.args` (a recipe's, or the command line's)
//! are filled at plan time by `wtm-plan` with the main display's size in the units the game sees
//! under the prefix's `RetinaMode` setting: points with it off (the built-in panel: 1728x1117),
//! the backing pixels with it on (3456x2234) [M S04 §2.1]. So a recipe can start a game in a
//! borderless window the size of the screen (`-windowed -noborder -w {display.width} -h
//! {display.height}`), which a fixed `-w 1280 -h 800` cannot do on every Mac (M3 sitting row 37:
//! Alien Swarm's borderless start at Source's default size drew a small centred window).
//!
//! **Syntax.** `{` + a name + `}` anywhere inside one argument (`-w={display.width}`,
//! `{display.width}x{display.height}`). Only the `display.` namespace is reserved: other brace
//! text is literal, so an argument such as `{"a":1}` passes unchanged and needs no escape. A name
//! in the reserved namespace that is not listed here (`{display.size}`), or one left unclosed
//! (`{display.width`), is an error: a recipe's at lint time (`overlay.rs`), the command line's at
//! plan time.
//!
//! Pure: the values come in as [`Values`]; nothing here reads the display.

use std::fmt;

/// One placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Placeholder {
    /// `{display.width}`: the main display's width as the game sees it.
    DisplayWidth,
    /// `{display.height}`: the main display's height as the game sees it.
    DisplayHeight,
}

impl Placeholder {
    /// Every placeholder, in the order the docs list them.
    pub const ALL: [Placeholder; 2] = [Placeholder::DisplayWidth, Placeholder::DisplayHeight];

    /// The name between the braces (`display.width`).
    pub fn name(self) -> &'static str {
        match self {
            Placeholder::DisplayWidth => "display.width",
            Placeholder::DisplayHeight => "display.height",
        }
    }

    /// The placeholder called `name` (without braces).
    pub fn from_name(name: &str) -> Option<Placeholder> {
        Placeholder::ALL.into_iter().find(|p| p.name() == name)
    }

    /// Whether filling it needs the main display's size (every placeholder so far does).
    pub fn needs_display(self) -> bool {
        matches!(self, Placeholder::DisplayWidth | Placeholder::DisplayHeight)
    }
}

impl fmt::Display for Placeholder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{{{}}}", self.name())
    }
}

/// The reserved namespaces: brace text that starts with one must name a known placeholder.
pub const NAMESPACES: &[&str] = &["display."];

/// Why an argument's placeholders cannot be read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlaceholderError {
    /// A name in a reserved namespace that is not a placeholder (`display.size`).
    Unknown(String),
    /// `{display.` with no closing brace.
    Unclosed(String),
}

fn known() -> String {
    Placeholder::ALL
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ")
}

impl fmt::Display for PlaceholderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PlaceholderError::Unknown(name) => {
                write!(f, "unknown placeholder `{{{name}}}` (known: {})", known())
            }
            PlaceholderError::Unclosed(rest) => {
                write!(f, "unclosed placeholder `{{{rest}` (known: {})", known())
            }
        }
    }
}

impl std::error::Error for PlaceholderError {}

/// One piece of an argument: literal text or a placeholder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Value(Placeholder),
}

/// Splits `arg` into literal text and placeholders (see the module docs for the syntax).
pub fn parse(arg: &str) -> Result<Vec<Piece<'_>>, PlaceholderError> {
    let mut out = Vec::new();
    let mut text_from = 0;
    let mut at = 0;
    while let Some(off) = arg[at..].find('{') {
        let open = at + off;
        let inner = &arg[open + 1..];
        if !NAMESPACES.iter().any(|ns| inner.starts_with(ns)) {
            // Literal brace text: carry on after this `{`.
            at = open + 1;
            continue;
        }
        let Some(len) = inner.find('}') else {
            return Err(PlaceholderError::Unclosed(inner.to_owned()));
        };
        let name = &inner[..len];
        let p = Placeholder::from_name(name)
            .ok_or_else(|| PlaceholderError::Unknown(name.to_owned()))?;
        if open > text_from {
            out.push(Piece::Text(&arg[text_from..open]));
        }
        out.push(Piece::Value(p));
        at = open + 1 + len + 1;
        text_from = at;
    }
    if text_from < arg.len() {
        out.push(Piece::Text(&arg[text_from..]));
    }
    Ok(out)
}

/// The placeholders `arg` uses, in order (repeats kept).
pub fn placeholders(arg: &str) -> Result<Vec<Placeholder>, PlaceholderError> {
    Ok(parse(arg)?
        .into_iter()
        .filter_map(|p| match p {
            Piece::Value(v) => Some(v),
            Piece::Text(_) => None,
        })
        .collect())
}

/// What a launch fills the placeholders with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Values {
    /// The main display's size (width, height) as the game sees it; `None` when no display is
    /// known (no window-server session).
    pub display: Option<(u32, u32)>,
}

impl Values {
    /// The value of `p`, if it is known.
    pub fn get(&self, p: Placeholder) -> Option<String> {
        let (w, h) = self.display?;
        Some(match p {
            Placeholder::DisplayWidth => w.to_string(),
            Placeholder::DisplayHeight => h.to_string(),
        })
    }
}

/// Why an argument cannot be filled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FillError {
    /// The argument's placeholders cannot be read.
    Placeholder(PlaceholderError),
    /// A placeholder whose value this launch does not have (no display).
    Missing(Placeholder),
}

impl fmt::Display for FillError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FillError::Placeholder(e) => e.fmt(f),
            FillError::Missing(p) if p.needs_display() => write!(
                f,
                "{p} needs the main display's size, and no display is reported (no \
                 window-server session)"
            ),
            FillError::Missing(p) => write!(f, "{p} has no value for this launch"),
        }
    }
}

impl std::error::Error for FillError {}

/// `arg` with every placeholder replaced by its value.
pub fn fill(arg: &str, values: &Values) -> Result<String, FillError> {
    let pieces = parse(arg).map_err(FillError::Placeholder)?;
    let mut out = String::with_capacity(arg.len());
    for p in pieces {
        match p {
            Piece::Text(t) => out.push_str(t),
            Piece::Value(v) => out.push_str(&values.get(v).ok_or(FillError::Missing(v))?),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: Values = Values {
        display: Some((1728, 1117)),
    };

    #[test]
    fn placeholders_fill_inside_an_argument() {
        assert_eq!(fill("{display.width}", &SCREEN).unwrap(), "1728");
        assert_eq!(fill("-h={display.height}", &SCREEN).unwrap(), "-h=1117");
        assert_eq!(
            fill("{display.width}x{display.height}", &SCREEN).unwrap(),
            "1728x1117"
        );
        assert_eq!(fill("-novid", &SCREEN).unwrap(), "-novid");
        assert_eq!(fill("", &SCREEN).unwrap(), "");
        assert_eq!(
            placeholders("{display.width}x{display.width}").unwrap(),
            [Placeholder::DisplayWidth, Placeholder::DisplayWidth]
        );
        for p in Placeholder::ALL {
            assert_eq!(Placeholder::from_name(p.name()), Some(p));
            assert_eq!(p.to_string(), format!("{{{}}}", p.name()));
        }
    }

    #[test]
    fn brace_text_outside_the_namespace_is_literal() {
        for arg in [
            r#"{"a":1}"#,
            "{",
            "}",
            "{}",
            "{{display}}",
            "{width}",
            "a{b}c",
            "{displaywidth}",
        ] {
            assert_eq!(fill(arg, &Values::default()).unwrap(), arg, "{arg}");
            assert!(placeholders(arg).unwrap().is_empty(), "{arg}");
        }
        // A literal `{` right before a placeholder.
        assert_eq!(fill("{{display.width}", &SCREEN).unwrap(), "{1728");
    }

    #[test]
    fn unknown_unclosed_and_missing_placeholders_are_errors() {
        let e = fill("{display.size}", &SCREEN).unwrap_err();
        assert_eq!(
            e,
            FillError::Placeholder(PlaceholderError::Unknown("display.size".into()))
        );
        assert!(
            e.to_string().contains("{display.width}, {display.height}"),
            "{e}"
        );
        assert_eq!(
            placeholders("-w {display.width").unwrap_err(),
            PlaceholderError::Unclosed("display.width".into())
        );
        let e = fill("{display.height}", &Values::default()).unwrap_err();
        assert_eq!(e, FillError::Missing(Placeholder::DisplayHeight));
        assert!(e.to_string().contains("no display"), "{e}");
    }
}
