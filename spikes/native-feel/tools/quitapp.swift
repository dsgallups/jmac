// quitapp <bundle-id> [wait-s]: waits for a running app with this bundle ID, checks (without prompting)
// that a quit Apple Event needs no Automation consent, then sends it with NSRunningApplication.terminate()
// (the same request as Dock > Quit or the app menu's Quit) and reports how long the process takes to exit.
import AppKit
import CoreServices

let bid = CommandLine.arguments[1]
let waitS = Double(CommandLine.arguments.count > 2 ? CommandLine.arguments[2] : "20") ?? 20
func t() -> String { String(format: "%.3f", Date().timeIntervalSince1970) }
var app: NSRunningApplication?
let t0 = Date()
while app == nil && Date().timeIntervalSince(t0) < waitS {
    app = NSRunningApplication.runningApplications(withBundleIdentifier: bid).first
    if app == nil { usleep(100_000) }
}
guard let a = app else { print("quitapp t=\(t()) no running app \(bid)"); exit(2) }
usleep(1_500_000) // let the window come up
let target = NSAppleEventDescriptor(processIdentifier: a.processIdentifier)
let perm = AEDeterminePermissionToAutomateTarget(target.aeDesc, AEEventClass(kCoreEventClass), AEEventID(kAEQuitApplication), false)
print("quitapp t=\(t()) pid=\(a.processIdentifier) name=\(a.localizedName ?? "?") ae_permission=\(perm)")
guard perm == noErr else { print("quitapp: quit event would need consent; not sending"); exit(3) }
let ok = a.terminate()
let tq = Date()
print("quitapp t=\(t()) terminate() returned \(ok)")
while !a.isTerminated && Date().timeIntervalSince(tq) < 15 { RunLoop.current.run(until: Date().addingTimeInterval(0.05)) }
print(String(format: "quitapp t=%@ terminated=%d after %.2f s", t(), a.isTerminated, Date().timeIntervalSince(tq)))
