// Trial, never merged: can this Mac read its own screen, and leave a window out?
import AppKit
import Metal
import ScreenCaptureKit

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
func window(_ color: NSColor, _ x: CGFloat) -> NSWindow {
  let made = NSWindow(contentRect: NSRect(x: x, y: 200, width: 200, height: 200),
    styleMask: .borderless, backing: .buffered, defer: false)
  made.backgroundColor = color
  made.level = .screenSaver
  made.orderFrontRegardless()
  return made
}
let kept = window(NSColor(srgbRed: 1, green: 0, blue: 1, alpha: 1), 200)
let left = window(NSColor(srgbRed: 0, green: 1, blue: 1, alpha: 1), 500)
print("metal:", MTLCreateSystemDefaultDevice()?.name ?? "none")
print("screen access:", CGPreflightScreenCaptureAccess())

func count(_ image: CGImage) -> (magenta: Int, cyan: Int) {
  let (w, h) = (image.width, image.height)
  var bytes = [UInt8](repeating: 0, count: w * h * 4)
  let context = CGContext(data: &bytes, width: w, height: h, bitsPerComponent: 8, bytesPerRow: w * 4,
    space: CGColorSpace(name: CGColorSpace.sRGB)!, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)!
  context.draw(image, in: CGRect(x: 0, y: 0, width: w, height: h))
  var found = (magenta: 0, cyan: 0)
  for at in stride(from: 0, to: bytes.count, by: 4) {
    let (r, g, b) = (bytes[at], bytes[at + 1], bytes[at + 2])
    if r > 220, g < 40, b > 220 { found.magenta += 1 }
    if r < 40, g > 220, b > 220 { found.cyan += 1 }
  }
  return found
}

Task { @MainActor in
  try? await Task.sleep(nanoseconds: 2_000_000_000)
  do {
    let content = try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
    print("displays:", content.displays.map { "\($0.displayID) \($0.width)x\($0.height)" })
    let display = content.displays[0]
    let config = SCStreamConfiguration()
    config.width = display.width
    config.height = display.height
    for leaveOut in [false, true] {
      let out = leaveOut ? content.windows.filter { $0.windowID == CGWindowID(left.windowNumber) } : []
      let filter = SCContentFilter(display: display, excludingWindows: out)
      let image = try await SCScreenshotManager.captureImage(contentFilter: filter, configuration: config)
      let found = count(image)
      print("left out \(out.count): magenta \(found.magenta) cyan \(found.cyan)")
    }
  } catch { print("ScreenCaptureKit failed:", error) }
  fflush(stdout)
  try? await Task.sleep(nanoseconds: 25_000_000_000)
  exit(0)
}
app.run()
