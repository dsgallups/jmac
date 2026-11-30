//! `quit_probe`: the unattended check of `wtm_sys::activation::install_should_terminate` and
//! `reply_to_should_terminate` (fix/m3-app-quit). A background-only AppKit process: activation
//! policy `Prohibited`, so no Dock icon, no menu bar, no window, no focus taken. It sends no Apple
//! Event: it quits itself with `terminate:`.
//!
//! ```sh
//! cargo run -p wtm-sys --example quit_probe                          # terminate: from a run-loop block
//! cargo run -p wtm-sys --example quit_probe -- --from-main-queue     # terminate: from a main-queue block
//! cargo run -p wtm-sys --example quit_probe -- --repeat              # a second quit during the wait
//! cargo run -p wtm-sys --example quit_probe -- --repeat-unguarded    # AppKit's own answer to that
//! ```
//!
//! Its app is shaped like the event loop's: an `NSApplication` subclass that defines neither
//! `terminate:` nor `_handleAEQuit` (tao's `TaoApp`). Its delegate is too (tao's
//! `TaoAppDelegateParent`): an `NSResponder` subclass that answers `applicationDidFinishLaunching:`
//! and `applicationWillTerminate:`, not `applicationShouldTerminate:`. The hook is installed before
//! `-[NSApplication run]`, as the app does, and answers "later". While AppKit waits for the answer,
//! a background thread schedules a block in the main run loop's common modes (where the event
//! loop's and WebKit's sources live) and a block on the main queue, waits for them, and replies.
//!
//! By default `terminate:` is sent from a run-loop block, the way AppKit runs the Dock's Apple Event
//! quit (`_handleAEQuit`) and `activation::terminate_app` sends it: then both blocks run during the
//! wait. With `--from-main-queue` it is sent from a main-queue block, the way `terminate_app` sent
//! it before fix/m3-app-quit: the run-loop block and the reply still run, the main-queue block does
//! not (the main queue is serial and busy with the block that is waiting).
//!
//! `--repeat` then sends, during the wait and before the reply, what a second Cmd-Q and a second
//! Dock Quit reach: `terminate:` to the app, and `_handleAEQuit` (called in process: no Apple Event
//! is sent). The guards must drop both, the main thread must go on, and the quit must end through
//! the reply. `--repeat-unguarded` sends `NSApplication`'s own `terminate:` past the guard instead,
//! to show what the guard is for: AppKit ends the process at once, before the reply (only the
//! `terminate:` repeat is shown that way; a `_handleAEQuit` past its guard would crash the probe).
//!
//! Output keys: `origin=`, `installed=` (or `install_error=`), `guards=`, `asked=`, `mode=` (the
//! run loop mode during the wait), `run_loop_block_during_wait=`, `main_queue_during_wait=`,
//! `repeats_sent=`, `repeats_dropped=`, `after_repeats=`, `replied_before_will_terminate=`,
//! `forced=` (the process ended before the reply), `wait_ms=`, and `verdict=PASS|FAIL` (exit 0
//! from AppKit's own end of the process; 1 on FAIL; 2 when the probe's own 20 s bound ends it).

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyClass, AnyObject, ClassBuilder, Sel};
use objc2::{ClassType, MainThreadMarker, msg_send, sel};
use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy, NSResponder};
use objc2_foundation::NSString;
use std::ffi::c_void;
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use wtm_sys::activation::{
    HookInstalled, TerminateReply, dropped_repeat_quits, install_should_terminate,
    reply_to_should_terminate,
};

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

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: *const c_void;
    fn CFRunLoopGetMain() -> *mut c_void;
    fn CFRunLoopCopyCurrentMode(rl: *mut c_void) -> *mut c_void;
    fn CFRelease(cf: *const c_void);
    fn CFRunLoopPerformBlock(rl: *mut c_void, mode: *const c_void, block: &block2::Block<dyn Fn()>);
    fn CFRunLoopWakeUp(rl: *mut c_void);
}

