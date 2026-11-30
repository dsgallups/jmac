//! Valve KeyValues ("VDF"): the text form (`appmanifest_*.acf`, `libraryfolders.vdf`, PICS app
//! info) and the binary form (`appinfo.vdf` v39–v41, `packageinfo.vdf`) (ARCHITECTURE §12.2
//! steps 1, 4 and 7; spike 03 Q4).
//!
//! One tree type, [`Obj`], serves both forms. Keys keep their order and may repeat (Valve's files
//! repeat keys in a few places); lookups are ASCII-case-insensitive, as in Valve's own KeyValues.
//! The typed accessors accept a number written either way: binary VDF stores `buildid`, `osarch`
//! and `appid` as `I32` while text VDF stores every value as a string, and a reader that accepts
//! only one of them silently finds nothing (spike 03 Q4: "my first pass found 0 buildids").
//!
//! Owner: WP-1.8a. Parsers take bytes, never paths: callers decide what they may read (never the
//! user's `config.vdf`, `local.vdf`, `localconfig.vdf`, `userdata/` or token files, §12.1).

mod binary;
mod text;

#[cfg(test)]
pub(crate) use binary::{APPINFO_V41, build_appinfo};
pub use binary::{AppInfoEntry, AppInfoFile, parse_appinfo, parse_binary, write_binary};
pub use text::{parse_text, write_text};

use std::fmt;

/// A KeyValues value.
#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Str(String),
    I32(i32),
    U64(u64),
    I64(i64),
    Float(f32),
    Obj(Obj),
}

impl Value {
    /// The value as text (numbers in decimal), or `None` for an object.
    pub fn as_str(&self) -> Option<std::borrow::Cow<'_, str>> {
        use std::borrow::Cow;
        match self {
            Value::Str(s) => Some(Cow::Borrowed(s.as_str())),
            Value::I32(n) => Some(Cow::Owned(n.to_string())),
            Value::U64(n) => Some(Cow::Owned(n.to_string())),
            Value::I64(n) => Some(Cow::Owned(n.to_string())),
            Value::Float(f) => Some(Cow::Owned(f.to_string())),
            Value::Obj(_) => None,
        }
    }

    /// A non-negative integer that fits a `u64`, from a decimal string or any integer form.
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Value::Str(s) => s.trim().parse().ok(),
            Value::I32(n) => u64::try_from(*n).ok(),
            Value::U64(n) => Some(*n),
            Value::I64(n) => u64::try_from(*n).ok(),
            Value::Float(_) | Value::Obj(_) => None,
        }
    }

    /// As [`Value::as_u64`], when it fits a `u32`.
    pub fn as_u32(&self) -> Option<u32> {
        self.as_u64().and_then(|n| u32::try_from(n).ok())
    }

    /// A signed integer from a decimal string or any integer form that fits an `i64`.
    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Value::Str(s) => s.trim().parse().ok(),
            Value::I32(n) => Some(i64::from(*n)),
            Value::U64(n) => i64::try_from(*n).ok(),
            Value::I64(n) => Some(*n),
            Value::Float(_) | Value::Obj(_) => None,
        }
    }

    pub fn as_obj(&self) -> Option<&Obj> {
        match self {
            Value::Obj(o) => Some(o),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.to_owned())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s)
    }
}

impl From<Obj> for Value {
    fn from(o: Obj) -> Value {
        Value::Obj(o)
    }
}

/// An ordered KeyValues object. Duplicate keys are kept; [`Obj::get`] returns the first.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Obj(pub Vec<(String, Value)>);

impl Obj {
    pub fn new() -> Obj {
        Obj(Vec::new())
    }

    /// Appends `key = value` (builder style).
    pub fn with(mut self, key: impl Into<String>, value: impl Into<Value>) -> Obj {
        self.push(key, value);
        self
    }

    pub fn push(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.0.push((key.into(), value.into()));
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Every `(key, value)` in file order.
    pub fn entries(&self) -> impl Iterator<Item = (&str, &Value)> {
        self.0.iter().map(|(k, v)| (k.as_str(), v))
    }

    /// The first value under `key` (ASCII-case-insensitive).
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.0
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(key))
            .map(|(_, v)| v)
    }

    /// Follows `path` through nested objects: `get_path(&["config", "installdir"])`.
    pub fn get_path(&self, path: &[&str]) -> Option<&Value> {
        let (last, parents) = path.split_last()?;
        let mut o = self;
        for p in parents {
            o = o.obj(p)?;
        }
        o.get(last)
    }

    pub fn obj(&self, key: &str) -> Option<&Obj> {
        self.get(key).and_then(Value::as_obj)
    }

    pub fn str(&self, key: &str) -> Option<std::borrow::Cow<'_, str>> {
        self.get(key).and_then(Value::as_str)
    }

    /// `Str` or `I32` (or any integer form), as a `u32`.
    pub fn u32(&self, key: &str) -> Option<u32> {
        self.get(key).and_then(Value::as_u32)
    }

    /// `Str` or any integer form, as a `u64`.
    pub fn u64(&self, key: &str) -> Option<u64> {
        self.get(key).and_then(Value::as_u64)
    }

    pub fn path_str(&self, path: &[&str]) -> Option<std::borrow::Cow<'_, str>> {
        self.get_path(path).and_then(Value::as_str)
    }

    pub fn path_u32(&self, path: &[&str]) -> Option<u32> {
        self.get_path(path).and_then(Value::as_u32)
    }

    pub fn path_u64(&self, path: &[&str]) -> Option<u64> {
        self.get_path(path).and_then(Value::as_u64)
    }
}

/// A parse failure: what was expected and the byte offset where it went wrong.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("VDF: {what} at byte {offset}")]
pub struct VdfError {
    pub what: String,
    pub offset: usize,
}

impl VdfError {
    pub(crate) fn at(offset: usize, what: impl fmt::Display) -> VdfError {
        VdfError {
            what: what.to_string(),
            offset,
        }
    }
}

impl From<VdfError> for wtm_model::CoreError {
    fn from(e: VdfError) -> wtm_model::CoreError {
        wtm_model::CoreError::integrity("a Steam VDF file could not be read")
            .with_detail(e.to_string())
    }
}

#[cfg(test)]
mod tests;
