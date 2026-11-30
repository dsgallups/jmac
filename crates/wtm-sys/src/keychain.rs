//! Keychain access (Security.framework); dev builds go through `wtm-keyhelper` (§12.1).
//!
//! Owner: WP-1.8a (Steam). Pre-declared empty by WP-0.1.
//!
//! Generic-password items in the user's login keychain, addressed by service + account (the
//! Steam refresh token: service `io.github.dsgallups.jmac.steam`, or
//! `io.github.dsgallups.wintomac.steam.dev-<sha8>` for a non-production root; account =
//! SteamID64). The legacy file keychain is used on purpose: the data-protection keychain needs a
//! `keychain-access-groups` entitlement, which an ad-hoc signed app cannot have. An item's ACL
//! trusts the binary that created it (for an ad-hoc binary: its cdhash), which is why dev builds
//! reach the Keychain only through the frozen-source `wtm-keyhelper` (§12.1 "Keychain access in
//! development") and this in-process path is for release builds.
//!
//! Every call may show a system dialog (a locked keychain, or an "Allow jmac to use…" prompt
//! after an update changed the cdhash). The user answers it; nothing here ever does.
//!
//! The FFI is declared by hand (CoreFoundation + Security C API): it needs no framework feature
//! of the `objc2-*` crates, so this module does not touch `wtm-sys/Cargo.toml`.

use std::fmt;

/// `errSecItemNotFound`.
pub const ERR_ITEM_NOT_FOUND: i32 = -25300;
/// `errSecDuplicateItem`.
pub const ERR_DUPLICATE_ITEM: i32 = -25299;
/// `errSecUserCanceled`: the user clicked Deny / Cancel.
pub const ERR_USER_CANCELED: i32 = -128;
/// `errSecAuthFailed`: wrong keychain password, or access refused.
pub const ERR_AUTH_FAILED: i32 = -25293;
/// `errSecInteractionNotAllowed`: a dialog was needed but no UI is possible.
pub const ERR_INTERACTION_NOT_ALLOWED: i32 = -25308;

/// A Keychain failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeychainError {
    /// The `OSStatus` of the failed call.
    Os(i32),
    /// A service or account that cannot be passed to the Keychain (interior NUL, too long).
    BadInput(&'static str),
    /// Not on macOS.
    Unsupported,
}

impl KeychainError {
    /// The user refused access (Deny, Cancel, or no UI to ask).
    pub fn is_denied(&self) -> bool {
        matches!(
            self,
            KeychainError::Os(ERR_USER_CANCELED | ERR_AUTH_FAILED | ERR_INTERACTION_NOT_ALLOWED)
        )
    }
}

impl fmt::Display for KeychainError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            KeychainError::Os(s) => write!(f, "Keychain error {s}"),
            KeychainError::BadInput(w) => write!(f, "Keychain: invalid {w}"),
            KeychainError::Unsupported => f.write_str("Keychain: not available on this platform"),
        }
    }
}

impl std::error::Error for KeychainError {}

/// Reads a generic password. `Ok(None)` when no such item exists.
pub fn get_generic(service: &str, account: &str) -> Result<Option<Vec<u8>>, KeychainError> {
    imp::get(service, account)
}

/// Creates or replaces a generic password (`label` is what Keychain Access shows).
pub fn set_generic(
    service: &str,
    account: &str,
    label: &str,
    secret: &[u8],
) -> Result<(), KeychainError> {
    imp::set(service, account, label, secret)
}

/// Deletes a generic password. `Ok(false)` when there was none.
pub fn delete_generic(service: &str, account: &str) -> Result<bool, KeychainError> {
    imp::delete(service, account)
}