/// What the probe does during the wait.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Plain,
    FromMainQueue,
    Repeat,
    RepeatUnguarded,
}

impl Case {
    fn from_args() -> Case {
        let has = |flag: &str| std::env::args().any(|a| a == flag);
        if has("--repeat-unguarded") {
            Case::RepeatUnguarded
        } else if has("--repeat") {
            Case::Repeat
        } else if has("--from-main-queue") {
            Case::FromMainQueue
        } else {
            Case::Plain
        }
    }
}

static CASE: OnceLock<Case> = OnceLock::new();
static GUARDS: OnceLock<HookInstalled> = OnceLock::new();
static ASKED: AtomicUsize = AtomicUsize::new(0);
static RUN_LOOP_BLOCK: AtomicBool = AtomicBool::new(false);
static MAIN_QUEUE: AtomicBool = AtomicBool::new(false);
static REPEATS_SENT: AtomicUsize = AtomicUsize::new(0);
static AFTER_REPEATS: AtomicBool = AtomicBool::new(false);
static REPLIED: AtomicBool = AtomicBool::new(false);
static WAIT_MS: AtomicU64 = AtomicU64::new(0);
static MODE: Mutex<String> = Mutex::new(String::new());
/// The outcome is printed (or the probe gave up): nothing more at exit.
static REPORTED: AtomicBool = AtomicBool::new(false);

/// How long the answer waits before its checks: long enough to be inside AppKit's wait.
const ANSWER_AFTER: Duration = Duration::from_millis(300);

fn case() -> Case {
    CASE.get().copied().unwrap_or(Case::Plain)
}

fn on_main_run_loop(work: impl Fn() + 'static) {
    let block = RcBlock::new(work);
    // SAFETY: the main run loop and the common-modes constant are process-global; the run loop
    // copies the block.
    unsafe {
        let main = CFRunLoopGetMain();
        CFRunLoopPerformBlock(main, kCFRunLoopCommonModes, &block);
        CFRunLoopWakeUp(main);
    }
}

fn terminate() {
    if let Some(mtm) = MainThreadMarker::new() {
        NSApplication::sharedApplication(mtm).terminate(None);
    }
}

extern "C" fn terminate_from_main_queue(_: *mut c_void) {
    terminate();
}

extern "C" fn mark_main_queue(_: *mut c_void) {
    MAIN_QUEUE.store(MainThreadMarker::new().is_some(), Ordering::SeqCst);
}

fn current_mode() -> String {
    // SAFETY: the main run loop is process-global; the copied mode is a CFString (toll-free
    // bridged to NSString), released after it is read.
    unsafe {
        let mode = CFRunLoopCopyCurrentMode(CFRunLoopGetMain());
        if mode.is_null() {
            return "none".into();
        }
        let s = (*mode.cast::<NSString>()).to_string();
        CFRelease(mode);
        s
    }
}

/// On the main thread, during AppKit's wait: what a second Cmd-Q and a second Dock Quit reach.
fn send_repeats() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let app = NSApplication::sharedApplication(mtm);
    let guards = GUARDS.get().copied();
    if case() == Case::RepeatUnguarded {
        REPEATS_SENT.fetch_add(1, Ordering::SeqCst);
        // `NSApplication`'s own `terminate:`, past the guard on the app's class.
        let nil: *mut AnyObject = std::ptr::null_mut();
        // SAFETY: `terminate:` (`v@:@`) on NSApplication, sent to the app with a nil sender.
        unsafe {
            let _: () = msg_send![super(&*app, NSApplication::class()), terminate: nil];
        }
    } else {
        REPEATS_SENT.fetch_add(1, Ordering::SeqCst);
        app.terminate(None);
        // Only through its guard: past it, AppKit would crash the probe.
        if guards.is_some_and(|g| g.drops_repeat_quit_event) {
            REPEATS_SENT.fetch_add(1, Ordering::SeqCst);
            // SAFETY: `- (OSErr)_handleAEQuit` (`s@:`, checked by the guard's install) on the app.
            let err: i16 = unsafe { msg_send![&*app, _handleAEQuit] };
            println!("quit_event_answer={err}");
        }
    }
    AFTER_REPEATS.store(true, Ordering::SeqCst);
}

