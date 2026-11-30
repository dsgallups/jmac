//! Activation: `yieldActivation`, `NSRunningApplication.activate`, the safe wrappers `frontmost-host` uses, and the focus-state probe (ARCHITECTURE §11.6).
//!
//! Owner: WP-1.4 (Platform) in M1; WP-4.2 (Supervisor) from M4. Pre-declared empty by WP-0.1.
//!
//! The hand-off of §7.4 step 8: when a game's first window appears, the frontmost wintomac
//! yields activation to it (`-[NSApplication yieldActivationToApplication:]`) and asks it to
//! activate (`-[NSRunningApplication activateFromApplication:options:]`), without `open -b`
//! (R13). A CLI or test process has no `NSApplication` to yield from: [`hand_off`] then answers
//! [`ActivationError::NoApp`] and the outcome records `focus=cli`.
//!
//! - [`frontmost_pid`] asks the Process Manager on every call (`GetFrontProcess`), so it is live
//!   in a process that never runs an AppKit run loop (`NSWorkspace.frontmostApplication` only
//!   updates through main-run-loop notifications).
//! - [`hand_off`] runs on the main thread: directly when called there, otherwise dispatched to
//!   the main queue and waited for (bounded). The app's main thread runs that queue.
//! - [`focus_state`] is the `focus=` probe of every `outcome.json` (§19).
//! - [`terminate_app`] quits the app the way the system does, and [`install_should_terminate`]
//!   with [`reply_to_should_terminate`] lets the app answer the system's quit later, after its
//!   games stopped, without blocking the main thread. A repeat quit while AppKit waits for that
//!   answer is dropped ([`HookInstalled`]).
//! - [`ls_app_info`], [`ls_app_info_of_pid`], [`ls_find`] and [`ls_front`] read `lsappinfo`
//!   (bounded): an app's display name, which only R1's checks read, and the record the tests
//!   compare with. They read the whole record, the one form macOS 26 and 27 print alike;
//!   [`parse_ls_app_info`] also reads both versions' `-only <key>` forms.
//!
//! These are the wrappers WP-0.4's `frontmost-host` and `wtm_testkit::host` switch to
//! (contract-changes "WP-0.4" item 3): `yield_to`, `activate`, `frontmost_pid`.

use crate::spawn::{ToolError, run_tool};
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, Imp, MessageReceiver, Sel};
use objc2::{ClassType, MainThreadMarker, msg_send, sel};
use objc2_app_kit::{
    NSApplication, NSApplicationActivationOptions, NSApplicationActivationPolicy,
    NSApplicationTerminateReply, NSRunningApplication,
};
use std::ffi::{CStr, c_void};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{OnceLock, mpsc};
use std::time::Duration;
use wtm_model::FocusState;

/// Why a hand-off did not happen.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ActivationError {
    /// This process is not a regular (Dock) app: a CLI or a test. Record `focus=cli`.
    #[error("this process is not a regular app, so it has no activation to yield (focus=cli)")]
    NoApp,
    /// No running application has that pid (it has not finished launching, or it exited).
    #[error("no running application with pid {0}")]
    NoTarget(i32),
    /// The call needs the main thread and the main queue did not run it in time.
    #[error("the main thread did not run the activation within {0:?}")]
    MainThreadBusy(Duration),
    /// The system refused the activation request.
    #[error("the system refused to activate pid {0}")]
    Refused(i32),
}

/// What [`hand_off`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HandOff {
    pub target: i32,
    /// `yieldActivationToApplication:` was called (only a regular app can).
    pub yielded: bool,
    /// `activateFromApplication:options:` returned YES.
    pub activated: bool,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
struct ProcessSerialNumber {
    high: u32,
    low: u32,
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    // HIServices/Processes.h. Deprecated since 10.9 but present and live, unlike NSWorkspace's
    // cached `frontmostApplication` in a process without a main run loop.
    fn GetFrontProcess(psn: *mut ProcessSerialNumber) -> i16;
    fn GetProcessPID(psn: *const ProcessSerialNumber, pid: *mut libc::pid_t) -> i32;
}

/// The pid of the frontmost application, if any (`None` while loginwindow is in front of a
/// locked screen still returns loginwindow's pid; callers combine it with the lock state).
pub fn frontmost_pid() -> Option<i32> {
    let mut psn = ProcessSerialNumber::default();
    // SAFETY: a valid out-pointer.
    if unsafe { GetFrontProcess(&mut psn) } != 0 {
        return None;
    }
    let mut pid: libc::pid_t = 0;
    // SAFETY: `psn` was filled above; `pid` is a valid out-pointer.
    if unsafe { GetProcessPID(&psn, &mut pid) } != 0 || pid <= 0 {
        return None;
    }
    Some(pid)
}

fn running(pid: i32) -> Option<Retained<NSRunningApplication>> {
    NSRunningApplication::runningApplicationWithProcessIdentifier(pid)
}

/// Whether this process is a regular app that owns activation it can yield.
pub fn can_yield() -> bool {
    NSRunningApplication::currentApplication().activationPolicy()
        == NSApplicationActivationPolicy::Regular
}

/// Whether `pid` is a running application that has finished launching (LaunchServices knows it).
pub fn is_running_app(pid: i32) -> bool {
    running(pid).is_some_and(|a| a.isFinishedLaunching())
}

/// The bundle identifier of the running application `pid`.
pub fn bundle_id_of(pid: i32) -> Option<String> {
    running(pid)?.bundleIdentifier().map(|s| s.to_string())
}

/// Asks `pid` to activate on behalf of this process (any thread; NSRunningApplication is
/// thread-safe). Without a preceding yield the system may refuse.
pub fn activate(pid: i32) -> Result<bool, ActivationError> {
    let target = running(pid).ok_or(ActivationError::NoTarget(pid))?;
    let me = NSRunningApplication::currentApplication();
    Ok(target.activateFromApplication_options(&me, NSApplicationActivationOptions::empty()))
}

