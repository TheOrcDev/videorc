// Fixture window for the scene window-switch probe (plan 210 S0).
//
// A tiny AppKit app that opens one normal window filled with a solid colour,
// a large marker letter, a frame counter and a white block sweeping along the
// bottom-left edge, redrawn at 30 fps so ScreenCaptureKit keeps delivering
// frames and a repeated (frozen) frame is visible even at 160x90. Two copies of it, wrapped as
// "Fixture Alpha" (red) and "Fixture Beta" (blue) by
// scripts/fixtures/build-fixture-apps.mjs, stand in for the streamer's apps.
//
// Arguments (each overrides the matching Info.plist key):
//   --color red|blue|white|#rrggbb   VideorcFixtureColor
//   --title "Fixture Alpha"          VideorcFixtureTitle
//   --letter A                       VideorcFixtureLetter
//   --width 1280 --height 800        window frame size (default 1280x800); pass
//                                    1280x720 to fill a 16:9 canvas exactly
//   --x 80 --y 80                    bottom-left origin on the main display
//   --fps 30                         redraw cadence
//   --panel point                    a calm panel instead of the colour: a Save and
//                                    a Deploy button and an error line, for
//                                    smoke:point (plan 274 S9); its places are
//                                    `POINT_PANEL` in lib/point-smoke-gate.mjs
//
// Content clock (plan 210 D8): a strip of 17 black and white cells along the
// top right carries the wall time each frame was drawn, so a smoke can read
// from any recorded frame WHEN its picture was on the screen, without
// aligning the file's timeline to a wall clock. Cells, left to right: a white
// guard, a black guard, 14 bits of (epoch ms / 8) mod 2^14 (most significant
// first), and an even-parity bit. `scripts/lib/smart-scenes-gate.mjs`
// (`decodeContentClock`) reads it back; the geometry lives in both files.
// It is not drawn during a flash.
//
// Signals: SIGUSR1 flashes the whole window white for 200 ms and prints
// `flash drawn_at_ms=<epoch ms>` when the first white frame is drawn. The
// probe uses that frame as a clock anchor between its wall clock and the
// recording's timeline. SIGUSR2 minimizes the window when it is on screen
// and restores it when it is minimized, printing `minimized at_ms=<epoch ms>`
// or `restored at_ms=<epoch ms>` once AppKit has done it (plan 219: a smoke
// host without an Accessibility grant cannot click the yellow button).
// SIGHUP resizes the window to 960x624, then 640x392, then its launch size,
// and prints `resized frame=<w>x<h> at_ms=<epoch ms>` (W117).
//
// stdout, line buffered: `ready pid=<pid> window_number=<CGWindowID>
// title=<title>` once the window is on screen. The window number is the
// ScreenCaptureKit window id Videorc lists as
// `window:screencapturekit:<CGWindowID>`.

import AppKit
import Foundation

setvbuf(stdout, nil, _IOLBF, 0)

struct FixtureOptions {
  var color = NSColor(calibratedRed: 0.85, green: 0.10, blue: 0.10, alpha: 1)
  var colorName = "red"
  var title = "Fixture"
  var letter = "F"
  var width: CGFloat = 1280
  var height: CGFloat = 800
  var x: CGFloat = 80
  var y: CGFloat = 80
  var fps: Double = 30
  var panel = ""
  var still = false
  var shadow = true
}

func parseColor(_ text: String) -> NSColor? {
  switch text.lowercased() {
  case "red": return NSColor(calibratedRed: 0.85, green: 0.10, blue: 0.10, alpha: 1)
  case "blue": return NSColor(calibratedRed: 0.10, green: 0.20, blue: 0.90, alpha: 1)
  case "green": return NSColor(calibratedRed: 0.10, green: 0.75, blue: 0.20, alpha: 1)
  case "white": return NSColor.white
  default:
    var hex = text
    if hex.hasPrefix("#") { hex.removeFirst() }
    guard hex.count == 6, let value = UInt32(hex, radix: 16) else { return nil }
    return NSColor(
      calibratedRed: CGFloat((value >> 16) & 0xff) / 255,
      green: CGFloat((value >> 8) & 0xff) / 255,
      blue: CGFloat(value & 0xff) / 255,
      alpha: 1)
  }
}

