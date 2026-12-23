// standin <x> <y>: my own window (960x540, from the top left of the main screen) that stands in for the real screen. A dark picture with moving bars, no red or magenta.
// stdin: "mark <x> <y> <w> <h> <rrggbb>" draws a block at that place ON THE DESKTOP (the "leak"), "clear", "move <x> <y>", "gone", "back".
import AppKit
setvbuf(stdout, nil, _IONBF, 0)
var W: CGFloat = 960, H: CGFloat = CommandLine.arguments.count > 3 ? CGFloat(Double(CommandLine.arguments[3])!) : 540; let top = NSScreen.screens[0].frame.maxY
var frozen = false, onlyRest = false
var dot: NSPoint? = nil  // where the resting pointer is; the pointer is only read, never moved
var block: NSRect? = nil, colour = NSColor.black, n = 0
final class V: NSView { override var isFlipped: Bool { true }
  override func draw(_ r: NSRect) { NSColor(srgbRed: 0.08, green: 0.1, blue: 0.14, alpha: 1).setFill(); bounds.fill()
    if onlyRest { colour.setFill(); bounds.fill(); NSColor(srgbRed: 0.08, green: 0.1, blue: 0.14, alpha: 1).setFill() }
    if !frozen { NSColor(srgbRed: 0.1, green: 0.6, blue: 0.65, alpha: 1).setFill(); NSRect(x: CGFloat((n * 7) % 1080) - 120, y: 0, width: 120, height: H).fill()
    NSColor(srgbRed: 0.75, green: 0.75, blue: 0.7, alpha: 1).setFill(); NSRect(x: 0, y: CGFloat((n * 5) % 580) - 40, width: W, height: 40).fill() }
    if let q = dot { NSColor(srgbRed: 1, green: 0.9, blue: 0, alpha: 1).setFill(); NSBezierPath(ovalIn: NSRect(x: q.x - 9, y: q.y - 9, width: 18, height: 18)).fill() }
    if let b = block, let w = window { if !onlyRest { colour.setFill() }; NSRect(x: b.minX - w.frame.minX, y: b.minY - (top - w.frame.maxY), width: b.width, height: b.height).fill() } } }
let app = NSApplication.shared; app.setActivationPolicy(.accessory)
let awake = ProcessInfo.processInfo.beginActivity(options: [.userInitiated, .latencyCritical], reason: "test picture")
let a = CommandLine.arguments; func at(_ x: Double, _ y: Double) -> NSRect { NSRect(x: x, y: top - y - H, width: W, height: H) }
let w = NSWindow(contentRect: at(Double(a[1])!, Double(a[2])!), styleMask: [.borderless, .miniaturizable], backing: .buffered, defer: false)
let v = V(frame: NSRect(x: 0, y: 0, width: W, height: H)); w.contentView = v; w.title = "Test window"; w.isReleasedWhenClosed = false; w.orderFrontRegardless()
let t = Timer(timeInterval: 1.0 / 30, repeats: true) { _ in n += 1; v.needsDisplay = true; w.displayIfNeeded() }; RunLoop.main.add(t, forMode: .common)
print("id \(w.windowNumber)")
FileHandle.standardInput.readabilityHandler = { h in let d = h.availableData; if d.isEmpty { exit(0) }; for l in String(decoding: d, as: UTF8.self).split(separator: "\n") { let p = l.split(separator: " ").map(String.init); DispatchQueue.main.async {
  switch p[0] {
  case "mark": block = NSRect(x: Double(p[1])!, y: Double(p[2])!, width: Double(p[3])!, height: Double(p[4])!); let c = Int(p[5], radix: 16)!
    colour = NSColor(srgbRed: CGFloat(c >> 16) / 255, green: CGFloat(c >> 8 & 255) / 255, blue: CGFloat(c & 255) / 255, alpha: 1)
  case "still": frozen = true
  case "run": frozen = false
  case "inverse": onlyRest = true
  case "plain": onlyRest = false
  case "size": let o = w.frame; W = Double(p[1])!; H = Double(p[2])!; w.setFrame(NSRect(x: o.minX, y: o.maxY - H, width: W, height: H), display: true)
  case "under": let m = NSEvent.mouseLocation, fx = CGFloat(Double(p[1])!), fy = CGFloat(Double(p[2])!); dot = NSPoint(x: fx * W, y: fy * H); w.setFrame(NSRect(x: m.x - fx * W, y: m.y - (1 - fy) * H, width: W, height: H), display: true)
  case "mini": w.miniaturize(nil)
  case "unmini": w.deminiaturize(nil)
  case "clear": block = nil
  case "move": w.setFrame(at(Double(p[1])!, Double(p[2])!), display: true)
  case "gone": w.orderOut(nil)
  default: w.orderFrontRegardless() }
  print("ok \(p[0]) mini \(w.isMiniaturized) \(w.frame.minX) \(top - w.frame.maxY)") } } }
app.run()