/// `NSApp.yieldActivationToApplication(target)`. Main thread only; a non-app process answers
/// [`ActivationError::NoApp`] without creating an `NSApplication`.
pub fn yield_to(mtm: MainThreadMarker, pid: i32) -> Result<(), ActivationError> {
    if !can_yield() {
        return Err(ActivationError::NoApp);
    }
    let target = running(pid).ok_or(ActivationError::NoTarget(pid))?;
    NSApplication::sharedApplication(mtm).yieldActivationToApplication(&target);
    Ok(())
}

fn hand_off_on_main(mtm: MainThreadMarker, pid: i32) -> Result<HandOff, ActivationError> {
    yield_to(mtm, pid)?;
    let activated = activate(pid)?;
    Ok(HandOff {
        target: pid,
        yielded: true,
        activated,
    })
}

// libdispatch: the main queue is a global object; `dispatch_get_main_queue()` is a macro for its
// address.
#[repr(C)]
struct DispatchQueueS {
    _private: [u8; 0],
}

unsafe extern "C" {
    static _dispatch_main_q: DispatchQueueS;
    fn dispatch_async_f(
        queue: *const DispatchQueueS,
        context: *mut c_void,
        work: extern "C" fn(*mut c_void),
    );
}

struct Job {
    pid: i32,
    reply: mpsc::Sender<Result<HandOff, ActivationError>>,
}

extern "C" fn run_job(ctx: *mut c_void) {
    // SAFETY: `ctx` is the Box<Job> leaked by `hand_off` and is consumed exactly once, here.
    let job = unsafe { Box::from_raw(ctx.cast::<Job>()) };
    let result = match MainThreadMarker::new() {
        Some(mtm) => hand_off_on_main(mtm, job.pid),
        // The main queue always runs on the main thread; keep the type honest anyway.
        None => Err(ActivationError::MainThreadBusy(Duration::ZERO)),
    };
    let _ = job.reply.send(result);
}

/// The §7.4 step 8 hand-off to `pid`: yield, then activate. From the main thread it runs at once;
/// from any other thread it is dispatched to the main queue and waited for up to `wait`.
pub fn hand_off(pid: i32, wait: Duration) -> Result<HandOff, ActivationError> {
    if !can_yield() {
        return Err(ActivationError::NoApp);
    }
    if let Some(mtm) = MainThreadMarker::new() {
        return hand_off_on_main(mtm, pid);
    }
    let (tx, rx) = mpsc::channel();
    let job = Box::into_raw(Box::new(Job { pid, reply: tx }));
    // SAFETY: the main queue is a process-global static; `job` is a valid heap pointer that
    // `run_job` takes ownership of.
    unsafe { dispatch_async_f(&_dispatch_main_q, job.cast(), run_job) };
    rx.recv_timeout(wait)
        .unwrap_or(Err(ActivationError::MainThreadBusy(wait)))
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopPerformBlock(rl: *mut c_void, mode: *const c_void, block: &block2::Block<dyn Fn()>);
    fn CFRunLoopWakeUp(rl: *mut c_void);
}

/// Runs `work` on the main thread from the main run loop's block list, in its common modes: what
/// AppKit does with the Apple Event quit (`_handleAEQuit` is such a block).
///
/// Not the main queue. A `terminate:` sent from a main-queue block runs AppKit's wait for a
/// "later" answer inside that block, and the main queue, being serial, is not drained again until
/// it returns: neither the answer nor anything else queued there (a WebKit or activation hop) would
/// run (`examples/quit_probe.rs --from-main-queue`). Not a closure handed to the event loop either:
/// those run inside tao's event callback, and `applicationWillTerminate:` waits for that same
/// callback's lock, for ever.
fn perform_on_main(work: fn(MainThreadMarker)) {
    let block = block2::RcBlock::new(move || {
        if let Some(mtm) = MainThreadMarker::new() {
            work(mtm);
        }
    });
    // SAFETY: the main run loop and the common-modes constant are process-global; the run loop
    // copies (retains) the block.
    unsafe {
        let main = CFRunLoopGetMain();
        CFRunLoopPerformBlock(main, kCFRunLoopCommonModes, &block);
        CFRunLoopWakeUp(main);
    }
}

/// Queues `NSApp.terminate(nil)` for the main thread (any thread): the message Cmd-Q, the Quit
/// menu item and Dock Quit send, sent the way the Dock's Apple Event is ([`perform_on_main`]).
/// AppKit asks `applicationShouldTerminate:` ([`install_should_terminate`]), then posts
/// `applicationWillTerminate:` and ends the process with status 0 without returning from its run
/// loop, so nothing after an event loop's `run` runs. `false` when this process is not a regular
/// app, and nothing is queued.
pub fn terminate_app() -> bool {
    if !can_yield() {
        return false;
    }
    perform_on_main(|mtm| NSApplication::sharedApplication(mtm).terminate(None));
    true
}

// ------------------------------------------------------------------------------------------------
// applicationShouldTerminate:

/// What the app answers when AppKit asks whether it may quit (`applicationShouldTerminate:`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TerminateReply {
    /// `NSTerminateNow`: AppKit goes on to `applicationWillTerminate:` and ends the process.
    Now,
    /// `NSTerminateLater`: the app calls [`reply_to_should_terminate`] when it is ready. AppKit
    /// keeps running the main run loop meanwhile (`NSModalPanelRunLoopMode`, one of the common
    /// modes), so the event loop's sources, WebKit and, unless `terminate:` came from a main-queue
    /// block, the main queue keep working.
    Later,
}

