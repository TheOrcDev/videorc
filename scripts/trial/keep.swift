// Trial, never merged: keep <buffers> <newest kept> <first ones kept for good>.
// Does a running display capture go on sending new
// pictures after updateContentFilter? Nothing leaves this Mac but counts.
import AppKit
import IOSurface
import ScreenCaptureKit

setvbuf(stdout, nil, _IOLBF, 0)
let numbers = CommandLine.arguments.dropFirst().compactMap { Int($0) }
let (depth, newest, first) = (numbers[0], numbers[1], numbers[2])
print("#### \(depth) buffers, keeps the newest \(newest) and the first \(first)")
let app = NSApplication.shared
app.setActivationPolicy(.accessory)
DispatchQueue.global().asyncAfter(deadline: .now() + 40) {
  print("GAVE UP after 40 s")
  exit(2)
}

final class Moving: NSView {
  var step = 0
  override func draw(_ rect: NSRect) {
    NSColor.black.setFill()
    bounds.fill()
    NSColor.white.setFill()
    NSRect(x: CGFloat((step * 23) % 600), y: 0, width: 60, height: bounds.height).fill()
  }
}
func window(_ frame: NSRect, _ level: Int, _ color: NSColor) -> NSWindow {
  let made = NSPanel(contentRect: frame, styleMask: [.borderless, .nonactivatingPanel],
    backing: .buffered, defer: false)
  made.backgroundColor = color
  made.level = NSWindow.Level(rawValue: level)
  made.ignoresMouseEvents = true
  return made
}
let picture = window(NSRect(x: 40, y: 40, width: 700, height: 500), 100, .black)
let moving = Moving(frame: NSRect(x: 0, y: 0, width: 700, height: 500))
picture.contentView = moving
picture.orderFrontRegardless()
Timer.scheduledTimer(withTimeInterval: 1.0 / 30.0, repeats: true) { _ in
  moving.step += 1
  moving.needsDisplay = true
}
let outline = window(NSRect(x: 500, y: 300, width: 200, height: 200), 101,
  NSColor(srgbRed: 1, green: 0, blue: 1, alpha: 1))

/// Counts per half second: complete frames, different pictures, other statuses.
final class Counter: NSObject, SCStreamOutput, SCStreamDelegate {
  let lock = NSLock()
  var complete = 0, pictures = 0, marked = 0, lateMs = 0.0
  var others: [Int: Int] = [:]
  var last = 0
  var kept: [CVPixelBuffer] = [], stuck: [CVPixelBuffer] = []
  var seen: [UInt32] = []
  func stream(_ stream: SCStream, didStopWithError error: Error) { print("STOPPED", error) }
  func stream(_ stream: SCStream, didOutputSampleBuffer buffer: CMSampleBuffer,
    of type: SCStreamOutputType) {
    guard type == .screen,
      let info = (CMSampleBufferGetSampleAttachmentsArray(buffer, createIfNecessary: false)
        as? [[SCStreamFrameInfo: Any]])?.first,
      let status = info[.status] as? Int else { return }
    lock.lock()
    defer { lock.unlock() }
    guard status == SCFrameStatus.complete.rawValue, let pixels = buffer.imageBuffer else {
      others[status, default: 0] += 1
      return
    }
    complete += 1
    if stuck.count < first { stuck.append(pixels) } else {
      kept.append(pixels)
      if kept.count > newest { kept.removeFirst() }
    }
    if let surface = CVPixelBufferGetIOSurface(pixels)?.takeUnretainedValue() {
      let id = IOSurfaceGetID(surface)
      seen.removeAll { $0 == id }
      seen.append(id)
      if seen.count > 12 { seen.removeFirst() }
    }
    let late = CMTimeGetSeconds(CMTimeSubtract(CMClockGetTime(CMClockGetHostTimeClock()),
      CMSampleBufferGetPresentationTimeStamp(buffer))) * 1000
    lateMs = max(lateMs, late)
    CVPixelBufferLockBaseAddress(pixels, .readOnly)
    defer { CVPixelBufferUnlockBaseAddress(pixels, .readOnly) }
    guard let base = CVPixelBufferGetBaseAddress(pixels)?.assumingMemoryBound(to: UInt8.self)
    else { return }
    let (w, h, row) = (CVPixelBufferGetWidth(pixels), CVPixelBufferGetHeight(pixels),
      CVPixelBufferGetBytesPerRow(pixels))
    var hash = 5381, magenta = 0
    for y in stride(from: 0, to: h, by: 16) {
      for x in stride(from: 0, to: w, by: 8) {
        let at = base + y * row + x * 4
        hash = hash &* 33 &+ Int(at[0] >> 5) &+ Int(at[1] >> 5) &+ Int(at[2] >> 5)
        if at[2] > 200, at[1] < 80, at[0] > 200 { magenta += 1 }
      }
    }
    if hash != last { pictures += 1 }
    last = hash
    if magenta > 20 { marked += 1 }
  }
  func take() -> String {
    lock.lock()
    defer { lock.unlock() }
    let line = "complete \(complete) pictures \(pictures) marked \(marked) lateMs \(Int(lateMs)) others \(others) buffers "
      + seen.map { id in "\(id):\(IOSurfaceLookup(id).map { String(IOSurfaceGetUseCount($0)) } ?? "gone")" }.joined(separator: " ")
    (complete, pictures, marked, lateMs, others) = (0, 0, 0, 0, [:])
    return line
  }
}
let counter = Counter()

