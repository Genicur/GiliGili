import Foundation

@main
struct MediaTests {
    @MainActor
    static func main() async throws {
        testAudioHandoff()
        testIdleTimer()
        testSystemPlayback()
        testDisplayMatch()
        let source = try GiliGiliVideoSource([
            "id": 2, "positionMs": 1234, "muted": true, "speed": 1.5,
            "video": ["https://video.bilivideo.com/a", "https://another.bilivideo.com/a"],
            "audio": ["https://audio.bilivideo.com/b", "https://another.bilivideo.com/b"]
        ])
        precondition(source.position == 1234 && source.muted && source.speed == 1.5)
        precondition(source.systemMedia && source.title == "GiliGili" && !source.hasPrevious && !source.hasNext && !source.seekTrackKeys)
        let labeled = try GiliGiliVideoSource([
            "id": 2, "positionMs": 1234, "muted": true, "speed": 1.5,
            "title": "  测试标题\u{0007}  ", "systemMedia": true,
            "hasPrevious": true, "hasNext": true, "seekTrackKeys": true,
            "video": ["https://video.bilivideo.com/a", "https://another.bilivideo.com/a"],
            "audio": ["https://audio.bilivideo.com/b", "https://another.bilivideo.com/b"]
        ])
        precondition(source.sameMedia(labeled) && labeled.title == "测试标题" && labeled.hasPrevious && labeled.hasNext && labeled.seekTrackKeys)
        let privateSource = try GiliGiliVideoSource([
            "id": 2, "title": "不应显示", "systemMedia": false,
            "video": ["https://video.bilivideo.com/a", "https://another.bilivideo.com/a"],
            "audio": ["https://audio.bilivideo.com/b", "https://another.bilivideo.com/b"]
        ])
        precondition(source.sameMedia(privateSource) && !privateSource.systemMedia && privateSource.title == "GiliGili")
        precondition(source.indexable && source.acceptsDuration(0.1) && !source.acceptsDuration(.nan))
        let params: [String: Any] = ["id": 5, "expectedMs": 294000,
                                     "video": ["https://media.invalid/a"], "audio": ["https://media.invalid/b"]]
        let ordinary = try GiliGiliVideoSource(params)
        precondition(ordinary.buffer == nil && ordinary.adjustedVolume(0.5) == 0.5)
        var tuned = params
        tuned["buffer"] = ["mib": 64, "seconds": 30]
        tuned["volumeGainDb"] = -6
        let balanced = try GiliGiliVideoSource(tuned)
        precondition(!ordinary.sameMedia(balanced) && balanced.buffer?["seconds"] == 30)
        precondition(abs(balanced.adjustedVolume(0.5) - 0.25059) < 0.001)
        tuned["buffer"] = ["mib": 512, "seconds": 0]
        tuned["volumeGainDb"] = 6
        let limited = try GiliGiliVideoSource(tuned)
        precondition(limited.buffer == nil && limited.adjustedVolume(1) == 1 && limited.adjustedVolume(0) == 0)
        precondition(!ordinary.acceptsDuration(80) && ordinary.acceptsDuration(293.9))
        for change: [String: Any] in [["preview": true], ["limitMs": 5000]] {
            let preview = try GiliGiliVideoSource(params.merging(change) { _, next in next })
            precondition(!ordinary.sameMedia(preview) && !preview.indexable && preview.acceptsDuration(5))
        }
        precondition(source.alternative(to: 0, failed: .video, excluding: [0]) == 2)
        precondition(source.alternative(to: 0, failed: .audio, excluding: [0]) == 1)
        precondition(source.alternative(to: 0, failed: nil, excluding: [0]) == 3)
        precondition(source.alternative(to: 2, failed: .audio, excluding: [0, 1, 2]) == 3)
        precondition(source.alternative(to: 3, failed: nil, excluding: [0, 1, 2, 3]) == nil)
        let hls: [String: Any] = ["id": 3, "live": true, "video": ["https://media.invalid/stream.m3u8"]]
        let stream = try GiliGiliVideoSource(hls)
        precondition(stream.hls && stream.live)
        for invalid in [["video": ["https://media.invalid/stream.flv"]] as [String: Any],
                        ["positionMs": 100], ["limitMs": 2000], ["speed": 2], ["audio": ["https://media.invalid/a"]]] {
            precondition((try? GiliGiliVideoSource(hls.merging(invalid) { _, v in v })) == nil)
        }
        let origins = Set(source.video.compactMap(MediaOrigin.init))
        func accepted(_ value: String, redirect: Bool = true) -> Bool {
            guard let url = URL(string: value), let origin = MediaOrigin(url) else { return false }
            return origin.reachable(from: origins, redirect: redirect)
        }
        precondition(accepted("https://video.bilivideo.com/a"))
        precondition(accepted("https://cdn.bilivideo.cn/b"))
        precondition(accepted("https://edge.nexitech.cn/video"))
        precondition(accepted("https://edge.huatongcloud.com/video"))
        precondition(!accepted("https://edge.nexitech.cn/video", redirect: false))
        for value in ["http://video.bilivideo.com/a", "https://user@video.bilivideo.com/",
                      "https://edge.nexitech.cn:8080/", "https://edge.nexitech.cn.evil.invalid/abc",
                      "https://notbilivideo.cn/a", "https://127.0.0.1/a", "file:///video"] {
            precondition(!accepted(value))
        }
        try testPlaylist(origins: origins)
        try testIndexes()
        let relay = GiliGiliMediaRelay(source: source)
        let base = try await relay.start()
        let url = relay.localURL(base: base, track: "video", index: 0)
        // Both requests must be refused entirely inside the loopback relay.
        var range = URLRequest(url: url)
        range.setValue("bytes=0-3,6-7", forHTTPHeaderField: "Range")
        try await expect(range, status: 416)
        try await expect(URLRequest(url: base.appendingPathComponent("video/0.mp4")), status: 404)
        relay.stop()
        relay.stop()
        var startAfterStopFailed = false
        do {
            _ = try await relay.start()
        } catch GiliGiliMediaFailure.network {
            startAfterStopFailed = true
        }
        precondition(startAfterStopFailed)
        print("Media policy, split tracks, indexes, durations, ranges and unregistered routes passed")
    }