/// Why [`install_should_terminate`] installed nothing.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TerminateHookError {
    /// No `NSApplication` exists in this process (a CLI or a test), and none is created.
    #[error("this process has no NSApplication")]
    NoApp,
    #[error("the hook is installed from the main thread only")]
    NotMainThread,
    #[error("the application has no delegate")]
    NoDelegate,
    /// The delegate's class answers the question itself (a newer event loop): its answer stays.
    #[error("the delegate class {0} already answers applicationShouldTerminate:")]
    AlreadyAnswered(String),
    #[error("a hook is installed already")]
    AlreadyInstalled,
    #[error("the runtime refused to add applicationShouldTerminate: to {0}")]
    Refused(String),
}

/// What [`install_should_terminate`] put in place besides the answer: the guards that keep a
/// repeat quit away from AppKit while it waits for a [`TerminateReply::Later`]. AppKit's wait
/// (`-[NSApplication _shouldTerminate]`) dispatches every event, so a second Cmd-Q or Quit menu
/// item reaches `terminate:`, which then ends the process at once ("Unexpected call to terminate:
/// while still determining whether to terminate. Will force immediate termination."). A second
/// quit Apple Event (Dock Quit again) reaches `_handleAEQuit`, which asks `_shouldTerminate` again
/// and crashes the process ("Unexpected reentrant check whether app should terminate."). Each
/// guard drops such a repeat; the quit that waits goes on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HookInstalled {
    /// A `terminate:` while AppKit waits is dropped.
    pub drops_repeat_terminate: bool,
    /// A quit Apple Event (`-[NSApplication _handleAEQuit]`) while AppKit waits is dropped.
    pub drops_repeat_quit_event: bool,
}

type TerminateHook = Box<dyn Fn() -> TerminateReply + Send + Sync>;

static TERMINATE_HOOK: OnceLock<TerminateHook> = OnceLock::new();

/// AppKit waits for the hook's "later" answer: set when the hook answers
/// [`TerminateReply::Later`], cleared on the main thread just before the reply reaches AppKit.
static AWAITING_REPLY: AtomicBool = AtomicBool::new(false);

/// How many repeat quits the guards dropped ([`dropped_repeat_quits`]).
static DROPPED_REPEATS: AtomicU32 = AtomicU32::new(0);

/// Where the guards forward a quit they let through: the superclass of the app's own class
/// (`NSApplication` under tao's `TaoApp`).
static APP_SUPERCLASS: OnceLock<&'static AnyClass> = OnceLock::new();

/// The private method AppKit's quit Apple Event handler sends (from
/// `_handleCoreEvent:withReplyEvent:` and `handleQuitScriptCommand:`): `- (OSErr)_handleAEQuit`.
/// It asks `_shouldTerminate` itself, not through `terminate:`. It is guarded only where
/// `NSApplication` has it with that shape (`s@:`).
const AE_QUIT: &CStr = c"_handleAEQuit";

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    /// AppKit's `NSApp` global: the shared application, null until one is created.
    #[link_name = "NSApp"]
    static mut NS_APP: *mut AnyObject;
}

/// Whether this process has an `NSApplication` (without creating one).
fn has_app() -> bool {
    // SAFETY: a plain read of AppKit's global pointer; AppKit sets it once, at
    // `sharedApplication`.
    !unsafe { (&raw const NS_APP).read() }.is_null()
}

extern "C-unwind" fn should_terminate(
    _this: *mut AnyObject,
    _sel: Sel,
    _sender: *mut AnyObject,
) -> NSApplicationTerminateReply {
    // A panic must not unwind into AppKit: the quit then goes ahead.
    let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        TERMINATE_HOOK
            .get()
            .map_or(TerminateReply::Now, |hook| hook())
    }))
    .unwrap_or(TerminateReply::Now);
    match reply {
        TerminateReply::Now => NSApplicationTerminateReply::TerminateNow,
        TerminateReply::Later => {
            // AppKit's wait starts as this returns.
            AWAITING_REPLY.store(true, Ordering::Release);
            NSApplicationTerminateReply::TerminateLater
        }
    }
}

/// Whether a repeat quit arriving now is to be dropped (AppKit waits for the answer); counts it.
fn drop_repeat() -> bool {
    let waiting = AWAITING_REPLY.load(Ordering::Acquire);
    if waiting {
        DROPPED_REPEATS.fetch_add(1, Ordering::Relaxed);
    }
    waiting
}

/// `terminate:` on the app's class: dropped while AppKit waits for a "later" answer, otherwise
/// `NSApplication`'s.
extern "C-unwind" fn guarded_terminate(this: *mut AnyObject, sel: Sel, sender: *mut AnyObject) {
    if drop_repeat() || this.is_null() {
        return;
    }
    if let Some(sup) = APP_SUPERCLASS.get().copied() {
        // SAFETY: `NSApplication`'s own `terminate:` (`v@:@`), sent to the receiver and with the
        // sender AppKit passed.
        unsafe { MessageReceiver::send_super_message(this, sup, sel, (sender,)) }
    }
}

/// `_handleAEQuit` on the app's class: dropped while AppKit waits for a "later" answer (the Apple
/// Event is answered `noErr`), otherwise `NSApplication`'s.
extern "C-unwind" fn guarded_ae_quit(this: *mut AnyObject, sel: Sel) -> i16 {
    if drop_repeat() || this.is_null() {
        return 0;
    }
    match APP_SUPERCLASS.get().copied() {
        // SAFETY: `NSApplication`'s own method for this selector, `s@:` (checked when the guard
        // was installed), sent to the receiver AppKit passed.
        Some(sup) => unsafe { MessageReceiver::send_super_message(this, sup, sel, ()) },
        None => 0,
    }
}

/// How many repeat quits (a `terminate:` or a quit Apple Event) arrived while AppKit waited for
/// a "later" answer, and were dropped.
pub fn dropped_repeat_quits() -> u32 {
    DROPPED_REPEATS.load(Ordering::Relaxed)
}