func parseOptions() -> FixtureOptions {
  var options = FixtureOptions()
  let info = Bundle.main.infoDictionary ?? [:]
  if let color = info["VideorcFixtureColor"] as? String, let parsed = parseColor(color) {
    options.color = parsed
    options.colorName = color
  }
  if let title = info["VideorcFixtureTitle"] as? String { options.title = title }
  if let letter = info["VideorcFixtureLetter"] as? String { options.letter = letter }

  var arguments = Array(CommandLine.arguments.dropFirst())
  while !arguments.isEmpty {
    let flag = arguments.removeFirst()
    guard flag.hasPrefix("--"), !arguments.isEmpty else { continue }
    let value = arguments.removeFirst()
    switch flag {
    case "--color":
      if let parsed = parseColor(value) {
        options.color = parsed
        options.colorName = value
      }
    case "--title": options.title = value
    case "--letter": options.letter = value
    case "--width": options.width = CGFloat(Double(value) ?? 1280)
    case "--height": options.height = CGFloat(Double(value) ?? 800)
    case "--x": options.x = CGFloat(Double(value) ?? 80)
    case "--y": options.y = CGFloat(Double(value) ?? 80)
    case "--fps": options.fps = max(1, Double(value) ?? 30)
    case "--panel": options.panel = value
    case "--still": options.still = value == "1"
    case "--shadow": options.shadow = value != "0"
    default: break
    }
  }
  return options
}

func epochMilliseconds() -> Int64 {
  Int64((Date().timeIntervalSince1970 * 1000).rounded())
}

/// The content clock's geometry, in fractions of the view (origin top left,
/// as the decoder reads a frame). Keep in step with CONTENT_CLOCK in
/// scripts/lib/smart-scenes-gate.mjs.
let contentClockX0: CGFloat = 0.45
let contentClockX1: CGFloat = 0.97
let contentClockY0: CGFloat = 0.03
let contentClockY1: CGFloat = 0.10
let contentClockDataBits = 14
let contentClockStepMs: Int64 = 8

/// The 17 cells for one draw time: guards 1 and 0, the data bits, parity.
func contentClockCells(epochMs: Int64) -> [Bool] {
  let value = Int((epochMs / contentClockStepMs) & Int64((1 << contentClockDataBits) - 1))
  var cells: [Bool] = [true, false]
  var ones = 0
  for bit in stride(from: contentClockDataBits - 1, through: 0, by: -1) {
    let on = (value >> bit) & 1 == 1
    if on { ones += 1 }
    cells.append(on)
  }
  cells.append(ones % 2 == 1)
  return cells
}

final class FixtureView: NSView {
  let color: NSColor
  let letter: String
  var frameCounter: UInt64 = 0
  var flashUntil: TimeInterval = 0
  var flashReported = true

  init(frame: NSRect, color: NSColor, letter: String) {
    self.color = color
    self.letter = letter
    super.init(frame: frame)
  }

  required init?(coder: NSCoder) { fatalError("not used") }

  override var isOpaque: Bool { true }

  func flash(durationMs: Double) {
    flashUntil = Date().timeIntervalSince1970 + durationMs / 1000
    flashReported = false
    needsDisplay = true
  }

  override func draw(_ dirtyRect: NSRect) {
    let now = Date().timeIntervalSince1970
    let flashing = now < flashUntil
    (flashing ? NSColor.white : color).setFill()
    bounds.fill()
    if flashing && !flashReported {
      flashReported = true
      print("flash drawn_at_ms=\(epochMilliseconds())")
    }

    // The marker letter is a darker shade of the fill, so the centre of the
    // frame still classifies as the fixture's colour at any sample size.
    let letterStyle = NSMutableParagraphStyle()
    letterStyle.alignment = .center
    let letterFont = NSFont.boldSystemFont(ofSize: bounds.height * 0.55)
    let letterAttributes: [NSAttributedString.Key: Any] = [
      .font: letterFont,
      .foregroundColor: NSColor.black.withAlphaComponent(flashing ? 0.08 : 0.22),
      .paragraphStyle: letterStyle,
    ]
    let letterSize = (letter as NSString).size(withAttributes: letterAttributes)
    let letterRect = NSRect(
      x: 0, y: (bounds.height - letterSize.height) / 2, width: bounds.width,
      height: letterSize.height)
    (letter as NSString).draw(in: letterRect, withAttributes: letterAttributes)

    // A small counter in the top-left corner changes every tick so the window
    // never goes still and ScreenCaptureKit keeps publishing frames.
    let counterAttributes: [NSAttributedString.Key: Any] = [
      .font: NSFont.monospacedDigitSystemFont(ofSize: 28, weight: .semibold),
      .foregroundColor: NSColor.white.withAlphaComponent(flashing ? 0.0 : 0.9),
    ]
    let counterText = String(format: "%08llu", frameCounter) as NSString
    counterText.draw(
      at: NSPoint(x: 16, y: bounds.height - 56), withAttributes: counterAttributes)

    // The content clock: when this frame was drawn, readable from any copy.
    if !flashing {
      let cells = contentClockCells(epochMs: epochMilliseconds())
      let stripX = bounds.width * contentClockX0
      let stripWidth = bounds.width * (contentClockX1 - contentClockX0)
      // AppKit's origin is bottom left; the fractions are from the top.
      let stripY = bounds.height * (1 - contentClockY1)
      let stripHeight = bounds.height * (contentClockY1 - contentClockY0)
      let cellWidth = stripWidth / CGFloat(cells.count)
      for (index, on) in cells.enumerated() {
        (on ? NSColor.white : NSColor.black).setFill()
        NSRect(
          x: stripX + CGFloat(index) * cellWidth, y: stripY, width: cellWidth + 0.5,
          height: stripHeight
        ).fill()
      }
    }

    // Motion the probe can see after downscaling: a white block that sweeps
    // the bottom-left 40% of the window in 12 steps (bottom 8% of the height).
    if !flashing {
      let sweepWidth = bounds.width * 0.4
      let blockWidth = bounds.width * 0.06
      let step = CGFloat(frameCounter % 12) / 12
      let blockRect = NSRect(
        x: step * (sweepWidth - blockWidth), y: 0, width: blockWidth, height: bounds.height * 0.08)
      NSColor.white.withAlphaComponent(0.95).setFill()
      blockRect.fill()
    }
  }
}

