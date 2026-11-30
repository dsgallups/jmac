// GameCtl: native positive control for the Game Mode / fullscreen spike.
// A Metal (MTKView) app that renders a moving clear colour and logs frame intervals.
//   --mode space   titled window + toggleFullScreen: (native fullscreen Space)
//   --mode raised  borderless window covering the screen at NSStatusWindowLevel+1 (what winemac does)
//   --mode window  ordinary 960x540 window
//   --seconds N    quit after N seconds (default 12)
//   --fps N        preferredFramesPerSecond (default 120)
// Prints key=value lines to stdout (and to $GAMECTL_LOG if set, since `open` drops stdout).
import AppKit
import MetalKit
import QuartzCore

var args = CommandLine.arguments.dropFirst()
var mode = "space", seconds = 12.0, fps = 120
while let a = args.popFirst() {
    switch a {
    case "--mode": mode = args.popFirst() ?? mode
    case "--seconds": seconds = Double(args.popFirst() ?? "") ?? seconds
    case "--fps": fps = Int(args.popFirst() ?? "") ?? fps
    default: break
    }
}
let logPath = ProcessInfo.processInfo.environment["GAMECTL_LOG"]
var logHandle: FileHandle? = nil
if let p = logPath {
    FileManager.default.createFile(atPath: p, contents: nil)
    logHandle = FileHandle(forWritingAtPath: p)
}
func out(_ s: String) {
    print(s); fflush(stdout)
    logHandle?.write((s + "\n").data(using: .utf8)!)
}

final class Renderer: NSObject, MTKViewDelegate {
    let queue: MTLCommandQueue
    var t0 = CACurrentMediaTime(), last = 0.0, intervals: [Double] = []
    init(device: MTLDevice) { queue = device.makeCommandQueue()! }
    func mtkView(_ view: MTKView, drawableSizeWillChange size: CGSize) {
        out("drawable_size=\(Int(size.width))x\(Int(size.height))")
    }
    func draw(in view: MTKView) {
        let now = CACurrentMediaTime()
        if last > 0 { intervals.append((now - last) * 1000) }
        last = now
        let p = (now - t0).truncatingRemainder(dividingBy: 2.0) / 2.0
        view.clearColor = MTLClearColor(red: p, green: 0.2, blue: 1 - p, alpha: 1)
        guard let rp = view.currentRenderPassDescriptor, let d = view.currentDrawable,
              let cb = queue.makeCommandBuffer(), let enc = cb.makeRenderCommandEncoder(descriptor: rp) else { return }
        enc.endEncoding(); cb.present(d); cb.commit()
    }
    func summary() {
        let s = intervals.dropFirst(10).sorted()
        guard !s.isEmpty else { return }
        let avg = s.reduce(0, +) / Double(s.count)
        out(String(format: "frames=%d avg_ms=%.3f p50_ms=%.3f p99_ms=%.3f max_ms=%.3f", s.count, avg,
                   s[s.count / 2], s[min(s.count - 1, Int(Double(s.count) * 0.99))], s.last!))
    }
}

final class AppDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
    var window: NSWindow!
    var renderer: Renderer!
    func applicationDidFinishLaunching(_ n: Notification) {
        let screen = NSScreen.main!
        out("pid=\(getpid()) bundle=\(Bundle.main.bundleIdentifier ?? "nil") mode=\(mode)")
        out("screen_points=\(Int(screen.frame.width))x\(Int(screen.frame.height)) scale=\(screen.backingScaleFactor) max_fps=\(screen.maximumFramesPerSecond)")
        let device = MTLCreateSystemDefaultDevice()!
        renderer = Renderer(device: device)
        switch mode {
        case "raised":
            window = NSWindow(contentRect: screen.frame, styleMask: [.borderless], backing: .buffered, defer: false)
            window.level = NSWindow.Level(rawValue: NSWindow.Level.statusBar.rawValue + 1)
            window.setFrame(screen.frame, display: true)
        case "window":
            window = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 960, height: 540),
                              styleMask: [.titled, .closable, .resizable, .miniaturizable], backing: .buffered, defer: false)
        default:
            window = NSWindow(contentRect: NSRect(x: 100, y: 100, width: 960, height: 540),
                              styleMask: [.titled, .closable, .resizable, .miniaturizable], backing: .buffered, defer: false)
            window.collectionBehavior = [.fullScreenPrimary]
        }
        window.delegate = self
        let view = MTKView(frame: window.contentView!.bounds, device: device)
        view.autoresizingMask = [.width, .height]
        view.colorPixelFormat = .bgra8Unorm
        view.preferredFramesPerSecond = fps
        view.delegate = renderer
        (view.layer as? CAMetalLayer)?.isOpaque = true
        window.contentView = view
        window.makeKeyAndOrderFront(nil)
        NSApp.activate(ignoringOtherApps: true)
        if mode == "space" { window.toggleFullScreen(nil) }
        DispatchQueue.main.asyncAfter(deadline: .now() + seconds) {
            self.renderer.summary()
            out("quit=timer")
            NSApp.terminate(nil)
        }
    }
    func windowDidEnterFullScreen(_ n: Notification) { out("event=didEnterFullScreen t=\(CACurrentMediaTime())") }
    func applicationShouldTerminateAfterLastWindowClosed(_ s: NSApplication) -> Bool { true }
    func applicationWillTerminate(_ n: Notification) { out("event=willTerminate") }
}

let app = NSApplication.shared
let delegate = AppDelegate()
app.delegate = delegate
app.setActivationPolicy(.regular)
app.run()