/// Adds `imp` as `class`'s own method for `selector`, overriding the superclass's. `false` when
/// the class defines it itself or the runtime refuses.
///
/// # Safety
/// `imp` has the method's signature, which `types` spells.
unsafe fn add_override(class: &AnyClass, selector: Sel, imp: Imp, types: &CStr) -> bool {
    // SAFETY: `class` is a registered class, the selector and the type string are valid, and
    // `imp` lives for the process with the signature `types` spells (the caller's part).
    unsafe {
        objc2::ffi::class_addMethod(
            std::ptr::from_ref(class).cast_mut(),
            selector,
            imp,
            types.as_ptr(),
        )
    }
    .as_bool()
}

/// Whether `class` is `base` or inherits from it.
fn descends_from(class: &AnyClass, base: &AnyClass) -> bool {
    let mut c = Some(class);
    while let Some(k) = c {
        if std::ptr::eq(k, base) {
            return true;
        }
        c = k.superclass();
    }
    false
}

/// Installs the repeat-quit guards ([`HookInstalled`]) on the app's own class (tao's `TaoApp`),
/// overriding `NSApplication`'s methods there. A plain `NSApplication` gets none: that would mean
/// replacing AppKit's own methods.
fn install_repeat_guards(app: &NSApplication) -> HookInstalled {
    let none = HookInstalled {
        drops_repeat_terminate: false,
        drops_repeat_quit_event: false,
    };
    // `-class`, not the isa: a key-value observer gives the object a class of its own for a
    // while, and a method added there would go with the observer.
    // SAFETY: `class` takes no argument and returns the receiver's class.
    let class: *const AnyClass = unsafe { msg_send![app, class] };
    // SAFETY: a class object lives for the process.
    let Some(class) = (unsafe { class.as_ref() }) else {
        return none;
    };
    let base = NSApplication::class();
    let Some(sup) = class.superclass() else {
        return none;
    };
    if std::ptr::eq(class, base) || !descends_from(class, base) || APP_SUPERCLASS.set(sup).is_err()
    {
        return none;
    }
    type Terminate = extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject);
    type AeQuit = extern "C-unwind" fn(*mut AnyObject, Sel) -> i16;
    // SAFETY: an IMP is called with the method's own signature (receiver, selector, arguments):
    // `Terminate` for `terminate:` (`v@:@`); the runtime stores the pointer untyped.
    let terminate = unsafe {
        add_override(
            class,
            sel!(terminate:),
            std::mem::transmute::<Terminate, Imp>(guarded_terminate),
            c"v@:@",
        )
    };
    let ae_quit = Sel::register(AE_QUIT);
    let ae_quit_known = sup
        .instance_method(ae_quit)
        .is_some_and(|m| m.arguments_count() == 2 && m.return_type().to_bytes() == b"s");
    // SAFETY: as above, `AeQuit` for `_handleAEQuit` (`s@:`, just checked on `NSApplication`).
    let quit_event = ae_quit_known
        && unsafe {
            add_override(
                class,
                ae_quit,
                std::mem::transmute::<AeQuit, Imp>(guarded_ae_quit),
                c"s@:",
            )
        };
    HookInstalled {
        drops_repeat_terminate: terminate,
        drops_repeat_quit_event: quit_event,
    }
}

/// Makes `hook` the answer to `applicationShouldTerminate:`, which every normal quit of a Mac app
/// asks first: Cmd-Q, the Quit menu item, Dock Quit and the system's quit at logout, restart and
/// shutdown (all `terminate:`). Without an answer AppKit goes straight to
/// `applicationWillTerminate:` and ends the process from inside it.
///
/// `hook` runs on the main thread, inside AppKit's `terminate:`, and must not block: answer
/// [`TerminateReply::Later`], do the work elsewhere, then call [`reply_to_should_terminate`].
/// While AppKit waits for that reply, a repeat quit is dropped ([`HookInstalled`]), so the hook is
/// asked once per quit.
///
/// The event loop's delegate class (tao's) declares no such method, so it is added to that class
/// at run time, and the delegate is set again so AppKit sees the new method. The guards are added
/// to the app's class the same way. Call this from the main thread once the delegate exists and
/// before the run loop starts (before `applicationDidFinishLaunching:`). A class that already
/// answers keeps its answer ([`TerminateHookError::AlreadyAnswered`]); nothing is installed
/// outside an app.
pub fn install_should_terminate(
    hook: impl Fn() -> TerminateReply + Send + Sync + 'static,
) -> Result<HookInstalled, TerminateHookError> {
    if !has_app() {
        return Err(TerminateHookError::NoApp);
    }
    let mtm = MainThreadMarker::new().ok_or(TerminateHookError::NotMainThread)?;
    let app = NSApplication::sharedApplication(mtm);
    let delegate = app.delegate().ok_or(TerminateHookError::NoDelegate)?;
    let object: &AnyObject = (*delegate).as_ref();
    let class: &'static AnyClass = object.class();
    let name = class.name().to_string_lossy().into_owned();
    let selector = sel!(applicationShouldTerminate:);
    if class.responds_to(selector) {
        return Err(TerminateHookError::AlreadyAnswered(name));
    }
    TERMINATE_HOOK
        .set(Box::new(hook))
        .map_err(|_| TerminateHookError::AlreadyInstalled)?;
    type Method =
        extern "C-unwind" fn(*mut AnyObject, Sel, *mut AnyObject) -> NSApplicationTerminateReply;
    // SAFETY: an IMP is called with the method's own signature (receiver, selector, argument),
    // which is `Method`'s; the runtime stores the pointer untyped.
    let imp = unsafe { std::mem::transmute::<Method, Imp>(should_terminate) };
    // `- (NSApplicationTerminateReply)applicationShouldTerminate:(NSApplication *)sender`:
    // NSUInteger (`Q` on 64-bit), self, _cmd, an object.
    // SAFETY: `imp` has the signature `Q@:@` spells, and lives for the process.
    if !unsafe { add_override(class, selector, imp, c"Q@:@") } {
        return Err(TerminateHookError::Refused(name));
    }
    // AppKit may note what a delegate answers when it is set; set it again so it sees the new
    // method. Nothing has been delivered yet (the run loop has not started), and the delegate
    // stays alive meanwhile: the event loop owns it.
    app.setDelegate(None);
    app.setDelegate(Some(&delegate));
    Ok(install_repeat_guards(&app))
}