extern "C-unwind" fn did_finish_launching(_: &AnyObject, _: Sel, _: *mut AnyObject) {
    // Not from inside this callback.
    if case() == Case::FromMainQueue {
        // SAFETY: the main queue is a process-global static; the function takes no context.
        unsafe {
            dispatch_async_f(
                &_dispatch_main_q,
                std::ptr::null_mut(),
                terminate_from_main_queue,
            );
        }
    } else {
        on_main_run_loop(terminate);
    }
}

extern "C-unwind" fn will_terminate(_: &AnyObject, _: Sel, _: *mut AnyObject) {
    if !report(true) {
        std::process::exit(1);
    }
    // AppKit ends the process (status 0) after this returns.
}

/// Prints the outcome once: from `applicationWillTerminate:`, or from the process's exit when
/// AppKit ended it without posting that (`at_exit`). Whether the case passed.
fn report(will_terminate: bool) -> bool {
    if REPORTED.swap(true, Ordering::SeqCst) {
        return true;
    }
    let asked = ASKED.load(Ordering::SeqCst);
    let block = RUN_LOOP_BLOCK.load(Ordering::SeqCst);
    let queue = MAIN_QUEUE.load(Ordering::SeqCst);
    let replied = REPLIED.load(Ordering::SeqCst);
    let sent = REPEATS_SENT.load(Ordering::SeqCst);
    let dropped = usize::try_from(dropped_repeat_quits()).unwrap_or(usize::MAX);
    let after = AFTER_REPEATS.load(Ordering::SeqCst);
    let case = case();
    println!("will_terminate={will_terminate}");
    println!("asked={asked}");
    println!(
        "mode={}",
        MODE.lock().unwrap_or_else(|p| p.into_inner()).as_str()
    );
    println!("run_loop_block_during_wait={block}");
    println!("main_queue_during_wait={queue}");
    println!("repeats_sent={sent}");
    println!("repeats_dropped={dropped}");
    println!("after_repeats={after}");
    println!("replied_before_will_terminate={replied}");
    println!("forced={}", !replied);
    println!("wait_ms={}", WAIT_MS.load(Ordering::SeqCst));
    let ok = match case {
        // From a main-queue block the main queue cannot run during the wait; from a run-loop
        // block it must.
        Case::Plain | Case::FromMainQueue => {
            will_terminate
                && asked == 1
                && block
                && replied
                && queue != (case == Case::FromMainQueue)
        }
        // Both repeats dropped, the main thread went on, and the reply ended the quit.
        Case::Repeat => {
            will_terminate
                && asked == 1
                && block
                && queue
                && sent == 2
                && dropped == 2
                && after
                && replied
        }
        // AppKit ended the process at once, inside the repeat, before the reply.
        Case::RepeatUnguarded => asked == 1 && sent == 1 && !after && !replied,
    };
    println!("verdict={}", if ok { "PASS" } else { "FAIL" });
    ok
}

extern "C" fn at_exit() {
    report(false);
}

fn answer_later() {
    let t = Instant::now();
    std::thread::sleep(ANSWER_AFTER);
    on_main_run_loop(|| {
        *MODE.lock().unwrap_or_else(|p| p.into_inner()) = current_mode();
        RUN_LOOP_BLOCK.store(true, Ordering::SeqCst);
    });
    // SAFETY: the main queue is a process-global static; the function takes no context.
    unsafe { dispatch_async_f(&_dispatch_main_q, std::ptr::null_mut(), mark_main_queue) };
    let end = Instant::now() + Duration::from_secs(2);
    while !(RUN_LOOP_BLOCK.load(Ordering::SeqCst) && MAIN_QUEUE.load(Ordering::SeqCst))
        && Instant::now() < end
    {
        std::thread::sleep(Duration::from_millis(5));
    }
    if matches!(case(), Case::Repeat | Case::RepeatUnguarded) {
        on_main_run_loop(send_repeats);
        let end = Instant::now() + Duration::from_secs(2);
        while !AFTER_REPEATS.load(Ordering::SeqCst) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
    }
    WAIT_MS.store(
        u64::try_from(t.elapsed().as_millis()).unwrap_or(u64::MAX),
        Ordering::SeqCst,
    );
    REPLIED.store(true, Ordering::SeqCst);
    if !reply_to_should_terminate(true) {
        println!("reason=the reply was not queued");
    }
}

