import Foundation
#if os(iOS)
import MediaPlayer
#endif

@MainActor
final class SystemPlayback {
    struct Snapshot {
        let title: String
        let durationMs: Int64
        let positionMs: Int64
        let playing: Bool
        let rate: Float
        let live: Bool
        let seekable: Bool
        let canGoBack: Bool
        let canAdvance: Bool
        let stepMs: Int64
    }

    #if os(iOS)
    private static weak var owner: SystemPlayback?
    private let command: (String, Any?) -> Void
    private var active = false
    private var targets: [(MPRemoteCommand, Any)] = []
    private var lastTitle: String?
    private var lastDuration: Int64 = -1
    private var lastPlaying: Bool?
    private var lastRate: Float = -1
    private var lastPosition: Int64 = 0
    private var lastUpdatedAt: TimeInterval = 0
    private var lastLive = false
    private var lastSeekable = false
    private var lastCanGoBack = false
    private var lastCanAdvance = false
    private var lastStepMs: Int64 = 0

    init(command: @escaping (String, Any?) -> Void) {
        self.command = command
    }

    func setActive(_ next: Bool) {
        if next == active { return }
        if next {
            if let existing = Self.owner, existing !== self {
                existing.deactivateControls()
            }
            Self.owner = self
            active = true
            registerCommands()
        } else {
            deactivateControls()
        }
    }

    private func registerCommands() {
        let center = MPRemoteCommandCenter.shared()
        func bind(_ cmd: MPRemoteCommand, _ handler: @escaping (MPRemoteCommandEvent) -> MPRemoteCommandHandlerStatus) {
            let token = cmd.addTarget(handler: handler)
            targets.append((cmd, token))
        }
        bind(center.playCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("play", nil)
            return .success
        }
        bind(center.pauseCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("pause", nil)
            return .success
        }
        bind(center.stopCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("stop", nil)
            return .success
        }
        bind(center.togglePlayPauseCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("toggle", nil)
            return .success
        }
        bind(center.changePlaybackPositionCommand) { [weak self] event in
            guard let self, let positionEvent = event as? MPChangePlaybackPositionCommandEvent else {
                return .commandFailed
            }
            let ms = Int64(max(0, positionEvent.positionTime * 1000).rounded())
            self.command("seek", ms)
            return .success
        }
        bind(center.changePlaybackRateCommand) { [weak self] event in
            guard let self, let rateEvent = event as? MPChangePlaybackRateCommandEvent else {
                return .commandFailed
            }
            self.command("rate", Double(rateEvent.playbackRate))
            return .success
        }
        bind(center.skipForwardCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("forward", nil)
            return .success
        }
        bind(center.skipBackwardCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("rewind", nil)
            return .success
        }
        bind(center.nextTrackCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("next", nil)
            return .success
        }
        bind(center.previousTrackCommand) { [weak self] _ in
            guard let self else { return .commandFailed }
            self.command("previous", nil)
            return .success
        }
    }

    private func deactivateControls() {
        active = false
        for (cmd, token) in targets {
            cmd.removeTarget(token)
            cmd.isEnabled = false
        }
        targets.removeAll()
        if Self.owner === self {
            Self.owner = nil
            let center = MPNowPlayingInfoCenter.default()
            center.nowPlayingInfo = nil
            center.playbackState = .stopped
        }
        lastTitle = nil
        lastDuration = -1
        lastPlaying = nil
        lastRate = -1
    }

    func update(_ snapshot: Snapshot, force: Bool = false) {
        guard active, Self.owner === self else { return }
        let center = MPRemoteCommandCenter.shared()
        let canSeek = !snapshot.live && snapshot.seekable
        center.playCommand.isEnabled = true
        center.pauseCommand.isEnabled = true
        center.stopCommand.isEnabled = true
        center.togglePlayPauseCommand.isEnabled = true
        center.changePlaybackPositionCommand.isEnabled = canSeek
        center.changePlaybackRateCommand.isEnabled = !snapshot.live
        center.changePlaybackRateCommand.supportedPlaybackRates = [0.5, 0.75, 1.0, 1.25, 1.5, 2.0]
        center.skipForwardCommand.isEnabled = canSeek
        center.skipBackwardCommand.isEnabled = canSeek
        let interval = NSNumber(value: max(1.0, Double(snapshot.stepMs) / 1000.0))
        center.skipForwardCommand.preferredIntervals = [interval]
        center.skipBackwardCommand.preferredIntervals = [interval]
        center.nextTrackCommand.isEnabled = snapshot.canAdvance
        center.previousTrackCommand.isEnabled = snapshot.canGoBack

        let now = ProcessInfo.processInfo.systemUptime
        let effectiveRate: Float = snapshot.playing ? snapshot.rate : 0
        let expectedPos = lastPosition + (lastPlaying == true ? Int64((now - lastUpdatedAt) * Double(lastRate) * 1000) : 0)
        let changed = force
            || lastTitle != snapshot.title
            || lastDuration != snapshot.durationMs
            || lastPlaying != snapshot.playing
            || lastRate != effectiveRate
            || lastLive != snapshot.live
            || lastSeekable != snapshot.seekable
            || lastCanGoBack != snapshot.canGoBack
            || lastCanAdvance != snapshot.canAdvance
            || lastStepMs != snapshot.stepMs
            || abs(expectedPos - snapshot.positionMs) > 1000
        guard changed else { return }

        lastTitle = snapshot.title
        lastDuration = snapshot.durationMs
        lastPlaying = snapshot.playing
        lastRate = effectiveRate
        lastPosition = snapshot.positionMs
        lastUpdatedAt = now
        lastLive = snapshot.live
        lastSeekable = snapshot.seekable
        lastCanGoBack = snapshot.canGoBack
        lastCanAdvance = snapshot.canAdvance
        lastStepMs = snapshot.stepMs

        var info: [String: Any] = [
            MPMediaItemPropertyTitle: snapshot.title.isEmpty ? "GiliGili" : snapshot.title,
            MPNowPlayingInfoPropertyIsLiveStream: snapshot.live,
            MPNowPlayingInfoPropertyPlaybackRate: Double(effectiveRate),
            MPNowPlayingInfoPropertyDefaultPlaybackRate: Double(snapshot.rate)
        ]
        if !snapshot.live {
            if snapshot.durationMs > 0 {
                info[MPMediaItemPropertyPlaybackDuration] = Double(snapshot.durationMs) / 1000.0
            }
            info[MPNowPlayingInfoPropertyElapsedPlaybackTime] = Double(max(0, snapshot.positionMs)) / 1000.0
        }
        let nowPlaying = MPNowPlayingInfoCenter.default()
        nowPlaying.nowPlayingInfo = info
        nowPlaying.playbackState = snapshot.playing ? .playing : .paused
    }

    func release() {
        deactivateControls()
    }
    #else
    init(command: @escaping (String, Any?) -> Void) { _ = command }
    func setActive(_ next: Bool) { _ = next }
    func update(_ snapshot: Snapshot, force: Bool = false) { _ = (snapshot, force) }
    func release() {}
    #endif
}