/// Answers a [`TerminateReply::Later`] from any thread: `replyToApplicationShouldTerminate:` on
/// the main thread, from the main run loop's block list ([`perform_on_main`]), which AppKit's wait
/// for the answer runs whatever sent `terminate:`. With `quit`, AppKit goes on to
/// `applicationWillTerminate:` and ends the process. `false` (nothing queued) in a process without
/// an `NSApplication`; AppKit ignores a reply nobody waits for.
pub fn reply_to_should_terminate(quit: bool) -> bool {
    if !has_app() {
        return false;
    }
    // The guards stand down first: AppKit's own end of the quit sends `terminate:` again (the
    // Apple Event's way does), and that one must go through.
    if quit {
        perform_on_main(|mtm| {
            AWAITING_REPLY.store(false, Ordering::Release);
            NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(true);
        });
    } else {
        perform_on_main(|mtm| {
            AWAITING_REPLY.store(false, Ordering::Release);
            NSApplication::sharedApplication(mtm).replyToApplicationShouldTerminate(false);
        });
    }
    true
}

/// The pure `focus=` rule (§19): `locked` when nobody can see the screen; `cli` without a target
/// app (a CLI or test process); `frontmost` when the target is the frontmost app; otherwise
/// `user-active-elsewhere`.
pub fn decide_focus(locked: bool, target: Option<i32>, frontmost: Option<i32>) -> FocusState {
    if locked {
        return FocusState::ScreenLocked;
    }
    match target {
        None => FocusState::Cli,
        Some(t) if frontmost == Some(t) => FocusState::Frontmost,
        Some(_) => FocusState::UserActiveElsewhere,
    }
}

/// The focus-state probe for a session whose game has pid `target` (`None`: nothing to focus).
pub fn focus_state(target: Option<i32>) -> FocusState {
    let locked = crate::screenlock::is_locked();
    let front = if locked || target.is_none() {
        None
    } else {
        frontmost_pid()
    };
    decide_focus(locked, target, front)
}

/// `lsappinfo`: LaunchServices' own account of the running apps, the identity the Dock and
/// Cmd+Tab show (R1's check). Every reader in the workspace goes through [`ls_app_info`],
/// [`ls_find`] and [`ls_front`], or parses with [`parse_ls_app_info`] and [`parse_ls_asns`].
pub const LSAPPINFO: &str = "/usr/bin/lsappinfo";

/// What `lsappinfo info` says about one running app.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LsAppInfo {
    /// The name the app checked in with (`LSDisplayName`; for a shim, its `CFBundleName`).
    pub name: Option<String>,
    /// `CFBundleIdentifier`; `None` for an unbundled process.
    pub bundle_id: Option<String>,
    pub pid: Option<i32>,
}

/// `lsappinfo info <target>` (an ASN from [`ls_find`] or [`ls_front`], or a pid), bounded by
/// `deadline`. It asks for the whole record, never `-only <key>`: the record has the same shape on
/// macOS 26 and 27, while macOS 27 changed what `-only` prints ([`parse_ls_app_info`]).
/// `Ok(None)`: LaunchServices knows no such app (`lsappinfo` prints nothing).
pub fn ls_app_info(target: &str, deadline: Duration) -> Result<Option<LsAppInfo>, ToolError> {
    let out = run_tool(LSAPPINFO, &["info", target], deadline)?;
    Ok(parse_ls_app_info(&out.stdout))
}

/// The record of the app running as `pid` ([`ls_app_info`] with the pid): `None` when
/// LaunchServices knows no app with that pid, the tool failed or ran out of time, or the record
/// names another pid.
pub fn ls_app_info_of_pid(pid: i32, deadline: Duration) -> Option<LsAppInfo> {
    if pid <= 0 {
        return None;
    }
    let info = ls_app_info(&pid.to_string(), deadline).ok()??;
    info.pid.is_none_or(|p| p == pid).then_some(info)
}

/// `lsappinfo find <query>` (`pid=<n>`, `bundleid=<id>`), bounded by `deadline`: the ASNs of the
/// apps that match, empty when none does.
pub fn ls_find(query: &str, deadline: Duration) -> Result<Vec<String>, ToolError> {
    let out = run_tool(LSAPPINFO, &["find", query], deadline)?;
    Ok(parse_ls_asns(&out.stdout))
}

/// `lsappinfo front`, bounded by `deadline`: the ASN of the frontmost app.
pub fn ls_front(deadline: Duration) -> Result<Option<String>, ToolError> {
    let out = run_tool(LSAPPINFO, &["front"], deadline)?;
    Ok(parse_ls_asns(&out.stdout).into_iter().next())
}

/// The ASNs in `lsappinfo find`/`front` output, each as `ASN:0x<hi>-0x<lo>:`, a form
/// `lsappinfo info` takes. `find` appends the name (`ASN:0x0-0x3a53a5-"Activity_Monitor":`, on
/// macOS 26 and 27); `front` does not (`ASN:0x0-0x66066:`). Nothing matched: no ASN (`find`
/// prints an empty line).
pub fn parse_ls_asns(text: &str) -> Vec<String> {
    fn hex_len(s: &str) -> usize {
        s.strip_prefix("0x").map_or(0, |r| {
            let digits = r.bytes().take_while(u8::is_ascii_hexdigit).count();
            if digits == 0 { 0 } else { 2 + digits }
        })
    }
    let mut asns = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("ASN:") {
        rest = &rest[at + 4..];
        let hi = hex_len(rest);
        if hi == 0 || !rest[hi..].starts_with('-') {
            continue;
        }
        let lo = hex_len(&rest[hi + 1..]);
        if lo == 0 {
            continue;
        }
        asns.push(format!("ASN:{}:", &rest[..hi + 1 + lo]));
    }
    asns
}

