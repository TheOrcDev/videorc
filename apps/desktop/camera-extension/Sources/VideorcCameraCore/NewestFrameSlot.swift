/// The newest buffer the producer pushed into the sink, handed to the source
/// stream on the camera's own frame clock instead of the moment it arrives.
///
/// Forwarding on arrival passed the sink's timing straight to every app: the
/// consume loop is one XPC round trip per buffer, so under load buffers came
/// out two or three at a time, and AVFoundation readers that keep only the
/// newest frame (FFmpeg's avfoundation input, any output that discards late
/// frames) showed about 19-20 fps of a 30 fps program. On the clock each tick
/// sends exactly one frame: the newest, or the last one again when nothing
/// newer came, so a reader sees an even 30 fps whatever the hand-off did.
public struct NewestFrameSlot<Frame> {
    public private(set) var frame: Frame?
    /// Arrivals since the last tick.
    public private(set) var pending = 0
    public private(set) var counters = Counters()

    public struct Counters: Equatable {
        public var ticks = 0
        /// Ticks that sent the frame again because nothing newer arrived.
        public var repeats = 0
        /// Arrivals replaced by a newer one before any tick sent them.
        public var superseded = 0

        public init() {}
    }

    public init() {}

    public mutating func arrived(_ frame: Frame) {
        self.frame = frame
        pending += 1
    }

    /// One frame-clock tick: the frame to send, `nil` only before the first
    /// arrival (or after `reset`).
    public mutating func tick() -> Frame? {
        guard let frame else {
            return nil
        }
        counters.ticks += 1
        if pending == 0 {
            counters.repeats += 1
        } else {
            counters.superseded += pending - 1
        }
        pending = 0
        return frame
    }

    /// The producer let go of the sink: never send its last buffer again.
    public mutating func reset() {
        frame = nil
        pending = 0
    }
}
