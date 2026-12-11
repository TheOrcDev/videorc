import CoreMedia
import CoreMediaIO
import CoreVideo
import Foundation
import IOKit.audio
import VideorcCameraCore

/// One device, "Videorc Camera", with a source stream other apps read and a
/// sink stream the Videorc producer pushes into. The relay between them runs
/// on one serial queue: every `send` to the source stream goes through it.
final class VideorcCameraDeviceSource: NSObject, CMIOExtensionDeviceSource {
    private(set) var device: CMIOExtensionDevice!
    private var sourceStreamSource: VideorcCameraSourceStreamSource!
    private var sinkStreamSource: VideorcCameraSinkStreamSource!

    private let relayQueue = DispatchQueue(label: "\(VideorcCameraIdentifiers.extensionBundleID).relay")
    private var relay = RelayState()
    private var sinkClient: CMIOExtensionClient?
    private var frameTimer: DispatchSourceTimer?
    /// The newest sink buffer, sent on `frameTimer` (see `NewestFrameSlot`).
    private var newest = NewestFrameSlot<CMSampleBuffer>()
    private let stills = StillRenderer(format: .program)
    private let frameDuration = CMTime(
        value: 1,
        timescale: CMTimeScale(CameraFormat.program.framesPerSecond)
    )

    private let clientCountProperty = CMIOExtensionProperty(
        rawValue: VideorcCameraIdentifiers.clientCountProperty
    )
    private let producerWordProperty = CMIOExtensionProperty(
        rawValue: VideorcCameraIdentifiers.producerWordProperty
    )

    override init() {
        super.init()
        guard let deviceID = UUID(uuidString: VideorcCameraIdentifiers.deviceUUID),
            let sourceStreamID = UUID(uuidString: VideorcCameraIdentifiers.sourceStreamUUID),
            let sinkStreamID = UUID(uuidString: VideorcCameraIdentifiers.sinkStreamUUID)
        else {
            fatalError("identifiers.json holds an invalid UUID")
        }
        device = CMIOExtensionDevice(
            localizedName: VideorcCameraIdentifiers.cameraName,
            deviceID: deviceID,
            legacyDeviceID: nil,
            source: self
        )

        let format = CameraFormat.program
        var formatDescription: CMFormatDescription?
        let status = CMVideoFormatDescriptionCreate(
            allocator: kCFAllocatorDefault,
            codecType: format.pixelFormat,
            width: Int32(format.width),
            height: Int32(format.height),
            extensions: nil,
            formatDescriptionOut: &formatDescription
        )
        guard status == noErr, let formatDescription else {
            fatalError("CMVideoFormatDescriptionCreate failed: \(status)")
        }
        let streamFormat = CMIOExtensionStreamFormat(
            formatDescription: formatDescription,
            maxFrameDuration: frameDuration,
            minFrameDuration: frameDuration,
            validFrameDurations: nil
        )
        sourceStreamSource = VideorcCameraSourceStreamSource(
            streamID: sourceStreamID,
            streamFormat: streamFormat,
            frameDuration: frameDuration,
            deviceSource: self
        )
        sinkStreamSource = VideorcCameraSinkStreamSource(
            streamID: sinkStreamID,
            streamFormat: streamFormat,
            frameDuration: frameDuration,
            deviceSource: self
        )
        do {
            try device.addStream(sourceStreamSource.stream)
            try device.addStream(sinkStreamSource.stream)
        } catch {
            fatalError("Could not add the Videorc Camera streams: \(error.localizedDescription)")
        }
    }

    // MARK: - CMIOExtensionDeviceSource

    var availableProperties: Set<CMIOExtensionProperty> {
        [.deviceTransportType, .deviceModel, clientCountProperty, producerWordProperty]
    }