/// Parses `lsappinfo info` output in every form it has had:
///
/// - **The record** (`info <target>`, the same on macOS 26 and 27; `lsappinfo list` entries too,
///   after their `<n>) ` index): a head line `"<name>" ASN:0x…:`, then `bundleID="<id>"` (or
///   `bundleID=[ NULL ]`) and `pid = <n> …` among its indented lines. macOS 27 adds `token=[…]`
///   after the pid.
/// - **macOS 27's `-only <key>`**: the same record with every other field `[ NULL ]`. `-only name`
///   keeps the head's name; `-only pid` prints the head as `[ NULL ]  [ NULL ]` and keeps the
///   `pid = <n>` line.
/// - **macOS 26's `-only <key>`**: `"LSDisplayName"="<name>"`, `"CFBundleIdentifier"="<id>"`,
///   `"pid"=<n>`.
///
/// Only the first record counts. `None` when the text names nothing (no such app).
pub fn parse_ls_app_info(text: &str) -> Option<LsAppInfo> {
    let mut info = LsAppInfo::default();
    let mut lines = text.lines().map(str::trim).filter(|l| !l.is_empty());
    if let Some(head) = lines.next() {
        info.name = ls_record_name(head);
    }
    for line in lines {
        if ls_record_name(line).is_some() {
            break; // the next record's head (`lsappinfo list`)
        }
        if let Some(v) = line.strip_prefix("bundleID=") {
            info.bundle_id = info.bundle_id.or_else(|| ls_quoted(v));
        } else if let Some(v) = line.strip_prefix("pid = ") {
            info.pid = info
                .pid
                .or_else(|| v.split_whitespace().next()?.parse().ok());
        }
    }
    let keyed = |key: &str| text.split(&format!("\"{key}\"=")).nth(1);
    info.name = info.name.or_else(|| ls_quoted(keyed("LSDisplayName")?));
    info.bundle_id = info
        .bundle_id
        .or_else(|| ls_quoted(keyed("CFBundleIdentifier")?));
    info.pid = info.pid.or_else(|| {
        let rest = keyed("pid")?;
        let end = rest.bytes().take_while(u8::is_ascii_digit).count();
        rest[..end].parse().ok()
    });
    (info != LsAppInfo::default()).then_some(info)
}

