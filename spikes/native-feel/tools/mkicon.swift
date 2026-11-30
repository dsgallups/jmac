// mkicon <out.icns> <r> <g> <b> <label>: draws a squircle icon and builds an .icns with iconutil.
import AppKit
let a = CommandLine.arguments
let out = a[1], r = Double(a[2])!, g = Double(a[3])!, b = Double(a[4])!, label = a[5]
let tmp = URL(fileURLWithPath: NSTemporaryDirectory()).appendingPathComponent("nf-\(getpid()).iconset")
try? FileManager.default.createDirectory(at: tmp, withIntermediateDirectories: true)
func png(_ px: Int) -> Data {
    let rep = NSBitmapImageRep(bitmapDataPlanes: nil, pixelsWide: px, pixelsHigh: px, bitsPerSample: 8,
                               samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
                               bytesPerRow: 0, bitsPerPixel: 0)!
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
    let s = CGFloat(px), m = s * 0.1, body = NSRect(x: m, y: m, width: s - 2 * m, height: s - 2 * m)
    NSColor(calibratedRed: r, green: g, blue: b, alpha: 1).setFill()
    NSBezierPath(roundedRect: body, xRadius: body.width * 0.225, yRadius: body.width * 0.225).fill()
    let attrs: [NSAttributedString.Key: Any] = [.font: NSFont.boldSystemFont(ofSize: s * 0.42), .foregroundColor: NSColor.white]
    let str = NSAttributedString(string: label, attributes: attrs), sz = str.size()
    str.draw(at: NSPoint(x: (s - sz.width) / 2, y: (s - sz.height) / 2))
    NSGraphicsContext.restoreGraphicsState()
    return rep.representation(using: .png, properties: [:])!
}
for (name, px) in [("16x16", 16), ("16x16@2x", 32), ("32x32", 32), ("32x32@2x", 64), ("128x128", 128),
                   ("128x128@2x", 256), ("256x256", 256), ("256x256@2x", 512), ("512x512", 512), ("512x512@2x", 1024)] {
    try! png(px).write(to: tmp.appendingPathComponent("icon_\(name).png"))
}
let p = Process(); p.executableURL = URL(fileURLWithPath: "/usr/bin/iconutil")
p.arguments = ["-c", "icns", tmp.path, "-o", out]; try! p.run(); p.waitUntilExit()
try? FileManager.default.removeItem(at: tmp)
exit(p.terminationStatus)
