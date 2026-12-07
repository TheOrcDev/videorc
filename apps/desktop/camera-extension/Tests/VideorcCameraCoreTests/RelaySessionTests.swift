import XCTest

@testable import VideorcCameraCore

/// A sink consume completes asynchronously, so its completion can land after
/// the producer let go of the sink. It must not bring the stopped producer's
/// last frame back (the picture would turn live again for a second and the
/// relay would hold the frame's 1080p surface until viewers leave).
final class RelaySessionTests: XCTestCase {
    func testAPushFromTheStreamingSessionIsRecorded() {
        var relay = RelayState()
        relay.sinkStarted()
        let session = relay.sinkSession
        XCTAssertTrue(relay.pushed(at: 10, session: session))
        XCTAssertEqual(relay.picture(now: 10.1), .live)
    }

    func testACompletionAfterTheSinkStoppedChangesNothing() {
        var relay = RelayState()
        relay.sinkStarted()
        let session = relay.sinkSession
        relay.sinkStopped()
        XCTAssertFalse(relay.accepts(session: session))
        XCTAssertFalse(relay.pushed(at: 10, session: session))
        XCTAssertNil(relay.lastPushAt)
        XCTAssertEqual(relay.picture(now: 10.1), .still(.notRunning))
    }

    func testACompletionFromBeforeARestartChangesNothing() {
        var relay = RelayState()
        relay.sinkStarted()
        let stale = relay.sinkSession
        relay.sinkStopped()
        relay.sinkStarted()
        // The restart armed its own consume loop; the stale one must neither
        // record its frame nor keep a second loop going.
        XCTAssertFalse(relay.accepts(session: stale))
        XCTAssertFalse(relay.pushed(at: 10, session: stale))
        XCTAssertNil(relay.lastPushAt)
        XCTAssertTrue(relay.pushed(at: 11, session: relay.sinkSession))
        XCTAssertEqual(relay.lastPushAt, 11)
    }
}