    private static func testPlaylist(origins: Set<MediaOrigin>) throws {
        let original = URL(string: "https://video.bilivideo.com/media/stream.m3u8")!
        let base = URL(string: "http://127.0.0.1:12345/")!
        var window = PlaylistWindow(capability: "test")
        let input = "#EXTM3U\r\n#EXT-X-MAP:URI=\"init.mp4\"\r\n#EXTINF:4,\r\nseg.m4s?a=1%2F2\r\n"
        func render(_ text: String) throws -> String {
            let bytes = try window.rewrite(Data(text.utf8), original: original, base: base, origins: origins)
            return String(decoding: bytes, as: UTF8.self)
        }
        let first = try render(input)
        let second = try render(input)
        precondition(first == second && window.count == 2)
        precondition(first.contains("#EXT-X-MAP:URI=\"http://127.0.0.1:12345/test/resource/1.mp4\""))
        precondition(first.contains("#EXTINF:4,\nhttp://127.0.0.1:12345/test/resource/2.m4s"))
        precondition(!first.contains("bilivideo.com") && !first.contains("a=1%2F2"))
        precondition(window.resource("/test/resource/2.m4s")?.url.query == "a=1%2F2")
        for link in ["http://video.bilivideo.com/a", "https://untrusted.invalid/x",
                     "https://edge.nexitech.cn/x", "https://user@video.bilivideo.com/x", "file:///var/a"] {
            precondition((try? render("#EXTM3U\n\(link)\n")) == nil)
            precondition((try? render("#EXTM3U\n#EXT-X-MAP:URI=\"\(link)\"\n")) == nil)
        }
        precondition((try? render("<html>")) == nil)
        for i in 0..<6000 {
            _ = try render("#EXTM3U\n#EXT-X-MAP:URI=\"init.mp4\"\nseg-\(i).ts\n")
        }
        precondition(window.count <= 2048 && window.bytes < 4 * 1024 * 1024)
        precondition(window.resource("/test/resource/2.m4s") == nil)
        precondition(window.resource("/test/resource/1.mp4") != nil)
    }