/// An `NSApplication` subclass that adds nothing, as tao's `TaoApp` adds neither `terminate:` nor
/// `_handleAEQuit`; it becomes `NSApp`.
fn shared_app_of_a_subclass() -> Option<Retained<NSApplication>> {
    let class: &'static AnyClass =
        ClassBuilder::new(c"WtmQuitProbeApp", NSApplication::class())?.register();
    // SAFETY: `sharedApplication` on an NSApplication subclass creates `NSApp` of that class and
    // returns it (+0, retained here).
    Some(unsafe { msg_send![class, sharedApplication] })
}

fn main() -> ExitCode {
    let Some(_mtm) = MainThreadMarker::new() else {
        println!("verdict=FAIL");
        return ExitCode::from(1);
    };
    let case = Case::from_args();
    let _ = CASE.set(case);
    println!(
        "origin={}",
        if case == Case::FromMainQueue {
            "main-queue"
        } else {
            "run-loop-block"
        }
    );
    std::thread::spawn(|| {
        std::thread::sleep(Duration::from_secs(20));
        REPORTED.store(true, Ordering::SeqCst);
        println!("reason=timeout: the quit never ended");
        println!("verdict=FAIL");
        std::process::exit(2);
    });
    let Some(app) = shared_app_of_a_subclass() else {
        println!("verdict=FAIL");
        return ExitCode::from(1);
    };
    // Background only: no Dock icon, no menu bar, no focus taken.
    app.setActivationPolicy(NSApplicationActivationPolicy::Prohibited);
    let Some(mut b) = ClassBuilder::new(c"WtmQuitProbeDelegate", NSResponder::class()) else {
        println!("verdict=FAIL");
        return ExitCode::from(1);
    };
    // SAFETY: the signatures match the delegate methods (receiver, selector, the notification).
    unsafe {
        b.add_method(
            sel!(applicationDidFinishLaunching:),
            did_finish_launching as extern "C-unwind" fn(_, _, _),
        );
        b.add_method(
            sel!(applicationWillTerminate:),
            will_terminate as extern "C-unwind" fn(_, _, _),
        );
    }
    let class = b.register();
    // SAFETY: `new` on an NSResponder subclass; `setDelegate:` takes an object (weak: `delegate`
    // lives until the process ends inside `run`).
    let delegate: Retained<AnyObject> = unsafe { msg_send![class, new] };
    let _: () = unsafe { msg_send![&*app, setDelegate: &*delegate] };
    match install_should_terminate(|| {
        ASKED.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(answer_later);
        TerminateReply::Later
    }) {
        Ok(guards) => {
            println!("installed=true");
            println!(
                "guards=terminate:{},quit_event:{}",
                guards.drops_repeat_terminate, guards.drops_repeat_quit_event
            );
            let _ = GUARDS.set(guards);
            if !guards.drops_repeat_terminate {
                println!("reason=no repeat guard on the app's class");
                println!("verdict=FAIL");
                return ExitCode::from(1);
            }
        }
        Err(e) => {
            println!("install_error={e}");
            println!("verdict=FAIL");
            return ExitCode::from(1);
        }
    }
    // SAFETY: registers a plain function to run at `exit`, which AppKit calls to end the process.
    unsafe { libc::atexit(at_exit) };
    app.run();
    REPORTED.store(true, Ordering::SeqCst);
    println!("reason=the run loop returned");
    println!("verdict=FAIL");
    ExitCode::from(1)
}
