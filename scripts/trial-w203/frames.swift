// Trial for W203, never merged. Which windows get frames on a hosted Mac? No Videorc code in here.
//   frames probe   a window whose CAMetalDisplayLink is used as GPUI uses it: it draws once a second, pauses when
//                  there is nothing to draw and is woken for the next. Says how long each of eight wakes took.
//   frames mover   a 24 point window in the corner that changes thirty times a second, until it is ended.
import AppKit
import Metal
import QuartzCore

let mode = CommandLine.arguments.dropFirst().first ?? "probe"
let app = NSApplication.shared
app.setActivationPolicy(mode == "mover" ? .accessory : .regular)

func makeWindow(_ rect: NSRect, _ level: NSWindow.Level) -> NSWindow {
    let window = NSWindow(contentRect: rect, styleMask: [.borderless], backing: .buffered, defer: false)
    window.level = level
    window.isReleasedWhenClosed = false
    window.contentView!.wantsLayer = true
    window.orderFrontRegardless()
    return window
}

final class Probe: NSObject, CAMetalDisplayLinkDelegate {
    let device = MTLCreateSystemDefaultDevice()!
    let layer = CAMetalLayer()
    lazy var queue = device.makeCommandQueue()!
    var link: CAMetalDisplayLink!
    var askedAt: Double?
    var took: [Int] = []
    var updates = 0

    func start(in window: NSWindow) {
        layer.device = device
        layer.frame = window.contentView!.bounds
        layer.drawableSize = layer.frame.size
        window.contentView!.layer!.addSublayer(layer)
        link = CAMetalDisplayLink(metalLayer: layer)
        link.delegate = self
        link.add(to: .main, forMode: .common)
    }

    func ask() {
        // Still waiting for the last one: it counts from when it was first asked for.
        if askedAt == nil { askedAt = CACurrentMediaTime() }
        link.isPaused = false
    }

    func metalDisplayLink(_ link: CAMetalDisplayLink, needsUpdate update: CAMetalDisplayLink.Update) {
        updates += 1
        guard let asked = askedAt else {
            link.isPaused = true
            return
        }
        askedAt = nil
        took.append(Int((CACurrentMediaTime() - asked) * 1000))
        let pass = MTLRenderPassDescriptor()
        pass.colorAttachments[0].texture = update.drawable.texture
        pass.colorAttachments[0].loadAction = .clear
        pass.colorAttachments[0].storeAction = .store
        pass.colorAttachments[0].clearColor = MTLClearColor(red: Double(took.count % 2), green: 0.4, blue: 0.4, alpha: 1)
        let buffer = queue.makeCommandBuffer()!
        buffer.makeRenderCommandEncoder(descriptor: pass)!.endEncoding()
        buffer.present(update.drawable)
        buffer.commit()
    }
}

var window: NSWindow
let probe = Probe()
if mode == "mover" {
    window = makeWindow(NSRect(x: 0, y: 0, width: 24, height: 24), .screenSaver)
    var n = 0
    Timer.scheduledTimer(withTimeInterval: 1.0 / 30, repeats: true) { _ in
        n += 1
        window.contentView!.layer!.backgroundColor = NSColor(white: n % 2 == 0 ? 0.3 : 0.6, alpha: 1).cgColor
    }
} else {
    window = makeWindow(NSRect(x: 200, y: 200, width: 300, height: 200), .normal)
    app.activate(ignoringOtherApps: true)
    probe.start(in: window)
    var asked = 0
    Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { _ in
        if asked == 8 {
            let seen = window.occlusionState.contains(.visible)
            print("drawn \(probe.took.count) of 8, each after ms \(probe.took), updates \(probe.updates), visible \(seen)")
            exit(0)
        }
        asked += 1
        probe.ask()
    }
}
app.run()