/// The panel `smoke:point` names things on. Nothing in it is near the ring's
/// yellow, only Deploy is green (its width reads the zoom), and the one moving
/// block stays at the bottom edge so ScreenCaptureKit keeps delivering frames.
final class PointPanelView: NSView {
  var frameCounter: UInt64 = 0

  override var isOpaque: Bool { true }

  /// Fractions of the panel from the top left, as POINT_PANEL gives them.
  private func area(_ x: CGFloat, _ y: CGFloat, _ w: CGFloat, _ h: CGFloat) -> NSRect {
    NSRect(
      x: (x - w / 2) * bounds.width, y: (1 - y - h / 2) * bounds.height,
      width: w * bounds.width, height: h * bounds.height)
  }

  private func write(_ text: String, in area: NSRect, font: NSFont, color: NSColor) {
    let attributes: [NSAttributedString.Key: Any] = [.font: font, .foregroundColor: color]
    let size = (text as NSString).size(withAttributes: attributes)
    (text as NSString).draw(
      at: NSPoint(x: area.midX - size.width / 2, y: area.midY - size.height / 2),
      withAttributes: attributes)
  }

  private func button(_ title: String, in area: NSRect, fill: NSColor) {
    fill.setFill()
    NSBezierPath(roundedRect: area, xRadius: 10, yRadius: 10).fill()
    write(
      title, in: area, font: .systemFont(ofSize: bounds.height * 0.055, weight: .semibold),
      color: .white)
  }

  override func draw(_ dirtyRect: NSRect) {
    parseColor("#eceef2")!.setFill()
    bounds.fill()
    button("Save", in: area(0.26, 0.34, 0.16, 0.12), fill: parseColor("#2563eb")!)
    button("Deploy", in: area(0.70, 0.34, 0.16, 0.12), fill: parseColor("#1f9d55")!)
    write(
      "error: mismatched types", in: area(0.5, 0.70, 0.5, 0.08),
      font: .monospacedSystemFont(ofSize: bounds.height * 0.047, weight: .semibold),
      color: parseColor("#b91c1c")!)
    parseColor("#aab0ba")!.setFill()
    let step = CGFloat(frameCounter % 12) / 12
    NSRect(
      x: step * bounds.width * 0.34, y: 0, width: bounds.width * 0.06,
      height: bounds.height * 0.05
    ).fill()
  }
}

final class FixtureDelegate: NSObject, NSApplicationDelegate, NSWindowDelegate {
  let options: FixtureOptions
  var window: NSWindow?
  var view: FixtureView?
  var timer: Timer?
  var signalSource: DispatchSourceSignal?
  var sightSignalSource: DispatchSourceSignal?
  var resizeSignalSource: DispatchSourceSignal?
  var resizes = 0

  init(options: FixtureOptions) {
    self.options = options
  }