    func deviceProperties(
        forProperties properties: Set<CMIOExtensionProperty>
    ) throws -> CMIOExtensionDeviceProperties {
        let deviceProperties = CMIOExtensionDeviceProperties(dictionary: [:])
        if properties.contains(.deviceTransportType) {
            deviceProperties.transportType = kIOAudioDeviceTransportTypeVirtual
        }
        if properties.contains(.deviceModel) {
            deviceProperties.model = VideorcCameraIdentifiers.cameraName
        }
        let snapshot = relayQueue.sync { relay }
        if properties.contains(clientCountProperty) {
            deviceProperties.setPropertyState(
                CMIOExtensionPropertyState(value: NSNumber(value: snapshot.sourceClients.count)),
                forProperty: clientCountProperty
            )
        }
        if properties.contains(producerWordProperty) {
            deviceProperties.setPropertyState(
                CMIOExtensionPropertyState(value: snapshot.producerWord.rawValue as NSString),
                forProperty: producerWordProperty
            )
        }
        return deviceProperties
    }

    func setDeviceProperties(_ deviceProperties: CMIOExtensionDeviceProperties) throws {
        if let state = deviceProperties.propertiesDictionary[producerWordProperty],
            let word = state.value as? String
        {
            relayQueue.async {
                self.relay.producerWord = ProducerWord(word: word)
                cameraLog.info("producer word: \(word, privacy: .public)")
                self.publishProducerWord()
            }
        }
    }

    /// Runs on `relayQueue`. CMIO caches custom properties in every client
    /// until the extension says they changed (plan 214 P0a, measured), so
    /// each change to the producer word, the producer's own set and the
    /// reset when it lets go of the sink, is announced; a reader (the
    /// backend's diagnostics, the F2 smoke) then sees the word the still is
    /// drawn from.
    private func publishProducerWord() {
        device.notifyPropertiesChanged([
            producerWordProperty: CMIOExtensionPropertyState<AnyObject>(
                value: relay.producerWord.rawValue as NSString
            )
        ])
    }

    // MARK: - Source clients (D13)

    func sourceClientStarted() {
        relayQueue.async {
            let count = self.relay.sourceClients.clientStarted()
            self.publishClientCount(count)
            self.ensureFrameTimer()
        }
    }

    func sourceClientStopped() {
        relayQueue.async {
            let count = self.relay.sourceClients.clientStopped()
            self.publishClientCount(count)
            if count == 0 {
                self.stopFrameTimer()
            }
        }
    }

    private func publishClientCount(_ count: Int) {
        cameraLog.info("viewers: \(count)")
        device.notifyPropertiesChanged([
            clientCountProperty: CMIOExtensionPropertyState<AnyObject>(value: NSNumber(value: count))
        ])
    }

    // MARK: - The sink (the Videorc producer)

    func sinkAuthorized(_ client: CMIOExtensionClient) -> Bool {
        let signingID = client.signingID
        switch SinkAccessPolicy.decide(signingID: signingID) {
        case .denied:
            cameraLog.error("refused a sink client signed as \(signingID ?? "nil", privacy: .public)")
            return false
        case .allowedUnverified:
            cameraLog.notice("sink client signing id unavailable (reported \(signingID ?? "nil", privacy: .public)); accepted unverified")
        case .allowed:
            break
        }
        relayQueue.sync { sinkClient = client }
        return true
    }

    func sinkStarted() {
        relayQueue.async {
            self.relay.sinkStarted()
            self.consumeNextSinkBuffer()
        }
    }

    func sinkStopped() {
        relayQueue.async {
            self.relay.sinkStopped()
            self.sinkClient = nil
            let counters = self.newest.takeCounters()
            cameraLog.info("relay: \(counters.ticks) ticks, \(counters.repeats) repeats, \(counters.superseded) superseded")
            self.newest.reset()
            // The word reset to `unknown` with the sink: say so, or a client
            // keeps reading the producer's last word.
            self.publishProducerWord()
        }
    }

