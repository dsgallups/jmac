//! `FakeSecretStore`: an in-memory Keychain. Values are never logged, and its `Debug` prints keys
//! only.

use super::lock;
use std::collections::HashMap;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use wtm_model::{CoreError, Secret, SecretKey, SecretStore};

/// An in-memory `SecretStore`. `deny_access(true)` makes every call fail with `NeedsUserAction`,
/// as a denied Keychain prompt does.
#[derive(Default)]
pub struct FakeSecretStore {
    items: Mutex<HashMap<SecretKey, Secret<String>>>,
    denied: AtomicBool,
}

impl std::fmt::Debug for FakeSecretStore {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let keys: Vec<_> = lock(&self.items).keys().cloned().collect();
        f.debug_struct("FakeSecretStore")
            .field("keys", &keys)
            .finish()
    }
}

impl FakeSecretStore {
    pub fn new() -> FakeSecretStore {
        FakeSecretStore::default()
    }

    pub fn deny_access(&self, denied: bool) {
        self.denied.store(denied, Ordering::Relaxed);
    }

    pub fn len(&self) -> usize {
        lock(&self.items).len()
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.items).is_empty()
    }

    fn check(&self) -> Result<(), CoreError> {
        if self.denied.load(Ordering::Relaxed) {
            Err(CoreError::needs_user_action("Keychain access was denied"))
        } else {
            Ok(())
        }
    }
}

impl SecretStore for FakeSecretStore {
    fn put(&self, key: &SecretKey, value: &Secret<String>) -> Result<(), CoreError> {
        self.check()?;
        lock(&self.items).insert(key.clone(), value.clone());
        Ok(())
    }

    fn get(&self, key: &SecretKey) -> Result<Option<Secret<String>>, CoreError> {
        self.check()?;
        Ok(lock(&self.items).get(key).cloned())
    }

    fn delete(&self, key: &SecretKey) -> Result<(), CoreError> {
        self.check()?;
        lock(&self.items).remove(key);
        Ok(())
    }
}