@MainActor func watch(_ name: String) async {
  print("== \(name)")
  _ = counter.take()
  for half in 1...8 {
    try? await Task.sleep(nanoseconds: 500_000_000)
    print("  \(Double(half) / 2) s: \(counter.take())")
  }
}
func content() async throws -> SCShareableContent {
  try await SCShareableContent.excludingDesktopWindows(false, onScreenWindowsOnly: true)
}

Task { @MainActor in
  try? await Task.sleep(nanoseconds: 1_500_000_000)
  do {
    print(ProcessInfo.processInfo.operatingSystemVersionString)
    let display = try await content().displays[0]
    let config = SCStreamConfiguration()
    config.width = display.width
    config.height = display.height
    config.pixelFormat = kCVPixelFormatType_32BGRA
    config.minimumFrameInterval = CMTime(value: 1, timescale: 30)
    config.queueDepth = depth
    config.capturesAudio = false
    let stream = SCStream(filter: SCContentFilter(display: display, excludingWindows: []),
      configuration: config, delegate: counter)
    try stream.addStreamOutput(counter, type: .screen,
      sampleHandlerQueue: DispatchQueue(label: "screen"))
    try await stream.startCapture()
    await watch("started, nothing left out")

    // As Videorc does it: the window comes up, a new list, a new filter.
    @MainActor func leaveOut() async throws {
      outline.orderFrontRegardless()
      try await Task.sleep(nanoseconds: 100_000_000)
      let now = try await content()
      let out = now.windows.filter { $0.windowID == CGWindowID(outline.windowNumber) }
      let started = Date()
      let shown = now.displays.first { $0.displayID == display.displayID } ?? display
      try await stream.updateContentFilter(
        SCContentFilter(display: shown, excludingWindows: out))
      print("filter took \(Int(Date().timeIntervalSince(started) * 1000)) ms, left out \(out.count)")
    }
    @MainActor func leaveNothingOut() async throws {
      outline.orderOut(nil)
      try await stream.updateContentFilter(SCContentFilter(display: display, excludingWindows: []))
    }
    try await leaveOut()
    await watch("1. the outline left out by a new filter")
    try await leaveNothingOut()
    await watch("2. and a filter without it")
    try await stream.stopCapture()
  } catch { print("FAILED:", error) }
  exit(0)
}
app.run()