    private static func testIndexes() throws {
        func number(_ value: UInt64, _ width: Int = 4) -> Data {
            Data((0..<width).reversed().map { UInt8(truncatingIfNeeded: value >> ($0 * 8)) })
        }
        func box(_ name: String, _ data: Data) -> Data {
            number(UInt64(8+data.count)) + Data(name.utf8) + data
        }
        let initData = box("ftyp",Data("iso6".utf8)) + box("moov", Data("mvex".utf8))
        func sample(version: UInt64 = 0, scale: UInt64 = 1000, offset: UInt64 = 8,
                    size: UInt64 = 240, tick: UInt64 = 1505) -> Data {
            let width = version == 0 ? 4 : 8
            var body = number(version, 1) + number(0, 3) + number(1) + number(scale)
            body.append(number(0,width))
            body.append(number(offset,width))
            body.append(number(2))
            body.append(number(size) + number(tick) + number(0x90000000))
            body.append(number(80) + number(250) + number(0x90000000))
            return initData + box("sidx",body)
        }
        let prefix = sample()
        let video = try IndexedTrack(prefix: prefix, length: 500)
        let audio = try IndexedTrack(prefix: sample(version:1), length: 500)
        precondition(video.fragments.count == 2 && video.initialization == initData)
        precondition(video.fragments.first?.offset == Int64(prefix.count) + 8)
        precondition(video.fragments.last?.offset == Int64(prefix.count) + 8 + 240)
        precondition(audio.fragments.first?.offset == Int64(prefix.count) + 16)
        precondition(video.seconds == 1.755 && video.target == 2)
        let index = try IndexedVideo(video:video,videoIndex:2,audio:audio,audioIndex:1)
        let playlist = String(decoding:index.files["video.m3u8"]!,as:UTF8.self)
        precondition(playlist.contains("#EXTINF:1.505000,") && playlist.contains("#EXT-X-BYTERANGE:240@88"))
        precondition(playlist.hasSuffix("#EXT-X-ENDLIST\n") && playlist.contains("../video/2.mp4"))
        precondition(index.files.count == 5 && index.files["audio-init.mp4"] == initData)
        let sound = String(decoding: index.files["audio.m3u8"]!, as: UTF8.self)
        let master = String(decoding: index.files["master.m3u8"]!, as: UTF8.self)
        precondition(!master.contains("://") && master.contains("audio.m3u8") && master.contains("video.m3u8"))
        precondition(sound.contains("#EXT-X-TARGETDURATION:2") && sound.contains("audio-init.mp4"))
        precondition(sound.contains("#EXT-X-BYTERANGE:240@96") && sound.contains("../audio/1.m4a"))
        precondition((try? IndexedVideo(video: video, videoIndex: -1, audio: audio, audioIndex: 0)) == nil)
        precondition((try? IndexedTrack(prefix: prefix, length: .max)) == nil)
        precondition((try? IndexedTrack(prefix: Data(repeating: 0, count: 65537), length: 70000)) == nil)
        precondition((try? video.playlist(name: "audio", media: "bad\nname", target: 2)) == nil)
        precondition((try? video.playlist(name: "unknown", media: "local", target: 2)) == nil)
        precondition(FileBounds("bytes 1-40/41")?.matches("bytes=1-61")==true)
        precondition(FileBounds("bytes 1-40/41")?.matches("bytes=0-40")==false)
        precondition(FileBounds("bytes 1-40/41")?.matches("bytes=1-29")==false)
        precondition(FileBounds("bytes 1-40/41")?.matches("bytes=1-")==true)
        for v in ["bytes -1-2/4","bytes 0-3/3","bytes 3-0/4","bytes 0-4/*"] {
            precondition(FileBounds(v) == nil)
        }
        for bad in [sample(version:2),sample(scale:0),sample(version:1,offset:.max),
                    sample(size:0x80000080),sample(size:999),sample(tick:0),Data()] {
            precondition((try? IndexedTrack(prefix:bad,length:500))==nil)
        }
        for count in 0..<prefix.count {
            precondition((try? IndexedTrack(prefix:Data(prefix.prefix(count)),length:500))==nil)
        }
        let uneven = try IndexedTrack(prefix:sample(tick:3500),length:500)
        precondition((try? IndexedVideo(video:video,videoIndex:0,audio:uneven,audioIndex:0))==nil)
    }