  func applicationDidFinishLaunching(_ notification: Notification) {
    let contentRect = NSRect(
      x: options.x, y: options.y, width: options.width, height: options.height)
    let window = NSWindow(
      contentRect: contentRect,
      styleMask: [.titled, .closable, .miniaturizable, .resizable, .fullSizeContentView],
      backing: .buffered,
      defer: false)
    window.title = options.title
    // The colour runs under the title bar, so the whole captured window is
    // one solid picture (no chrome strip at the top).
    window.titlebarAppearsTransparent = true
    window.titleVisibility = .hidden
    window.isReleasedWhenClosed = false
    window.delegate = self
    // The requested size is the whole window frame (title bar included), so a
    // 1280x720 fixture fills a 16:9 canvas edge to edge.
    window.setFrame(contentRect, display: false)
    let view = FixtureView(frame: contentRect, color: options.color, letter: options.letter)
    let panel = options.panel == "point" ? PointPanelView(frame: contentRect) : nil
    window.contentView = panel ?? view
    window.hasShadow = options.shadow
    window.makeKeyAndOrderFront(nil)
    self.window = window
    self.view = view

    NSApp.activate(ignoringOtherApps: true)

    timer = Timer.scheduledTimer(withTimeInterval: 1.0 / options.fps, repeats: true) {
      [weak view, weak panel, still = options.still] _ in
      // A still window draws once, and again only around a flash.
      if still {
        if let view, view.flashUntil > 0, Date().timeIntervalSince1970 >= view.flashUntil {
          view.flashUntil = 0
          view.needsDisplay = true
        }
        return
      }
      if let panel {
        panel.frameCounter &+= 1
        panel.needsDisplay = true
        return
      }
      guard let view else { return }
      view.frameCounter &+= 1
      view.needsDisplay = true
    }
    RunLoop.main.add(timer!, forMode: .common)

    signal(SIGUSR1, SIG_IGN)
    let source = DispatchSource.makeSignalSource(signal: SIGUSR1, queue: .main)
    source.setEventHandler { [weak view] in
      print("flash requested_at_ms=\(epochMilliseconds())")
      view?.flash(durationMs: 200)
    }
    source.resume()
    signalSource = source

    signal(SIGUSR2, SIG_IGN)
    let sight = DispatchSource.makeSignalSource(signal: SIGUSR2, queue: .main)
    sight.setEventHandler { [weak self] in
      guard let window = self?.window else { return }
      if window.isMiniaturized {
        window.deminiaturize(nil)
      } else {
        window.miniaturize(nil)
      }
    }
    sight.resume()
    sightSignalSource = sight

    signal(SIGHUP, SIG_IGN)
    let resize = DispatchSource.makeSignalSource(signal: SIGHUP, queue: .main)
    resize.setEventHandler { [weak self] in self?.resizeToNext() }
    resize.resume()
    resizeSignalSource = resize

    print(
      "ready pid=\(ProcessInfo.processInfo.processIdentifier) window_number=\(window.windowNumber) title=\(options.title) color=\(options.colorName) frame=\(Int(window.frame.width))x\(Int(window.frame.height))"
    )
  }

  /// The whole window, title bar included, with its top left corner in place.
  func resizeToNext() {
    guard let window else { return }
    let sizes: [(CGFloat, CGFloat)] = [(960, 624), (640, 392), (options.width, options.height)]
    let (width, height) = sizes[resizes % sizes.count]
    resizes += 1
    let top = window.frame.maxY
    window.setFrame(
      NSRect(x: window.frame.minX, y: top - height, width: width, height: height), display: true)
    print(
      "resized frame=\(Int(window.frame.width))x\(Int(window.frame.height)) at_ms=\(epochMilliseconds())"
    )
  }

  func windowWillClose(_ notification: Notification) {
    NSApp.terminate(nil)
  }

  func windowDidMiniaturize(_ notification: Notification) {
    print("minimized at_ms=\(epochMilliseconds())")
  }

  func windowDidDeminiaturize(_ notification: Notification) {
    print("restored at_ms=\(epochMilliseconds())")
  }

  func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    true
  }
}

let options = parseOptions()
// App Nap would throttle the redraw timer once the window is covered, and a
// still window stops ScreenCaptureKit's frames: hold a user-initiated activity.
let activity = ProcessInfo.processInfo.beginActivity(
  options: [.userInitiated, .latencyCritical, .idleDisplaySleepDisabled],
  reason: "Videorc fixture keeps animating while captured")
_ = activity
let app = NSApplication.shared
app.setActivationPolicy(.regular)
let delegate = FixtureDelegate(options: options)
app.delegate = delegate
app.run()