/// The name in a record's head line (`"<name>" ASN:0x…: (in front)`, `lsappinfo list`'s
/// `12) "<name>" ASN:…`); `None` for `[ NULL ]  ASN:…` and for any other line. The name ends at
/// the last quote followed by the ASN, so a name with a quote in it stays whole.
fn ls_record_name(line: &str) -> Option<String> {
    let line = match line.split_once(") ") {
        Some((n, rest)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => rest,
        _ => line,
    };
    let rest = line.strip_prefix('"')?;
    let (end, _) = rest.rmatch_indices('"').find(|&(i, _)| {
        let after = &rest[i + 1..];
        after.starts_with(char::is_whitespace)
            && (after.trim_start().starts_with("ASN:")
                || after.trim_start().starts_with("[ NULL ]"))
    })?;
    Some(rest[..end].to_owned()).filter(|n| !n.is_empty())
}

/// `"<value>"` at the start of `v` (`[ NULL ]` and `""`: `None`).
fn ls_quoted(v: &str) -> Option<String> {
    let rest = v.trim_start().strip_prefix('"')?;
    let value = &rest[..rest.find('"')?];
    (!value.is_empty()).then(|| value.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminate_needs_a_regular_app() {
        assert!(!terminate_app(), "a test process queues nothing");
    }

    #[test]
    fn a_test_process_has_no_quit_to_answer() {
        assert!(!has_app(), "a test process has no NSApplication");
        assert_eq!(
            install_should_terminate(|| TerminateReply::Later),
            Err(TerminateHookError::NoApp)
        );
        assert!(TERMINATE_HOOK.get().is_none(), "nothing installed");
        assert!(APP_SUPERCLASS.get().is_none(), "no guard either");
        assert!(!reply_to_should_terminate(true), "nothing queued");
        assert_eq!(dropped_repeat_quits(), 0);
        assert!(!has_app(), "and none was created");
    }

    #[test]
    fn focus_rule() {
        assert_eq!(
            decide_focus(true, Some(5), Some(5)),
            FocusState::ScreenLocked
        );
        assert_eq!(decide_focus(false, None, Some(5)), FocusState::Cli);
        assert_eq!(decide_focus(false, Some(5), Some(5)), FocusState::Frontmost);
        assert_eq!(
            decide_focus(false, Some(5), Some(6)),
            FocusState::UserActiveElsewhere
        );
        assert_eq!(
            decide_focus(false, Some(5), None),
            FocusState::UserActiveElsewhere
        );
    }

    #[test]
    fn a_test_process_has_no_activation_to_yield() {
        assert!(!can_yield());
        let me = i32::try_from(std::process::id()).unwrap();
        assert_eq!(
            hand_off(me, Duration::from_millis(100)),
            Err(ActivationError::NoApp)
        );
        // Not a LaunchServices app either.
        assert!(!is_running_app(me));
        assert_eq!(activate(me), Err(ActivationError::NoTarget(me)));
        // A test is never the frontmost app.
        assert_ne!(frontmost_pid(), Some(me));
        let f = focus_state(Some(me));
        assert!(
            matches!(
                f,
                FocusState::ScreenLocked | FocusState::UserActiveElsewhere
            ),
            "{f:?}"
        );
        assert!(matches!(
            focus_state(None),
            FocusState::ScreenLocked | FocusState::Cli
        ));
    }

    #[test]
    fn the_frontmost_app_is_the_one_launchservices_names() {
        // `lsappinfo front` and the Process Manager agree (loginwindow while locked).
        let Some(pid) = frontmost_pid() else {
            panic!("no frontmost process in a GUI login session");
        };
        assert!(pid > 0);
        // The pid comes from the whole record: macOS 27's `info -only pid <front ASN>` has no
        // `"pid"=` key and no ASN in its head (`LS27_ONLY_PID`).
        let asn = ls_front(LIVE)
            .unwrap()
            .expect("lsappinfo names a front app");
        let info = ls_app_info(&asn, LIVE)
            .unwrap()
            .expect("a record for the front ASN");
        assert_eq!(info.pid, Some(pid), "{asn}: {info:?}");
        assert!(info.name.is_some(), "{info:?}");
        // The same app, asked by pid and by `find`.
        assert_eq!(ls_app_info_of_pid(pid, LIVE).as_ref(), Some(&info));
        assert_eq!(ls_find(&format!("pid={pid}"), LIVE).unwrap(), vec![asn]);
        assert_eq!(info.bundle_id, bundle_id_of(pid), "{info:?}");
        assert!(is_running_app(pid) || bundle_id_of(pid).is_none());
    }

    #[test]
    fn a_test_process_has_no_launchservices_record() {
        // A child that never touches AppKit: the test's own process gains a record as soon as
        // any test in it calls `frontmost_pid` (one process per test under nextest, but not
        // under `cargo test`).
        let mut child = std::process::Command::new("/bin/sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let pid = i32::try_from(child.id()).unwrap();
        let info = ls_app_info_of_pid(pid, LIVE);
        let found = ls_find(&format!("pid={pid}"), LIVE).unwrap();
        child.kill().unwrap();
        child.wait().unwrap();
        assert_eq!(info, None);
        assert_eq!(found, Vec::<String>::new());
        assert_eq!(
            ls_find("bundleid=io.github.dsgallups.jmac.no-such-app", LIVE).unwrap(),
            Vec::<String>::new()
        );
        assert_eq!(ls_app_info_of_pid(0, LIVE), None);
        assert_eq!(ls_app_info_of_pid(-1, LIVE), None);
    }

    /// The deadline of the live `lsappinfo` calls above.
    const LIVE: Duration = Duration::from_secs(20);

    // `lsappinfo` output, verbatim except for masked home paths and session ids (and trailing
    // blanks). macOS 26: the record of an R1 shim in attended run 1 (2026-11-02,
    // `$DEV/attended/run-1/row-2/al01/lsappinfo.txt`) and of an unbundled `wine` from M0-R's
    // `tools/m0r/r1`; the `-only` forms from what the product parsed then (`"pid"=` from R1's
    // `front_pid`, `"LSDisplayName"=` from the M3 shim-identity check). macOS 27.2.1: captured
    // on this Mac on 2026-11-28.
    const LS26_RECORD: &str = r#""R1 d3d11tri" ASN:0x0-0xee2ee2:
    bundleID="io.github.dsgallups.wintomac.m0r.r1.d3d11tri"
    bundle path="/Users/u/Library/Application Support/wintomac-dev/m0r/r1/shims/d3d11tri-67e29fb3.app"
    executable path="/Users/u/Library/Application Support/wintomac-dev/m0r/r1/shims/d3d11tri-67e29fb3.app/Contents/MacOS/d3d11tri"
    pid = 47681 type="Foreground" flavor=3 Version="1" fileType="APPL" creator="????" Arch=x86_64
    parentASN="Claude" ASN:0x0-0xe00e:  (inferred)
    checkin time = now-ish 2026/11/02 20:47:56 ( 0.08034 seconds ago )
"#;
    const LS26_UNBUNDLED: &str = "\"wine\" ASN:0x0-0x3d83d8: \n    bundleID=[ NULL ] \n    bundle path=[ NULL ] \n    executable path=\"/r/lib/wine/x86_64-unix/wine\"\n    pid = 72456 type=\"BackgroundOnly\" flavor=3\n";
    const LS26_ONLY_NAME_BUNDLEID: &str =
        "\"CFBundleIdentifier\"=\"io.github.dsgallups.jmac.lib.x\"\n\"LSDisplayName\"=\"X Game\"\n";
    const LS26_ONLY_PID: &str = "\"pid\"=686\n";
    const LS27_RECORD: &str = r#""Activity Monitor" ASN:0x0-0x3a53a5: (in front)
    bundleID="com.apple.ActivityMonitor"
    bundle path="/System/Applications/Utilities/Activity Monitor.app"
    executable path="/System/Applications/Utilities/Activity Monitor.app/Contents/MacOS/Activity Monitor"
    pid = 9837 token=[sess=N pid=N uid:U g:20,20 pV:235229] type="Foreground" flavor=3 Version="1040" fileType="APPL" creator="????" Arch=ARM64
    coalition: 10258
    parentASN="Siri" ASN:0x0-0x43043:
    launch time =  2026/11/28 16:22:06 ( 6 minutes, 10.7393 seconds ago )
    checkin time = 2026/11/28 16:22:06 ( 6 minutes, 10.6725 seconds ago )
    launch to checkin time: 0.0669029 seconds
"#;
    const LS27_ONLY_NAME: &str = r#""Activity Monitor" ASN:0x0-0x3a53a5: (in front)
    bundleID=[ NULL ]
    bundle path=[ NULL ]
    executable path=[ NULL ]
 !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  Version=[ NULL ]  Arch=!!none
"#;
    const LS27_ONLY_BUNDLEID: &str = r#"[ NULL ]  ASN:0x0-0x3a53a5: (in front)
    bundleID="com.apple.ActivityMonitor"
    bundle path=[ NULL ]
    executable path=[ NULL ]
 !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  Version=[ NULL ]  Arch=!!none
"#;
    const LS27_ONLY_PID: &str = r#"[ NULL ]  [ NULL ]
    bundleID=[ NULL ]
    bundle path=[ NULL ]
    executable path=[ NULL ]
    pid = 1840 !cgsConnection !signalled type=[ NULL ]  flavor=[ NULL ]  Version=[ NULL ]  Arch=!!none
"#;
    const LS27_LIST: &str = r#" 1) "loginwindow" ASN:0x0-0x1001:
    bundleID="com.apple.loginwindow"
    bundle path="/System/Library/CoreServices/loginwindow.app"
    executable path="/System/Library/CoreServices/loginwindow.app/Contents/MacOS/loginwindow"
    pid = 617 token=[sess=N pid=N uid:0,0,4294967295 g:0,0 pV:1382] type="UIElement" flavor=3 Version="3109.2.5" fileType="APPL" creator="lgnw" Arch=ARM64
    childASNs: ASN:0x0-0x3d03d: ASN:0x0-0x3e03e:
    coalition: 404  { 617 842 1625 }
 2) "universalaccessd" ASN:0x0-0x9009:
    bundleID=[ NULL ]
    bundle path="/usr/sbin/universalaccessd"
    executable path="/usr/sbin/universalaccessd"
    pid = 969 token=[sess=N pid=N uid:U g:20,20 pV:2299] !signalled type="BackgroundOnly" flavor=3 Version=[ NULL ]  fileType="????" creator="????" Arch=ARM64
"#;

    fn ls(name: &str, bundle_id: Option<&str>, pid: Option<i32>) -> Option<LsAppInfo> {
        Some(LsAppInfo {
            name: Some(name.to_owned()).filter(|n| !n.is_empty()),
            bundle_id: bundle_id.map(str::to_owned),
            pid,
        })
    }

    #[test]
    fn lsappinfo_records_parse_on_macos_26_and_27() {
        assert_eq!(
            parse_ls_app_info(LS26_RECORD),
            ls(
                "R1 d3d11tri",
                Some("io.github.dsgallups.wintomac.m0r.r1.d3d11tri"),
                Some(47681)
            )
        );
        assert_eq!(
            parse_ls_app_info(LS26_UNBUNDLED),
            ls("wine", None, Some(72456))
        );
        assert_eq!(
            parse_ls_app_info(LS27_RECORD),
            ls(
                "Activity Monitor",
                Some("com.apple.ActivityMonitor"),
                Some(9837)
            )
        );
        // `lsappinfo list`: the index goes, and only the first record counts.
        assert_eq!(
            parse_ls_app_info(LS27_LIST),
            ls("loginwindow", Some("com.apple.loginwindow"), Some(617))
        );
        let second = LS27_LIST.split_once(" 2) ").unwrap().1;
        assert_eq!(
            parse_ls_app_info(second),
            ls("universalaccessd", None, Some(969))
        );
    }

    #[test]
    fn lsappinfo_only_forms_parse_on_macos_26_and_27() {
        // macOS 26: keyed values.
        assert_eq!(
            parse_ls_app_info(LS26_ONLY_NAME_BUNDLEID),
            ls("X Game", Some("io.github.dsgallups.jmac.lib.x"), None)
        );
        assert_eq!(
            parse_ls_app_info("\"LSDisplayName\"=\"Spooky's Jump Scare Mansion\"\n"),
            ls("Spooky's Jump Scare Mansion", None, None)
        );
        assert_eq!(parse_ls_app_info(LS26_ONLY_PID), ls("", None, Some(686)));
        // macOS 27: the record with the other fields `[ NULL ]`.
        assert_eq!(
            parse_ls_app_info(LS27_ONLY_NAME),
            ls("Activity Monitor", None, None)
        );
        assert_eq!(
            parse_ls_app_info(LS27_ONLY_BUNDLEID),
            ls("", Some("com.apple.ActivityMonitor"), None)
        );
        assert_eq!(parse_ls_app_info(LS27_ONLY_PID), ls("", None, Some(1840)));
    }

    #[test]
    fn lsappinfo_nothing_and_odd_names() {
        // No such app: `lsappinfo info` prints nothing (both versions).
        assert_eq!(parse_ls_app_info(""), None);
        assert_eq!(parse_ls_app_info("\n"), None);
        // A head without a name, and lines that only look like one.
        assert_eq!(
            parse_ls_app_info("[ NULL ]  ASN:0x0-0x1: \n    bundleID=[ NULL ] \n"),
            None
        );
        assert_eq!(parse_ls_app_info("\"x\"=\"y\"\n"), None);
        // A name with quotes and spaces stays whole; `token=[… pid=N …]` is not the pid.
        assert_eq!(
            parse_ls_app_info(
                "\"The \"Quoted\" Game\" ASN:0x0-0x1: \n    pid = 12 token=[sess=1 pid=99]\n"
            ),
            ls("The \"Quoted\" Game", None, Some(12))
        );
        assert_eq!(parse_ls_app_info("\"x\" [ NULL ]  \n"), ls("x", None, None));
    }

    #[test]
    fn lsappinfo_asns_parse_from_find_and_front() {
        // `find` (both versions) names the app after the ASN; `front` does not.
        assert_eq!(
            parse_ls_asns("ASN:0x0-0x3a53a5-\"Activity_Monitor\":\n"),
            ["ASN:0x0-0x3a53a5:"]
        );
        assert_eq!(
            parse_ls_asns("ASN:0x0-0x19019-\"Finder\":\n"),
            ["ASN:0x0-0x19019:"]
        );
        assert_eq!(parse_ls_asns("ASN:0x0-0x66066:\n"), ["ASN:0x0-0x66066:"]);
        // Nothing matched: an empty line.
        assert_eq!(parse_ls_asns("\n"), Vec::<String>::new());
        assert_eq!(parse_ls_asns(""), Vec::<String>::new());
        // Several (`visibleprocesslist`), and broken tokens skipped.
        assert_eq!(
            parse_ls_asns(
                "ASN:0x0-0x66066-\"Claude\": ASN:zz ASN:0x1- ASN:0x0-0x41041-\"Finder\":"
            ),
            ["ASN:0x0-0x66066:", "ASN:0x0-0x41041:"]
        );
    }
}
