//! The only module of wtm-keyhelper allowed to use `unsafe`: FFI to Security.framework, for the Keychain item (ARCHITECTURE §12.1).
//!
//! Owner: Team Steam (WP-1.8a). Pre-declared empty by WP-0.1.
//!
//! FROZEN SOURCE. The Keychain item's ACL trusts this binary by its cdhash (it is ad-hoc
//! signed), so every change here makes the user answer "Always Allow" again. Change it only on
//! purpose; `cargo xtask keyhelper` rebuilds `$DEV/bin/wtm-keyhelper` when the source hash
//! changes, and `--check-stable` proves two clean builds give the same cdhash.
//!
//! Generic passwords in the login (file) keychain: class, service, account; value = the secret's
//! bytes. The same calls as `wtm_sys::keychain`, declared by hand because this crate is std-only.

use std::ffi::c_void;

type OSStatus = i32;
type CFTypeRef = *const c_void;
type CFIndex = isize;
type CFTypeID = usize;

const UTF8: u32 = 0x0800_0100;
pub const NOT_FOUND: i32 = -25300;
const DUPLICATE: i32 = -25299;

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

struct Cf(CFTypeRef);

impl Drop for Cf {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: we own one reference.
            unsafe { CFRelease(self.0) }
        }
    }
}

fn cf_string(s: &str) -> Result<Cf, OSStatus> {
    let n = CFIndex::try_from(s.len()).map_err(|_| -50)?;
    // SAFETY: `s` is valid for `n` bytes.
    let r = unsafe { CFStringCreateWithBytes(std::ptr::null(), s.as_ptr(), n, UTF8, 0) };
    if r.is_null() { Err(-50) } else { Ok(Cf(r)) }
}

fn cf_data(b: &[u8]) -> Result<Cf, OSStatus> {
    let n = CFIndex::try_from(b.len()).map_err(|_| -50)?;
    // SAFETY: `b` is valid for `n` bytes; CFData copies them.
    let r = unsafe { CFDataCreate(std::ptr::null(), b.as_ptr(), n) };
    if r.is_null() { Err(-108) } else { Ok(Cf(r)) }
}

struct Dict(Cf);

impl Dict {
    fn new() -> Result<Dict, OSStatus> {
        // SAFETY: the standard CFType callbacks.
        let d = unsafe {
            CFDictionaryCreateMutable(
                std::ptr::null(),
                0,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            )
        };
        if d.is_null() {
            Err(-108)
        } else {
            Ok(Dict(Cf(d.cast_const())))
        }
    }

    fn set(&self, k: CFTypeRef, v: CFTypeRef) {
        // SAFETY: a live mutable dictionary that retains `k` and `v`.
        unsafe { CFDictionarySetValue(self.0.0.cast_mut(), k, v) }
    }
}

fn query(service: &str, account: &str) -> Result<Dict, OSStatus> {
    let d = Dict::new()?;
    let s = cf_string(service)?;
    let a = cf_string(account)?;
    // SAFETY: Security's constant keys.
    unsafe {
        d.set(kSecClass, kSecClassGenericPassword);
        d.set(kSecAttrService, s.0);
        d.set(kSecAttrAccount, a.0);
    }
    Ok(d)
}

/// The secret, or `Err(NOT_FOUND)`.
pub fn get(service: &str, account: &str) -> Result<Vec<u8>, OSStatus> {
    let q = query(service, account)?;
    // SAFETY: constant keys and values.
    unsafe {
        q.set(kSecReturnData, kCFBooleanTrue);
        q.set(kSecMatchLimit, kSecMatchLimitOne);
    }
    let mut out: CFTypeRef = std::ptr::null();
    // SAFETY: a valid query and an out-pointer for an owned result.
    let st = unsafe { SecItemCopyMatching(q.0.0, &mut out) };
    let out = Cf(out);
    if st != 0 {
        return Err(st);
    }
    // SAFETY: `out` is checked non-null and of type CFData before it is read.
    unsafe {
        if out.0.is_null() || CFGetTypeID(out.0) != CFDataGetTypeID() {
            return Err(-50);
        }
        let n = usize::try_from(CFDataGetLength(out.0)).unwrap_or(0);
        let p = CFDataGetBytePtr(out.0);
        if n == 0 || p.is_null() {
            return Ok(Vec::new());
        }
        Ok(std::slice::from_raw_parts(p, n).to_vec())
    }
}

/// Creates or replaces the item.
pub fn put(service: &str, account: &str, label: &str, secret: &[u8]) -> Result<(), OSStatus> {
    let value = cf_data(secret)?;
    let lbl = cf_string(label)?;
    let add = query(service, account)?;
    // SAFETY: constant keys; live values.
    unsafe {
        add.set(kSecValueData, value.0);
        add.set(kSecAttrLabel, lbl.0);
    }
    // SAFETY: a valid attribute dictionary.
    match unsafe { SecItemAdd(add.0.0, std::ptr::null_mut()) } {
        0 => Ok(()),
        DUPLICATE => {
            let q = query(service, account)?;
            let upd = Dict::new()?;
            // SAFETY: constant key; live value.
            unsafe { upd.set(kSecValueData, value.0) };
            // SAFETY: valid query and update dictionaries.
            match unsafe { SecItemUpdate(q.0.0, upd.0.0) } {
                0 => Ok(()),
                e => Err(e),
            }
        }
        e => Err(e),
    }
}

/// Deletes the item; `Err(NOT_FOUND)` when there was none.
pub fn delete(service: &str, account: &str) -> Result<(), OSStatus> {
    let q = query(service, account)?;
    // SAFETY: a valid query dictionary.
    match unsafe { SecItemDelete(q.0.0) } {
        0 => Ok(()),
        e => Err(e),
    }
}