    @MainActor
    private static func testAudioHandoff() {
        let a = NSObject()
        let b = NSObject()
        var changes: [PlaybackAudio.Mode?] = []
        var completions: [PlaybackAudio.Completed] = []
        let session = PlaybackAudio { _, mode, done in
            changes.append(mode)
            completions.append(done)
        }
        var results: [Bool] = []
        func request(_ owner: NSObject, muted: Bool) -> Bool {
            session.activate(owner, mixing: muted) { results.append($0) }
        }
        // A pending activation must not undo a user pause.
        precondition(!request(a, muted: true))
        session.deactivate(a)
        completions.removeFirst()(true)
        precondition(changes == [.ambient, nil] && results.isEmpty)
        // While releasing, transfer ownership and change mute twice.
        precondition(!request(a, muted: false))
        precondition(!request(b, muted: true))
        precondition(!request(b, muted: false))
        session.deactivate(a)
        precondition(completions.count == 1)
        completions.removeFirst()(true)
        precondition(changes == [.ambient, nil, .movie])
        completions.removeFirst()(true)
        precondition(request(b, muted: false) && results == [true] && completions.isEmpty)
        precondition(session.isActive(for: b) && !session.isActive(for: a))
        // Switching category while active keeps the session active for the current owner.
        precondition(!request(b, muted: true))
        precondition(session.isActive(for: b))
        // Superseded errors stay local, current errors are actionable once.
        precondition(!request(b, muted: false))
        completions.removeFirst()(false)
        precondition(changes.last == .movie && results == [true])
        completions.removeFirst()(false)
        precondition(results == [true, false] && completions.isEmpty)
        precondition(!session.isActive(for: b))
        precondition(!request(b, muted: false))
        completions.removeFirst()(true)
        precondition(results == [true, false, true])

        var sameModeChanges: [PlaybackAudio.Mode?] = []
        var sameModeCompletions: [PlaybackAudio.Completed] = []
        let handoff = PlaybackAudio { _, mode, done in
            sameModeChanges.append(mode)
            sameModeCompletions.append(done)
        }
        var ownerAResults: [Bool] = []
        var ownerBResults: [Bool] = []
        precondition(!handoff.activate(a, mixing: false) { ownerAResults.append($0) })
        precondition(!handoff.activate(b, mixing: false) { ownerBResults.append($0) })
        precondition(sameModeCompletions.count == 1)
        sameModeCompletions.removeFirst()(false)
        precondition(ownerAResults.isEmpty && ownerBResults.isEmpty)
        precondition(sameModeChanges == [.movie, .movie] && sameModeCompletions.count == 1)
        sameModeCompletions.removeFirst()(true)
        precondition(ownerBResults == [true] && handoff.isActive(for: b) && !handoff.isActive(for: a))
        precondition(handoff.activate(a, mixing: false) { ownerAResults.append($0) })
        precondition(handoff.isActive(for: a) && !handoff.isActive(for: b))
        handoff.deactivate(a)
        sameModeCompletions.removeFirst()(true)
        precondition(sameModeChanges == [.movie, .movie, nil])

        var releasedChanges: [PlaybackAudio.Mode?] = []
        var releasedCompletions: [PlaybackAudio.Completed] = []
        let transient = PlaybackAudio { _, mode, done in
            releasedChanges.append(mode)
            releasedCompletions.append(done)
        }
        var transientResults: [Bool] = []
        do {
            let temp = NSObject()
            precondition(!transient.activate(temp, mixing: false) { transientResults.append($0) })
        }
        releasedCompletions.removeFirst()(true)
        precondition(transientResults.isEmpty && releasedChanges == [.movie, nil])
        releasedCompletions.removeFirst()(true)
        precondition(releasedCompletions.isEmpty)

        // CoreAudio HAL POSIX 35 and AudioQueue startup errors classify as audio_output.
        let posix35 = NSError(domain: NSPOSIXErrorDomain, code: 35, userInfo: nil)
        let wrappedPosix35 = NSError(domain: "AVFoundationErrorDomain", code: -11800,
                                     userInfo: [NSUnderlyingErrorKey: posix35])
        let wrappedOsStatus35 = NSError(domain: "AVFoundationErrorDomain", code: -11800,
                                        userInfo: [NSUnderlyingErrorKey: NSError(domain: NSOSStatusErrorDomain, code: 35, userInfo: nil)])
        let audioQueueErr = NSError(domain: "AVFoundationErrorDomain", code: -11800,
                                    userInfo: [NSUnderlyingErrorKey: NSError(domain: NSOSStatusErrorDomain, code: -66681, userInfo: nil)])
        let urlErr = NSError(domain: NSURLErrorDomain, code: -1200,
                             userInfo: [NSUnderlyingErrorKey: posix35])
        let otherErr = NSError(domain: "AVFoundationErrorDomain", code: -11800, userInfo: nil)
        precondition(PlaybackAudio.isAudioOutputError(posix35))
        precondition(PlaybackAudio.isAudioOutputError(wrappedPosix35))
        precondition(PlaybackAudio.isAudioOutputError(wrappedOsStatus35))
        precondition(PlaybackAudio.isAudioOutputError(audioQueueErr))
        precondition(!PlaybackAudio.isAudioOutputError(urlErr))
        precondition(!PlaybackAudio.isAudioOutputError(otherErr))
        precondition(!PlaybackAudio.isAudioOutputError(nil))
    }

