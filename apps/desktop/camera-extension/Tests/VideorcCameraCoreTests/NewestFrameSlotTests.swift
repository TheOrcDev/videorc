import XCTest

@testable import VideorcCameraCore

final class NewestFrameSlotTests: XCTestCase {
    func testNothingToSendBeforeTheFirstArrival() {
        var slot = NewestFrameSlot<Int>()
        XCTAssertNil(slot.tick())
        XCTAssertEqual(slot.counters.ticks, 0)
    }

    func testABurstSendsOnlyTheNewestOnTheNextTick() {
        var slot = NewestFrameSlot<Int>()
        slot.arrived(1)
        slot.arrived(2)
        slot.arrived(3)
        XCTAssertEqual(slot.tick(), 3)
        XCTAssertEqual(slot.counters.superseded, 2)
        XCTAssertEqual(slot.counters.repeats, 0)
    }

    func testATickWithNothingNewerRepeatsTheLastFrame() {
        var slot = NewestFrameSlot<Int>()
        slot.arrived(7)
        XCTAssertEqual(slot.tick(), 7)
        XCTAssertEqual(slot.tick(), 7)
        XCTAssertEqual(slot.counters.repeats, 1)
        XCTAssertEqual(slot.counters.ticks, 2)
    }

    func testTakingTheCountersZeroesThemForTheNextSinkSession() {
        var slot = NewestFrameSlot<Int>()
        slot.arrived(1)
        slot.arrived(2)
        _ = slot.tick()
        _ = slot.tick()
        XCTAssertEqual(slot.takeCounters(), .init(ticks: 2, repeats: 1, superseded: 1))
        XCTAssertEqual(slot.counters, .init())
    }

    func testResetForgetsTheProducersLastFrame() {
        var slot = NewestFrameSlot<Int>()
        slot.arrived(1)
        slot.reset()
        XCTAssertNil(slot.tick())
        XCTAssertEqual(slot.pending, 0)
    }

    /// The measured failure: a 30 fps producer whose buffers reach the
    /// extension in pairs and triples. Forwarding on arrival hands a reader
    /// that keeps only the newest frame one picture per bunch (about 19 fps
    /// here); the frame clock sends one per tick, every tick.
    func testBunchedArrivalsStillSendOneFramePerTick() {
        // 30 frames pushed every 33.3 ms; each waits until the last frame of
        // its bunch (sizes 1, 2, 3, ...) is through, then all arrive at once.
        let interval = 1000.0 / 30.0
        var arrivals: [Double] = []
        var bunchSizes: [Int] = []
        var frame = 0
        while frame < 30 {
            let size = min([1, 2, 3][bunchSizes.count % 3], 30 - frame)
            let lastNominal = Double(frame + size - 1) * interval
            arrivals.append(contentsOf: Array(repeating: lastNominal, count: size))
            bunchSizes.append(size)
            frame += size
        }
        // On arrival, a newest-only reader keeps one frame per bunch.
        XCTAssertEqual(bunchSizes.count, 15, "the fixture shows 15 pictures on arrival")

        var slot = NewestFrameSlot<Int>()
        var sent: [Int] = []
        var next = 0
        for tick in 0..<30 {
            // The clock ticks half a frame after each nominal push.
            let now = Double(tick) * interval + interval / 2
            while next < arrivals.count, arrivals[next] <= now {
                slot.arrived(next)
                next += 1
            }
            if let frame = slot.tick() {
                sent.append(frame)
            }
        }
        XCTAssertEqual(sent.count, 30, "one frame on every tick")
        XCTAssertEqual(sent, sent.sorted(), "never an older frame after a newer one")
        XCTAssertEqual(sent.last, 29)
    }
}