    /// Runs on `relayQueue`. Re-arms itself after every buffer while the sink
    /// streams; the newest pushed buffer waits in `newest` for the next tick
    /// of the frame clock, so bunched hand-offs never reach a reader bunched.
    private func consumeNextSinkBuffer() {
        guard relay.sinkStreaming, let client = sinkClient else {
            return
        }
        let session = relay.sinkSession
        sinkStreamSource.stream.consumeSampleBuffer(from: client) { [weak self] sampleBuffer, sequenceNumber, _, _, error in
            guard let self else {
                return
            }
            self.relayQueue.async {
                // A completion still in flight when the producer let go (or
                // after it came back, which armed its own loop) changes
                // nothing: no live picture, no held buffer, no second loop.
                guard self.relay.accepts(session: session) else {
                    return
                }
                if let sampleBuffer {
                    let now = CMClockGetTime(CMClockGetHostTimeClock())
                    self.relay.pushed(at: now.seconds, session: session)
                    if self.relay.sourceClients.isStreaming {
                        self.newest.arrived(sampleBuffer)
                    }
                    self.sinkStreamSource.stream.notifyScheduledOutputChanged(
                        CMIOExtensionScheduledOutput(
                            sequenceNumber: sequenceNumber,
                            hostTimeInNanoseconds: UInt64(now.seconds * Double(NSEC_PER_SEC))
                        )
                    )
                    self.consumeNextSinkBuffer()
                } else {
                    if let error {
                        cameraLog.error("sink consume failed: \(error.localizedDescription, privacy: .public)")
                    }
                    // A failed consume without a buffer must not spin.
                    self.relayQueue.asyncAfter(deadline: .now() + .milliseconds(50)) {
                        guard self.relay.accepts(session: session) else {
                            return
                        }
                        self.consumeNextSinkBuffer()
                    }
                }
            }
        }
    }

    // MARK: - The frame clock (stills, D12, and the relay)

    /// Runs on `relayQueue`. Ticks at the frame rate while any app watches;
    /// each tick sends one frame: the newest sink buffer while the producer
    /// is live, else the still.
    private func ensureFrameTimer() {
        guard frameTimer == nil else {
            return
        }
        let timer = DispatchSource.makeTimerSource(flags: .strict, queue: relayQueue)
        timer.schedule(
            deadline: .now(),
            repeating: CameraFormat.program.frameDurationSeconds,
            leeway: .milliseconds(2)
        )
        timer.setEventHandler { [weak self] in
            self?.frameTick()
        }
        timer.resume()
        frameTimer = timer
    }

    private func stopFrameTimer() {
        frameTimer?.cancel()
        frameTimer = nil
        // Nobody watches: the next viewer starts from the next push.
        newest.reset()
    }

    private func frameTick() {
        guard relay.sourceClients.isStreaming else {
            return
        }
        let now = CMClockGetTime(CMClockGetHostTimeClock())
        let sampleBuffer: CMSampleBuffer
        switch relay.picture(now: now.seconds) {
        case .live:
            guard let pushed = newest.tick() else {
                return
            }
            guard let retimed = retimed(pushed, presentationTime: now) else {
                cameraLog.error("could not retime a sink buffer")
                return
            }
            sampleBuffer = retimed
        case .still(let still):
            // The producer went quiet: let its last buffer go now rather
            // than hold the surface until it pushes again or viewers leave.
            newest.reset()
            guard let rendered = stills.sampleBuffer(for: still, presentationTime: now, duration: frameDuration) else {
                cameraLog.error("could not render the \(String(describing: still), privacy: .public) still")
                return
            }
            sampleBuffer = rendered
        }
        sourceStreamSource.stream.send(
            sampleBuffer,
            discontinuity: [],
            hostTimeInNanoseconds: UInt64(now.seconds * Double(NSEC_PER_SEC))
        )
    }

    /// The same pixels stamped with this tick's time: a repeated frame must
    /// not carry the previous tick's time, or readers drop it as a duplicate.
    private func retimed(_ sampleBuffer: CMSampleBuffer, presentationTime: CMTime) -> CMSampleBuffer? {
        var timing = CMSampleTimingInfo(
            duration: frameDuration,
            presentationTimeStamp: presentationTime,
            decodeTimeStamp: .invalid
        )
        var copy: CMSampleBuffer?
        let status = CMSampleBufferCreateCopyWithNewTiming(
            allocator: kCFAllocatorDefault,
            sampleBuffer: sampleBuffer,
            sampleTimingEntryCount: 1,
            sampleTimingArray: &timing,
            sampleBufferOut: &copy
        )
        return status == noErr ? copy : nil
    }
}