    @MainActor
    private static func testIdleTimer() {
        var states: [Bool] = []
        let timer = PlaybackIdleTimer { states.append($0) }
        let a = NSObject()
        let b = NSObject()
        precondition(!timer.isDisabled && states.isEmpty)
        timer.setAwake(a, active: true)
        precondition(timer.isDisabled && states == [true])
        timer.setAwake(a, active: true)
        precondition(states == [true])
        timer.setAwake(b, active: true)
        precondition(timer.isDisabled && states == [true])
        timer.setAwake(a, active: false)
        precondition(timer.isDisabled && states == [true])
        timer.setAwake(b, active: false)
        precondition(!timer.isDisabled && states == [true, false])
        do {
            let temp = NSObject()
            timer.setAwake(temp, active: true)
            precondition(timer.isDisabled && states == [true, false, true])
        }
        timer.prune()
        precondition(!timer.isDisabled && states == [true, false, true, false])
    }

    @MainActor
    private static func testSystemPlayback() {
        precondition(SystemPlaybackPolicy.sanitizeTitle("  Hello\nWorld  ", systemMedia: true) == "HelloWorld")
        precondition(SystemPlaybackPolicy.sanitizeTitle("   ", systemMedia: true) == "GiliGili")
        precondition(SystemPlaybackPolicy.sanitizeTitle("Secret", systemMedia: false) == "GiliGili")
        precondition(SystemPlaybackPolicy.sanitizeTitle(String(repeating: "a", count: 2500), systemMedia: true).count == 2048)

        let base = SystemPlaybackPolicy.Snapshot(
            title: "番剧 第1话",
            durationMs: 120_000,
            positionMs: 15_000,
            speed: 1.25,
            playing: true,
            buffering: false,
            ended: false,
            failed: false,
            live: false,
            seekable: true,
            hasPrevious: false,
            hasNext: true,
            seekTrackKeys: false,
            systemMedia: true,
            stepMs: 15_000,
            foreground: true,
            attached: true,
            hasSession: true
        )
        let playing = SystemPlaybackPolicy.evaluate(base)
        precondition(playing.active && playing.title == "番剧 第1话" && playing.state == .playing)
        precondition(playing.durationSeconds == 120 && playing.elapsedSeconds == 15)
        precondition(playing.playbackRate == 1.25 && playing.defaultRate == 1.25 && !playing.isLive)
        precondition(playing.commands.play && playing.commands.pause && playing.commands.toggle && playing.commands.stop)
        precondition(playing.commands.changePosition && playing.commands.changeRate)
        precondition(playing.commands.skipForward && playing.commands.skipBackward && playing.commands.skipIntervalSeconds == 15)
        precondition(playing.commands.seekForward && playing.commands.seekBackward)
        precondition(playing.commands.nextTrack && !playing.commands.previousTrack)

        precondition(SystemPlaybackPolicy.route(.play, snapshot: base) == .command(name: "play", value: nil, externalSeek: false))
        precondition(SystemPlaybackPolicy.route(.pause, snapshot: base) == .command(name: "pause", value: nil, externalSeek: false))
        precondition(SystemPlaybackPolicy.route(.toggle, snapshot: base) == .command(name: "toggle", value: nil, externalSeek: false))
        precondition(SystemPlaybackPolicy.route(.stop, snapshot: base) == .command(name: "stop", value: nil, externalSeek: false))
        precondition(SystemPlaybackPolicy.route(.changePosition(seconds: 42.5), snapshot: base) == .command(name: "seek", value: 42_500, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.changeRate(1.5), snapshot: base) == .command(name: "rate", value: 1.5, externalSeek: false))
        precondition(SystemPlaybackPolicy.route(.changeRate(8.0), snapshot: base) == nil)
        precondition(SystemPlaybackPolicy.route(.skipForward(seconds: 20), snapshot: base) == .command(name: "seek", value: 35_000, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.skipBackward(seconds: 20), snapshot: base) == .command(name: "seek", value: 0, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.skipForward(seconds: nil), snapshot: base) == .command(name: "forward", value: nil, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.seekForward, snapshot: base) == .command(name: "forward", value: nil, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.seekBackward, snapshot: base) == .command(name: "rewind", value: nil, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.nextTrack, snapshot: base) == .skip(direction: "next"))
        precondition(SystemPlaybackPolicy.route(.previousTrack, snapshot: base) == nil)

        let seekTracks = SystemPlaybackPolicy.Snapshot(
            title: base.title, durationMs: base.durationMs, positionMs: base.positionMs,
            speed: 1, playing: true, buffering: false, ended: false, failed: false,
            live: false, seekable: true, hasPrevious: false, hasNext: false,
            seekTrackKeys: true, systemMedia: true, stepMs: 10_000,
            foreground: true, attached: true, hasSession: true
        )
        let seekPres = SystemPlaybackPolicy.evaluate(seekTracks)
        precondition(seekPres.commands.nextTrack && seekPres.commands.previousTrack)
        precondition(SystemPlaybackPolicy.route(.nextTrack, snapshot: seekTracks) == .command(name: "forward", value: nil, externalSeek: true))
        precondition(SystemPlaybackPolicy.route(.previousTrack, snapshot: seekTracks) == .command(name: "rewind", value: nil, externalSeek: true))

        let live = SystemPlaybackPolicy.Snapshot(
            title: "直播间", durationMs: 0, positionMs: 0,
            speed: 1, playing: false, buffering: false, ended: false, failed: false,
            live: true, seekable: false, hasPrevious: true, hasNext: true,
            seekTrackKeys: true, systemMedia: true, stepMs: 10_000,
            foreground: true, attached: true, hasSession: true
        )
        let livePres = SystemPlaybackPolicy.evaluate(live)
        precondition(livePres.active && livePres.isLive && livePres.durationSeconds == nil && livePres.state == .paused && livePres.playbackRate == 0)
        precondition(livePres.commands.play && livePres.commands.toggle && livePres.commands.stop)
        precondition(!livePres.commands.changePosition && !livePres.commands.changeRate && !livePres.commands.skipForward && !livePres.commands.nextTrack && !livePres.commands.previousTrack)
        precondition(SystemPlaybackPolicy.route(.changePosition(seconds: 5), snapshot: live) == nil)
        precondition(SystemPlaybackPolicy.route(.changeRate(2), snapshot: live) == nil)
        precondition(SystemPlaybackPolicy.route(.nextTrack, snapshot: live) == nil)
        precondition(SystemPlaybackPolicy.route(.play, snapshot: live) == .command(name: "play", value: nil, externalSeek: false))

        let backgrounded = SystemPlaybackPolicy.Snapshot(
            title: base.title, durationMs: base.durationMs, positionMs: base.positionMs,
            speed: 1, playing: true, buffering: false, ended: false, failed: false,
            live: false, seekable: true, hasPrevious: true, hasNext: true,
            seekTrackKeys: false, systemMedia: true, stepMs: 10_000,
            foreground: false, attached: true, hasSession: true
        )
        precondition(!SystemPlaybackPolicy.evaluate(backgrounded).active)
        precondition(SystemPlaybackPolicy.route(.play, snapshot: backgrounded) == nil)

        let disabled = SystemPlaybackPolicy.Snapshot(
            title: base.title, durationMs: base.durationMs, positionMs: base.positionMs,
            speed: 1, playing: true, buffering: false, ended: false, failed: false,
            live: false, seekable: true, hasPrevious: true, hasNext: true,
            seekTrackKeys: false, systemMedia: false, stepMs: 10_000,
            foreground: true, attached: true, hasSession: true
        )
        precondition(!SystemPlaybackPolicy.evaluate(disabled).active)
        precondition(SystemPlaybackPolicy.route(.toggle, snapshot: disabled) == nil)

        let nextSmallDrift = SystemPlaybackPolicy.evaluate(SystemPlaybackPolicy.Snapshot(
            title: base.title, durationMs: base.durationMs, positionMs: 16_400,
            speed: 1.25, playing: true, buffering: false, ended: false, failed: false,
            live: false, seekable: true, hasPrevious: false, hasNext: true,
            seekTrackKeys: false, systemMedia: true, stepMs: 15_000,
            foreground: true, attached: true, hasSession: true
        ))
        precondition(!SystemPlaybackPolicy.shouldPublish(previous: playing, previousTimestamp: 10.0, next: nextSmallDrift, now: 11.0, force: false))
        precondition(SystemPlaybackPolicy.shouldPublish(previous: playing, previousTimestamp: 10.0, next: nextSmallDrift, now: 11.0, force: true))
        let nextBigDrift = SystemPlaybackPolicy.evaluate(SystemPlaybackPolicy.Snapshot(
            title: base.title, durationMs: base.durationMs, positionMs: 25_000,
            speed: 1.25, playing: true, buffering: false, ended: false, failed: false,
            live: false, seekable: true, hasPrevious: false, hasNext: true,
            seekTrackKeys: false, systemMedia: true, stepMs: 15_000,
            foreground: true, attached: true, hasSession: true
        ))
        precondition(SystemPlaybackPolicy.shouldPublish(previous: playing, previousTimestamp: 10.0, next: nextBigDrift, now: 11.0, force: false))

        var dedup = SystemPlaybackPolicy.PlayPauseDeduplicator()
        precondition(dedup.acceptHardware(now: 1.0))
        precondition(!dedup.acceptRemote(now: 1.1))
        precondition(dedup.acceptRemote(now: 1.4))
        precondition(!dedup.acceptHardware(now: 1.5))
        precondition(dedup.acceptHardware(now: 2.0))
        precondition(dedup.acceptHardware(now: 2.05))
        precondition(!dedup.acceptRemote(now: 2.1))
        precondition(dedup.acceptRemote(now: 3.0))
        precondition(dedup.acceptRemote(now: 3.05))

        var published: [SystemPlaybackPolicy.Presentation] = []
        var actions: [SystemPlaybackPolicy.DispatchAction] = []
        let coordinator = SystemPlaybackCoordinator { published.append($0) }
        let ownerA = NSObject()
        let ownerB = NSObject()
        precondition(coordinator.acceptHardwarePlayPause(now: 10.0))
        coordinator.update(owner: ownerA, snapshot: base, force: false, now: 10.0) { actions.append($0) }
        precondition(coordinator.isActive && published.count == 1 && published.last?.active == true)
        precondition(coordinator.acceptHardwarePlayPause(now: 11.0))
        precondition(coordinator.handleRemote(.toggle, now: 11.05))
        precondition(actions.isEmpty)
        precondition(coordinator.handleRemote(.nextTrack, now: 11.1))
        precondition(actions == [.skip(direction: "next")])
        coordinator.update(owner: ownerB, snapshot: live, force: false, now: 12.0) { actions.append($0) }
        coordinator.deactivate(owner: ownerA)
        precondition(coordinator.isActive && published.last?.isLive == true)
        coordinator.deactivate(owner: ownerB)
        precondition(!coordinator.isActive && published.last == .inactive)
    }

