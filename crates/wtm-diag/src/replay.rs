//! The pure half of `wintomac replay <plan.json>` (ARCHITECTURE §19 "Replay"; kickoff WP-4.4
//! task 10): comparing a recorded plan with a re-made one field by field, and rebasing the
//! recorded data root onto this Mac's. Planning itself is the core's (`services/diag.rs`),
//! because `wtm-diag` may not depend on `wtm-plan`.
//!
//! - **Fields** ([`diff`]): two JSON values are walked together; each differing leaf is named by
//!   its path (`env.vars[3].value`, `chain[1].renderer`, `provenance.inputs_hash`). A field that
//!   only one side has is a difference too.
//! - **Rebase** ([`rebase`]): "`replay` reproduces a launch on another Mac once `artifacts
//!   install` has fetched the plan's artifacts" (§19). The recorded inputs carry the recording
//!   Mac's data root (`/Users/alice/Library/Application Support/jmac/…`); every string that
//!   is that root, or starts with it and `/`, is rewritten onto this Mac's root, in the inputs
//!   before planning and in the recorded plan before comparing, so the paths compare equal. The
//!   recorded root is the one the inputs name ([`recorded_root`]).
//! - **Prefix ops** ([`as_recorded`]): a session's `plan.json` is the supervisor's copy, whose
//!   prefix ops were applied before the start and removed (`services/sessions.rs`); the planner
//!   always lists them (an op already applied stays, `wtm-plan`'s ops). So when the recorded
//!   plan has none, the re-made plan's are not compared; when it kept them, they are.

use serde_json::Value;

/// The differing fields of `recorded` and `replayed`, by path, in document order.
pub fn diff(recorded: &Value, replayed: &Value) -> Vec<String> {
    let mut out = Vec::new();
    walk("", recorded, replayed, &mut out);
    out
}

fn join(path: &str, key: &str) -> String {
    if path.is_empty() {
        key.to_owned()
    } else {
        format!("{path}.{key}")
    }
}

fn walk(path: &str, a: &Value, b: &Value, out: &mut Vec<String>) {
    match (a, b) {
        (Value::Object(x), Value::Object(y)) => {
            for (k, va) in x {
                match y.get(k) {
                    Some(vb) => walk(&join(path, k), va, vb, out),
                    None => out.push(join(path, k)),
                }
            }
            for k in y.keys().filter(|k| !x.contains_key(*k)) {
                out.push(join(path, k));
            }
        }
        (Value::Array(x), Value::Array(y)) => {
            for i in 0..x.len().max(y.len()) {
                let p = format!("{path}[{i}]");
                match (x.get(i), y.get(i)) {
                    (Some(va), Some(vb)) => walk(&p, va, vb, out),
                    _ => out.push(p),
                }
            }
        }
        _ if a != b => out.push(if path.is_empty() {
            "(root)".into()
        } else {
            path.into()
        }),
        _ => {}
    }
}

/// The re-made plan `replayed` in the shape the session recorded `recorded`: its `prefix_ops`
/// cleared when the recorded plan's are empty (module docs).
pub fn as_recorded(replayed: &mut Value, recorded: &Value) {
    let recorded_none = recorded
        .get("prefix_ops")
        .and_then(Value::as_array)
        .is_some_and(Vec::is_empty);
    if recorded_none && let Some(ops) = replayed.get_mut("prefix_ops") {
        *ops = Value::Array(Vec::new());
    }
}

/// The data root the recorded inputs name: the parent of `prefixes/<id>` of the launch's prefix
/// (`inputs.prefix.dir`), else of `artifacts/runtimes/<dir>` of an installed runtime
/// (`inputs.installed.runtimes[*].root`). `None` when neither is there.
pub fn recorded_root(inputs: &Value) -> Option<String> {
    let up = |p: &str, marker: &str| {
        let i = p.rfind(marker)?;
        (i > 0).then(|| p[..i].to_owned())
    };
    if let Some(d) = inputs.pointer("/prefix/dir").and_then(Value::as_str)
        && let Some(r) = up(d, "/prefixes/").or_else(|| up(d, "/templates/"))
    {
        return Some(r);
    }
    let runtimes = inputs.pointer("/installed/runtimes")?;
    let roots: Vec<&str> = match runtimes {
        Value::Array(a) => a
            .iter()
            .filter_map(|r| r.get("root").and_then(Value::as_str))
            .collect(),
        Value::Object(o) => o
            .values()
            .filter_map(|r| r.get("root").and_then(Value::as_str))
            .collect(),
        _ => Vec::new(),
    };
    roots.into_iter().find_map(|r| up(r, "/artifacts/"))
}

