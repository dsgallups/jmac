// winsnap [path-substring ...]: snapshot of on-screen windows and display modes (no Screen Recording
// permission needed: window titles are not read, only owner pid, layer, bounds and alpha).
//   - every display: id, bounds (points), mode (pixels @ Hz), main/builtin flags
//   - windows whose owner executable path contains one of the substrings (default: spike-native-feel)
//   - menu-bar windows (layer 24/25, owner "Window Server") per display, to see if the menu bar is shown
import AppKit
import CoreGraphics
import Darwin

let pats = CommandLine.arguments.count > 1 ? Array(CommandLine.arguments.dropFirst()) : ["spike-native-feel"]
func path(_ pid: Int32) -> String {
    var buf = [CChar](repeating: 0, count: 4096)
    return proc_pidpath(pid, &buf, UInt32(buf.count)) > 0 ? String(cString: buf) : "?"
}
var ids = [CGDirectDisplayID](repeating: 0, count: 8); var n: UInt32 = 0
CGGetActiveDisplayList(8, &ids, &n)
for d in ids.prefix(Int(n)) {
    let b = CGDisplayBounds(d)
    let m = CGDisplayCopyDisplayMode(d)
    print(String(format: "display id=%u main=%d builtin=%d bounds=%.0f,%.0f %.0fx%.0f mode=%dx%d@%.2f",
                 d, CGDisplayIsMain(d), CGDisplayIsBuiltin(d), b.origin.x, b.origin.y, b.width, b.height,
                 m?.pixelWidth ?? 0, m?.pixelHeight ?? 0, m?.refreshRate ?? 0))
}
for s in NSScreen.screens {
    let num = (s.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? 0
    print("screen id=\(num) scale=\(s.backingScaleFactor) max_fps=\(s.maximumFramesPerSecond) frame=\(Int(s.frame.width))x\(Int(s.frame.height)) visible=\(Int(s.visibleFrame.width))x\(Int(s.visibleFrame.height))")
}
let list = (CGWindowListCopyWindowInfo([.optionOnScreenOnly], kCGNullWindowID) as? [[String: Any]]) ?? []
for w in list {
    let pid = (w[kCGWindowOwnerPID as String] as? Int32) ?? 0
    let owner = (w[kCGWindowOwnerName as String] as? String) ?? "?"
    let layer = (w[kCGWindowLayer as String] as? Int) ?? 0
    let alpha = (w[kCGWindowAlpha as String] as? Double) ?? 0
    let bd = (w[kCGWindowBounds as String] as? [String: Double]) ?? [:]
    let num = (w[kCGWindowNumber as String] as? Int) ?? 0
    let p = path(pid)
    let isMenu = owner == "Window Server" && (layer == 24 || layer == 25)
    if isMenu || pats.contains(where: { p.contains($0) }) {
        print(String(format: "window num=%d pid=%d owner=%@ layer=%d alpha=%.2f bounds=%.0f,%.0f %.0fx%.0f exe=%@",
                     num, pid, owner, layer, alpha, bd["X"] ?? 0, bd["Y"] ?? 0, bd["Width"] ?? 0, bd["Height"] ?? 0,
                     isMenu ? "-" : p))
    }
}