    @MainActor
    private static func testDisplayMatch() {
        precondition(DisplayContentSpec.validRefreshRate(23.976) > 23.97 && DisplayContentSpec.validRefreshRate(23.976) < 23.98)
        precondition(DisplayContentSpec.validRefreshRate(24) == 24)
        precondition(DisplayContentSpec.validRefreshRate(59.94) > 59.93 && DisplayContentSpec.validRefreshRate(59.94) < 59.95)
        precondition(DisplayContentSpec.validRefreshRate(120) == 120)
        precondition(DisplayContentSpec.validRefreshRate(0) == 0)
        precondition(DisplayContentSpec.validRefreshRate(-24) == 0)
        precondition(DisplayContentSpec.validRefreshRate(5) == 0)
        precondition(DisplayContentSpec.validRefreshRate(300) == 0)
        precondition(DisplayContentSpec.validRefreshRate(.nan) == 0)
        precondition(DisplayContentSpec.validRefreshRate(.infinity) == 0)
        precondition(DisplayContentSpec.validRefreshRate(nil) == 0)

        precondition(DisplayContentSpec.parse(facts: [:]) == nil)
        precondition(DisplayContentSpec.parse(facts: ["sourceFps": true, "range": "unknown"]) == nil)

        let hdr = DisplayContentSpec.parse(facts: [
            "sourceFps": 23.976, "range": "pq", "size": [3840, 2160]
        ])
        precondition(hdr?.dynamicRange == .pq && hdr?.width == 3840 && hdr?.height == 2160)
        precondition(abs((hdr?.refreshRate ?? 0) - 23.976) < 0.001)

        let hlgOnly = DisplayContentSpec.parse(facts: ["range": "hlg"])
        precondition(hlgOnly == DisplayContentSpec(refreshRate: 0, dynamicRange: .hlg, width: 0, height: 0))

        let dv = DisplayContentSpec.parse(facts: ["sourceFps": 60, "range": "dv"])
        precondition(dv == DisplayContentSpec(refreshRate: 60, dynamicRange: .dolbyVision, width: 0, height: 0))

        let sdr = DisplayContentSpec.parse(facts: ["sourceFps": 30, "range": "sdr", "size": [1920, 1080]])
        precondition(sdr == DisplayContentSpec(refreshRate: 30, dynamicRange: .sdr, width: 1920, height: 1080))

        var applied: [(String, DisplayContentSpec?)] = []
        let coordinator = DisplayMatchCoordinator<String, DisplayContentSpec> { window, spec in
            applied.append((window, spec))
        }
        let ownerA = NSObject()
        let ownerB = NSObject()

        coordinator.apply(owner: ownerA, window: "w1", payload: hdr!)
        precondition(applied.count == 1 && applied.last?.0 == "w1" && applied.last?.1 == hdr)

        coordinator.apply(owner: ownerA, window: "w1", payload: hdr!)
        precondition(applied.count == 1)

        coordinator.apply(owner: ownerA, window: "w1", payload: sdr!)
        precondition(applied.count == 2 && applied.last?.1 == sdr)

        coordinator.apply(owner: ownerA, window: "w2", payload: sdr!)
        precondition(applied.count == 4 && applied[2].0 == "w1" && applied[2].1 == nil && applied[3].0 == "w2" && applied[3].1 == sdr)

        coordinator.apply(owner: ownerB, window: "w2", payload: dv!)
        precondition(applied.count == 5 && applied.last?.1 == dv)

        coordinator.clear(owner: ownerA)
        precondition(applied.count == 5 && coordinator.activePayload(for: "w2") == dv)

        coordinator.clear(owner: ownerB)
        precondition(applied.count == 6 && applied.last?.0 == "w2" && applied.last?.1 == nil)
        precondition(coordinator.activePayload(for: "w2") == nil)

        do {
            let ephemeral = NSObject()
            coordinator.apply(owner: ephemeral, window: "w3", payload: hlgOnly!)
            precondition(coordinator.activePayload(for: "w3") == hlgOnly)
        }
        precondition(coordinator.activePayload(for: "w3") == nil && applied.last?.0 == "w3" && applied.last?.1 == nil)
    }

    private static func expect(_ request: URLRequest, status: Int) async throws {
        let session = URLSession(configuration: .ephemeral)
        defer { session.invalidateAndCancel() }
        let (data, response) = try await session.data(for: request)
        precondition((response as? HTTPURLResponse)?.statusCode == status && data.isEmpty)
    }
}
