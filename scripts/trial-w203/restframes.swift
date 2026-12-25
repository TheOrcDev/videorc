// Does this Mac still send frames to a window that rests? No Videorc code in here (W203, never merged).
// It draws only in its own 300x200 window for about 50 seconds and ends by itself, after 80 at the latest. It takes
// no focus and no clicks, sends no events, and uses no screen recording, camera, microphone, network or file.
// Once a second it asks for a picture, as the app does: its CAMetalDisplayLink is paused while there is nothing to
// draw and woken for the next one. A picture has the whole second, so 30, 60 or 120 Hz make no difference.
// It prints the milliseconds each picture took, or "-" where none came in that second.
// "h" is a second in which macOS counted the window as hidden or its display slept: that one says nothing.
import AppKit
import Metal
import QuartzCore

DispatchQueue.global().asyncAfter(deadline: .now() + 80) {
    print("RESULT: stopped after 80 seconds, no answer")
    exit(2)
}

func fact(_ name: String) -> String {
    var size = 0
    guard sysctlbyname(name, nil, &size, nil, 0) == 0, size > 0 else { return "unknown" }
    var bytes = [UInt8](repeating: 0, count: size)
    guard sysctlbyname(name, &bytes, &size, nil, 0) == 0 else { return "unknown" }
    if name == "kern.hv_vmm_present" { return bytes[0] == 0 ? "no" : "yes" }
    return String(decoding: bytes.prefix { $0 != 0 }, as: UTF8.self)
}

final class Probe: NSObject, CAMetalDisplayLinkDelegate {
    let device = MTLCreateSystemDefaultDevice()!
    let layer = CAMetalLayer()
    lazy var queue = device.makeCommandQueue()!
    var link: CAMetalDisplayLink!
    var askedAt: Double?
    var took: [Int?] = []
    var hidden: Set<Int> = []

    func start(in view: NSView) {
        layer.device = device
        layer.frame = view.bounds
        layer.drawableSize = layer.frame.size
        view.layer!.addSublayer(layer)
        link = CAMetalDisplayLink(metalLayer: layer)
        link.delegate = self
        link.add(to: .main, forMode: .common)
    }

    func ask() {
        took.append(nil)
        askedAt = CACurrentMediaTime()
        link.isPaused = false
    }

    func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update) {
        guard let asked = askedAt else {
            link.isPaused = true
            return
        }
        askedAt = nil
        took[took.count - 1] = Int((CACurrentMediaTime() - asked) * 1000)
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = update.drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(took.count % 2) / 3, green: 0.3, blue: 0.4, alpha: 1)
        let buffer = queue.makeCommandBuffer()!
        buffer.makeRenderCommandEncoder(descriptor: pass)!.endEncoding()
        buffer.present(update.drawable)
        buffer.commit()
    }
}

let app = NSApplication.shared
app.setActivationPolicy(.accessory)
let info = ProcessInfo.processInfo
print("system: macOS \(info.operatingSystemVersionString), \(fact("hw.model")), \(fact("machdep.cpu.brand_string")), virtual machine: \(fact("kern.hv_vmm_present")), low power mode: \(info.isLowPowerModeEnabled)")
func displayID(_ screen: NSScreen) -> CGDirectDisplayID {
    (screen.deviceDescription[NSDeviceDescriptionKey("NSScreenNumber")] as? NSNumber)?.uint32Value ?? 0
}
func about(_ screen: NSScreen) -> String {
    let id = displayID(screen)
    let rate = CGDisplayCopyDisplayMode(id)?.refreshRate ?? -1
    return "\(Int(screen.frame.width))x\(Int(screen.frame.height)) at \(screen.backingScaleFactor)x, \(rate) Hz (0 = not told), at most \(screen.maximumFramesPerSecond) a second, built in: \(CGDisplayIsBuiltin(id) != 0), asleep: \(CGDisplayIsAsleep(id) != 0)"
}
for screen in NSScreen.screens { print("display: \(about(screen))") }
// The built-in display where there is one.
guard let home = NSScreen.screens.first(where: { CGDisplayIsBuiltin(displayID($0)) != 0 }) ?? NSScreen.screens.first else {
    print("RESULT: NO ANSWER, no display")
    exit(1)
}
let homeID = displayID(home)

let window = NSWindow(contentRect: NSRect(x: home.frame.minX + 200, y: home.frame.minY + 200, width: 300, height: 200), styleMask: [.borderless], backing: .buffered, defer: false)
window.level = .floating
window.ignoresMouseEvents = true
window.isReleasedWhenClosed = false
let view = window.contentView!
view.wantsLayer = true
window.orderFrontRegardless()
print("the window is on: \(window.screen.map(about) ?? "no display")")
let probe = Probe()
func hiddenNow() -> Bool {
    !window.occlusionState.contains(.visible) || CGDisplayIsAsleep(homeID) != 0 || window.screen.map(displayID) != homeID
}
probe.start(in: view)

// The spot moves only in the second part, inside this window.
let spot = CALayer()
spot.frame = CGRect(x: 0, y: 0, width: 24, height: 24)
spot.zPosition = 1
var moving = false
var turn = 0
Timer.scheduledTimer(withTimeInterval: 1.0 / 30, repeats: true) { _ in
    guard moving else { return }
    turn += 1
    CATransaction.begin()
    CATransaction.setDisableActions(true)
    spot.backgroundColor = NSColor(white: turn % 2 == 0 ? 0.3 : 0.6, alpha: 1).cgColor
    CATransaction.commit()
}

let parts: [(name: String, wakes: Int, moves: Bool)] = [("resting", 30, false), ("beside a moving spot", 8, true), ("resting again", 10, false)]
var part = 0
var missed: [Int] = []
var hiddenSeconds = 0
Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
    // Seen at the start of a second and at its end.
    if !probe.took.isEmpty && hiddenNow() { probe.hidden.insert(probe.took.count - 1) }
    if probe.took.count == parts[part].wakes {
        let results = probe.took.enumerated().map { n, ms -> String in
            ms.map(String.init) ?? (probe.hidden.contains(n) ? "h" : "-")
        }
        let lost = results.filter { $0 == "-" }.count
        print("\(parts[part].name): \(probe.took.compactMap { $0 }.count) of \(parts[part].wakes) pictures came, \(lost) missed, \(probe.hidden.count) seconds hidden; ms: \(results.joined(separator: " "))")
        missed.append(lost)
        hiddenSeconds += probe.hidden.count
        part += 1
        if part == parts.count {
            let resting = missed[0] + missed[2]
            if hiddenSeconds > 0 {
                print("RESULT: NO ANSWER, the window was hidden or the display slept for \(hiddenSeconds) seconds")
            } else if missed[1] > 1 {
                // One may still be lost while the pictures come back.
                print("RESULT: NO ANSWER, the control failed: \(missed[1]) of 8 missed beside a moving spot")
            } else if resting > 0 {
                print("RESULT: MISSED A PICTURE, \(resting) of 40 while resting, \(missed[1]) of 8 beside a moving spot")
            } else {
                print("RESULT: FINE, 0 of 40 missed while resting, \(missed[1]) of 8 beside a moving spot")
            }
            exit(0)
        }
        probe.took = []
        probe.hidden = []
        probe.askedAt = nil
        moving = parts[part].moves
        if moving { view.layer!.addSublayer(spot) } else { spot.removeFromSuperlayer() }
    }
    probe.ask()
    if hiddenNow() { probe.hidden.insert(probe.took.count - 1) }
}
app.run()