fn check_input(service: &str, account: &str) -> Result<(), KeychainError> {
    if service.is_empty() || service.len() > 255 || service.contains('\0') {
        return Err(KeychainError::BadInput("service"));
    }
    if account.is_empty() || account.len() > 255 || account.contains('\0') {
        return Err(KeychainError::BadInput("account"));
    }
    Ok(())
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{ERR_DUPLICATE_ITEM, ERR_ITEM_NOT_FOUND, KeychainError, check_input};
    use std::ffi::c_void;

    type OSStatus = i32;
    type CFTypeRef = *const c_void;
    type CFIndex = isize;
    type CFTypeID = usize;

    /// `kCFStringEncodingUTF8`.
    const UTF8: u32 = 0x0800_0100;

    #[repr(C)]
    struct CallBacks {
        _opaque: [u8; 0],
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        static kCFBooleanTrue: CFTypeRef;
        static kCFTypeDictionaryKeyCallBacks: CallBacks;
        static kCFTypeDictionaryValueCallBacks: CallBacks;
        fn CFDictionaryCreateMutable(
            allocator: CFTypeRef,
            capacity: CFIndex,
            key_callbacks: *const CallBacks,
            value_callbacks: *const CallBacks,
        ) -> *mut c_void;
        fn CFDictionarySetValue(dict: *mut c_void, key: CFTypeRef, value: CFTypeRef);
        fn CFStringCreateWithBytes(
            allocator: CFTypeRef,
            bytes: *const u8,
            len: CFIndex,
            encoding: u32,
            external: u8,
        ) -> CFTypeRef;
        fn CFDataCreate(allocator: CFTypeRef, bytes: *const u8, len: CFIndex) -> CFTypeRef;
        fn CFDataGetLength(data: CFTypeRef) -> CFIndex;
        fn CFDataGetBytePtr(data: CFTypeRef) -> *const u8;
        fn CFDataGetTypeID() -> CFTypeID;
        fn CFGetTypeID(cf: CFTypeRef) -> CFTypeID;
        fn CFRelease(cf: CFTypeRef);
    }

    #[link(name = "Security", kind = "framework")]
    unsafe extern "C" {
        static kSecClass: CFTypeRef;
        static kSecClassGenericPassword: CFTypeRef;
        static kSecAttrService: CFTypeRef;
        static kSecAttrAccount: CFTypeRef;
        static kSecAttrLabel: CFTypeRef;
        static kSecValueData: CFTypeRef;
        static kSecReturnData: CFTypeRef;
        static kSecMatchLimit: CFTypeRef;
        static kSecMatchLimitOne: CFTypeRef;
        fn SecItemAdd(attributes: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemCopyMatching(query: CFTypeRef, result: *mut CFTypeRef) -> OSStatus;
        fn SecItemUpdate(query: CFTypeRef, update: CFTypeRef) -> OSStatus;
        fn SecItemDelete(query: CFTypeRef) -> OSStatus;
    }

    /// An owned CF object, released on drop.
    struct Cf(CFTypeRef);

    impl Drop for Cf {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY: we own one reference (a Create/Copy result).
                unsafe { CFRelease(self.0) }
            }
        }
    }

    fn len(n: usize, what: &'static str) -> Result<CFIndex, KeychainError> {
        CFIndex::try_from(n).map_err(|_| KeychainError::BadInput(what))
    }

    fn string(s: &str, what: &'static str) -> Result<Cf, KeychainError> {
        // SAFETY: `s` is valid for `len` bytes; the result is owned (or null on failure).
        let r = unsafe {
            CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), len(s.len(), what)?, UTF8, 0)
        };
        if r.is_null() {
            return Err(KeychainError::BadInput(what));
        }
        Ok(Cf(r))
    }

    fn data(b: &[u8]) -> Result<Cf, KeychainError> {
        // SAFETY: `b` is valid for `len` bytes; CFData copies them.
        let r = unsafe { CFDataCreate(std::ptr::null(), b.as_ptr(), len(b.len(), "secret")?) };
        if r.is_null() {
            return Err(KeychainError::BadInput("secret"));
        }
        Ok(Cf(r))
    }

    /// A mutable CF dictionary that retains its keys and values (so the `Cf`s may drop first).
    struct Dict(Cf);

    impl Dict {
        fn new() -> Result<Dict, KeychainError> {
            // SAFETY: the standard CFType callbacks; the result is owned (or null).
            let d = unsafe {
                CFDictionaryCreateMutable(
                    std::ptr::null(),
                    0,
                    &raw const kCFTypeDictionaryKeyCallBacks,
                    &raw const kCFTypeDictionaryValueCallBacks,
                )
            };
            if d.is_null() {
                return Err(KeychainError::Os(-108)); // memFullErr
            }
            Ok(Dict(Cf(d.cast_const())))
        }

        fn set(&self, key: CFTypeRef, value: CFTypeRef) {
            // SAFETY: a live mutable dictionary; key and value are live CF objects, retained by
            // the dictionary's callbacks.
            unsafe { CFDictionarySetValue(self.0.0.cast_mut(), key, value) }
        }

        fn ptr(&self) -> CFTypeRef {
            self.0.0
        }
    }

    /// The query that addresses one generic password.
    fn query(service: &str, account: &str) -> Result<Dict, KeychainError> {
        check_input(service, account)?;
        let d = Dict::new()?;
        let s = string(service, "service")?;
        let a = string(account, "account")?;
        // SAFETY: reading Security's constant CFString keys.
        unsafe {
            d.set(kSecClass, kSecClassGenericPassword);
            d.set(kSecAttrService, s.0);
            d.set(kSecAttrAccount, a.0);
        }
        Ok(d)
    }

    pub(super) fn get(service: &str, account: &str) -> Result<Option<Vec<u8>>, KeychainError> {
        let q = query(service, account)?;
        // SAFETY: constant keys and values.
        unsafe {
            q.set(kSecReturnData, kCFBooleanTrue);
            q.set(kSecMatchLimit, kSecMatchLimitOne);
        }
        let mut out: CFTypeRef = std::ptr::null();
        // SAFETY: a valid query dictionary and an out-pointer for an owned result.
        let st = unsafe { SecItemCopyMatching(q.ptr(), &mut out) };
        let out = Cf(out);
        match st {
            0 => {}
            ERR_ITEM_NOT_FOUND => return Ok(None),
            e => return Err(KeychainError::Os(e)),
        }
        // SAFETY: `out` is a live CF object (checked non-null and of type CFData below).
        unsafe {
            if out.0.is_null() || CFGetTypeID(out.0) != CFDataGetTypeID() {
                return Err(KeychainError::Os(-50)); // errSecParam: not data
            }
            let n = usize::try_from(CFDataGetLength(out.0)).unwrap_or(0);
            let p = CFDataGetBytePtr(out.0);
            if n == 0 || p.is_null() {
                return Ok(Some(Vec::new()));
            }
            Ok(Some(std::slice::from_raw_parts(p, n).to_vec()))
        }
    }

    pub(super) fn set(
        service: &str,
        account: &str,
        label: &str,
        secret: &[u8],
    ) -> Result<(), KeychainError> {
        let value = data(secret)?;
        let lbl = string(label, "label")?;
        let add = query(service, account)?;
        // SAFETY: constant keys; live values.
        unsafe {
            add.set(kSecValueData, value.0);
            add.set(kSecAttrLabel, lbl.0);
        }
        // SAFETY: a valid attribute dictionary; no result requested.
        let st = unsafe { SecItemAdd(add.ptr(), std::ptr::null_mut()) };
        match st {
            0 => Ok(()),
            ERR_DUPLICATE_ITEM => {
                let q = query(service, account)?;
                let upd = Dict::new()?;
                // SAFETY: constant key; live value.
                unsafe { upd.set(kSecValueData, value.0) };
                // SAFETY: valid query and update dictionaries.
                match unsafe { SecItemUpdate(q.ptr(), upd.ptr()) } {
                    0 => Ok(()),
                    e => Err(KeychainError::Os(e)),
                }
            }
            e => Err(KeychainError::Os(e)),
        }
    }

    pub(super) fn delete(service: &str, account: &str) -> Result<bool, KeychainError> {
        let q = query(service, account)?;
        // SAFETY: a valid query dictionary.
        match unsafe { SecItemDelete(q.ptr()) } {
            0 => Ok(true),
            ERR_ITEM_NOT_FOUND => Ok(false),
            e => Err(KeychainError::Os(e)),
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::KeychainError;

    pub(super) fn get(_: &str, _: &str) -> Result<Option<Vec<u8>>, KeychainError> {
        Err(KeychainError::Unsupported)
    }
    pub(super) fn set(_: &str, _: &str, _: &str, _: &[u8]) -> Result<(), KeychainError> {
        Err(KeychainError::Unsupported)
    }
    pub(super) fn delete(_: &str, _: &str) -> Result<bool, KeychainError> {
        Err(KeychainError::Unsupported)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // No test here touches the real Keychain (an unattended run must never raise a Keychain
    // dialog, CLAUDE.md hard rule 9). Input validation fails before any Security call.
    #[test]
    fn secret_keychain_refuses_bad_service_and_account_before_any_call() {
        assert_eq!(
            get_generic("", "1"),
            Err(KeychainError::BadInput("service"))
        );
        assert_eq!(
            delete_generic("svc", "a\0b"),
            Err(KeychainError::BadInput("account"))
        );
        assert_eq!(
            set_generic(&"s".repeat(300), "1", "l", b"x"),
            Err(KeychainError::BadInput("service"))
        );
    }

    #[test]
    fn secret_keychain_denials_are_recognised() {
        assert!(KeychainError::Os(ERR_USER_CANCELED).is_denied());
        assert!(KeychainError::Os(ERR_INTERACTION_NOT_ALLOWED).is_denied());
        assert!(!KeychainError::Os(ERR_ITEM_NOT_FOUND).is_denied());
        assert_eq!(
            KeychainError::Os(-25300).to_string(),
            "Keychain error -25300"
        );
    }
}
