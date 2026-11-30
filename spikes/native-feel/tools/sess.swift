import CoreGraphics
let d = CGSessionCopyCurrentDictionary() as? [String: Any] ?? [:]
for k in ["CGSSessionScreenIsLocked", "kCGSSessionOnConsoleKey", "kCGSessionLoginDoneKey"] { print("\(k)=\(d[k] ?? "nil")") }