/// `s` with each path that is `from` or lies under it rewritten onto `to`: an occurrence counts
/// at the start of the string or after `:` (a path list), `=` or a space, and must end the
/// string or go on with `/`, `:` or a space. `None` when nothing changed.
fn rebase_str(s: &str, from: &str, to: &str) -> Option<String> {
    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut i = 0;
    while let Some(off) = s[i..].find(from) {
        let at = i + off;
        let end = at + from.len();
        let before_ok = at == 0 || matches!(s.as_bytes()[at - 1], b':' | b'=' | b' ');
        let after_ok = end == s.len() || matches!(s.as_bytes()[end], b'/' | b':' | b' ');
        out.push_str(&s[i..at]);
        if before_ok && after_ok {
            out.push_str(to);
            changed = true;
        } else {
            out.push_str(from);
        }
        i = end;
    }
    out.push_str(&s[i..]);
    changed.then_some(out)
}

/// Rewrites every path in `v`'s strings that is `from` or lies under it onto `to` (path lists
/// such as `DYLD_FALLBACK_LIBRARY_PATH` included); returns how many strings changed.
pub fn rebase(v: &mut Value, from: &str, to: &str) -> usize {
    if from.is_empty() || from == to {
        return 0;
    }
    match v {
        Value::String(s) => match rebase_str(s, from, to) {
            Some(n) => {
                *s = n;
                1
            }
            None => 0,
        },
        Value::Array(a) => a.iter_mut().map(|x| rebase(x, from, to)).sum(),
        Value::Object(o) => o.values_mut().map(|x| rebase(x, from, to)).sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn replay_diff_names_each_differing_field() {
        let a = json!({"chain": [{"renderer": "dxmt"}, {"renderer": "dxvk"}], "env": {"A": "1", "B": "2"}, "chosen": 0});
        let b = json!({"chain": [{"renderer": "dxmt"}], "env": {"A": "1", "B": "3", "C": "x"}, "chosen": 0});
        assert_eq!(diff(&a, &b), ["chain[1]", "env.B", "env.C"]);
        assert!(diff(&a, &a).is_empty());
        assert_eq!(diff(&json!(1), &json!(2)), ["(root)"]);
        assert_eq!(diff(&json!({"x": null}), &json!({})), ["x"]);
    }

    #[test]
    fn replay_rebases_the_recorded_data_root() {
        let old = "/Users/alice/Library/Application Support/jmac";
        let mut inputs = json!({
            "prefix": {"dir": format!("{old}/prefixes/g-x-67e29fb3"), "pfx": format!("{old}/prefixes/g-x-67e29fb3/pfx")},
            "installed": {"runtimes": [{"root": format!("{old}/artifacts/runtimes/sik")}]},
            "other": format!("{old}-not-the-root/x"),
            "same": old,
            "list": format!("{old}/lib:{old}/lib/gst:/usr/lib"),
            "kv": format!("WINEPREFIX={old}/prefixes/p"),
        });
        assert_eq!(recorded_root(&inputs).as_deref(), Some(old));
        let new = "/Users/bob/Library/Application Support/jmac";
        assert_eq!(rebase(&mut inputs, old, new), 6);
        assert_eq!(inputs["list"], format!("{new}/lib:{new}/lib/gst:/usr/lib"));
        assert_eq!(inputs["kv"], format!("WINEPREFIX={new}/prefixes/p"));
        assert_eq!(
            inputs["prefix"]["pfx"],
            format!("{new}/prefixes/g-x-67e29fb3/pfx")
        );
        assert_eq!(
            inputs["other"],
            format!("{old}-not-the-root/x"),
            "a sibling path is left alone"
        );
        assert_eq!(rebase(&mut inputs, new, new), 0);
        // Without a prefix the runtimes name the root.
        let only_rt = json!({"installed": {"runtimes": [{"root": "/d/artifacts/runtimes/r"}]}});
        assert_eq!(recorded_root(&only_rt).as_deref(), Some("/d"));
        assert_eq!(recorded_root(&json!({})), None);
    }

    #[test]
    fn replay_compares_prefix_ops_only_when_the_session_kept_them() {
        let made = json!({"chain": ["winemetalgl-3.7.0"], "prefix_ops": [{"op": "link"}]});
        // The supervisor's copy: no ops (applied before the start).
        let recorded = json!({"chain": ["winemetalgl-3.7.0"], "prefix_ops": []});
        let mut r = made.clone();
        as_recorded(&mut r, &recorded);
        assert!(diff(&recorded, &r).is_empty());
        // A plan that kept its ops is compared with them.
        let kept = json!({"chain": ["winemetalgl-3.7.0"], "prefix_ops": [{"op": "other"}]});
        let mut r = made.clone();
        as_recorded(&mut r, &kept);
        assert_eq!(diff(&kept, &r), ["prefix_ops[0].op"]);
        // A plan without the field is left alone.
        let mut r = made.clone();
        as_recorded(&mut r, &json!({"chain": []}));
        assert_eq!(r, made);
    }
}
