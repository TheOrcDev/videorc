// Trial, never merged. The whole main display dark blue, white for 200 ms at
// every whole second of the clock. "moving" adds a block that never rests.
import AppKit

let moving = CommandLine.arguments.contains("moving")
setvbuf(stdout, nil, _IOLBF, 0)

final class FlashView: NSView {
  var lit = false
  var x: CGFloat = 0
  override func draw(_ dirty: NSRect) {
    (lit ? NSColor.white : NSColor(calibratedRed: 0.05, green: 0.08, blue: 0.3, alpha: 1)).setFill()
    bounds.fill()
    if moving {
      NSColor(calibratedRed: 0.8, green: 0.3, blue: 0.1, alpha: 1).setFill()
      NSRect(x: x.truncatingRemainder(dividingBy: max(1, bounds.width - 40)), y: 80, width: 40, height: 20).fill()
    }
  }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let screen = NSScreen.main!.frame
let window = NSWindow(contentRect: screen, styleMask: [.borderless], backing: .buffered, defer: false)
window.level = .screenSaver
let view = FlashView(frame: NSRect(origin: .zero, size: screen.size))
window.contentView = view
window.orderFrontRegardless()

func show(_ lit: Bool) {
  view.lit = lit
  view.needsDisplay = true
  view.displayIfNeeded()
  CATransaction.flush()
}

func arm() {
  let now = Date().timeIntervalSince1970
  let next = (now + 0.3).rounded(.down) + 1
  DispatchQueue.main.asyncAfter(deadline: .now() + .microseconds(Int((next - now) * 1_000_000))) {
    show(true)
    print("lit \(Int((Date().timeIntervalSince1970 - next) * 1000)) ms after the second")
    DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { show(false) }
    arm()
  }
}
arm()
if moving {
  Timer.scheduledTimer(withTimeInterval: 1.0 / 60, repeats: true) { _ in
    view.x += 4
    view.needsDisplay = true
  }
}
print("ready \(Int(screen.width))x\(Int(screen.height))")
app.run()
