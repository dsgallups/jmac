//! `SecretStore` contract (ARCHITECTURE §12.1, §17).

use std::sync::Arc;
use wtm_model::*;

/// What the `secret_store` cases need.
pub trait SecretStoreHarness {
    fn store(&self) -> Arc<dyn SecretStore>;
    /// The n-th test key (distinct for distinct n; never the production service).
    fn key(&self, n: u32) -> SecretKey {
        SecretKey {
            service: format!("{}.dev-contract", SecretKey::DEV_STEAM_SERVICE_BASE),
            account: format!("7656119796028{n:04}"),
        }
    }
}

pub const CASES: &[&str] = &[
    "put_get_round_trip",
    "missing_key_is_none",
    "delete_removes_and_is_idempotent",
    "keys_are_independent",
    "secrets_never_print",
];

fn ok<T>(r: Result<T, CoreError>, what: &str) -> T {
    r.unwrap_or_else(|e| panic!("{what}: {e:?}"))
}

/// `put` then `get` returns the value; a second `put` replaces it.
pub async fn put_get_round_trip<H: SecretStoreHarness>(h: &H) {
    let s = h.store();
    let k = h.key(1);
    ok(s.put(&k, &Secret::new("v1".into())), "put");
    assert_eq!(
        ok(s.get(&k), "get").map(|v| v.into_inner()),
        Some("v1".into())
    );
    ok(s.put(&k, &Secret::new("v2".into())), "put again");
    assert_eq!(
        ok(s.get(&k), "get").map(|v| v.into_inner()),
        Some("v2".into())
    );
    ok(s.delete(&k), "delete");
}

/// A key never written reads as `None`.
pub async fn missing_key_is_none<H: SecretStoreHarness>(h: &H) {
    assert!(ok(h.store().get(&h.key(2)), "get").is_none());
}

/// `delete` removes the value and deleting again is fine.
pub async fn delete_removes_and_is_idempotent<H: SecretStoreHarness>(h: &H) {
    let s = h.store();
    let k = h.key(3);
    ok(s.put(&k, &Secret::new("x".into())), "put");
    ok(s.delete(&k), "delete");
    assert!(ok(s.get(&k), "get").is_none());
    ok(s.delete(&k), "delete again");
}

/// Writing one key does not touch another.
pub async fn keys_are_independent<H: SecretStoreHarness>(h: &H) {
    let s = h.store();
    let (a, b) = (h.key(4), h.key(5));
    ok(s.put(&a, &Secret::new("a".into())), "put a");
    assert!(ok(s.get(&b), "get b").is_none());
    ok(s.put(&b, &Secret::new("b".into())), "put b");
    assert_eq!(
        ok(s.get(&a), "get a").map(|v| v.into_inner()),
        Some("a".into())
    );
    ok(s.delete(&a), "delete a");
    ok(s.delete(&b), "delete b");
}

/// A stored secret prints as `<redacted>` when read back.
pub async fn secrets_never_print<H: SecretStoreHarness>(h: &H) {
    let s = h.store();
    let k = h.key(6);
    ok(s.put(&k, &Secret::new("eyJ.super.secret".into())), "put");
    let v = ok(s.get(&k), "get");
    let shown = format!("{v:?}");
    assert!(!shown.contains("eyJ"), "{shown}");
    ok(s.delete(&k), "delete");
}
