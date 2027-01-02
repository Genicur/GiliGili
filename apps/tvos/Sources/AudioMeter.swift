import Accelerate
import AVFoundation
import MediaToolbox
import Synchronization

final class AudioMeter {
    private let sample = Atomic<UInt32>(0)
    private let enabled = Atomic<Bool>(false)
    private var floatPCM = false

    func setEnabled(_ value: Bool) {
        enabled.store(value, ordering: .relaxed)
        if !value { sample.store(0, ordering: .relaxed) }
    }

    func read() -> Float {
        Float(bitPattern: sample.exchange(0, ordering: .relaxed))
    }

    private static func meter(_ tap: MTAudioProcessingTap) -> AudioMeter {
        Unmanaged<AudioMeter>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).takeUnretainedValue()
    }

    @MainActor
    func install(on item: AVPlayerItem) -> Bool {
        guard item.audioMix == nil,
              let track = item.tracks.compactMap({ $0.assetTrack }).first(where: { $0.mediaType == .audio })
        else { return false }
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: Unmanaged.passUnretained(self).toOpaque(),
            init: { _, info, storage in
                guard let info else { return }
                storage.pointee = Unmanaged<AudioMeter>.fromOpaque(info).retain().toOpaque()
            },
            finalize: { tap in
                Unmanaged<AudioMeter>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).release()
            },
            prepare: { tap, _, format in
                let pcm = format.pointee
                AudioMeter.meter(tap).floatPCM = pcm.mFormatID == kAudioFormatLinearPCM
                    && pcm.mFormatFlags & kAudioFormatFlagIsFloat != 0 && pcm.mBitsPerChannel == 32
            },
            unprepare: nil,
            process: { tap, frames, _, buffers, written, flags in
                guard MTAudioProcessingTapGetSourceAudio(tap, frames, buffers, flags, nil, written) == noErr else {
                    written.pointee = 0
                    return
                }
                let meter = AudioMeter.meter(tap)
                guard meter.floatPCM, meter.enabled.load(ordering: .relaxed) else { return }
                var energy: Float = 0
                var count = 0
                for buffer in UnsafeMutableAudioBufferListPointer(buffers) {
                    guard let data = buffer.mData else { continue }
                    let n = min(written.pointee * Int(buffer.mNumberChannels), Int(buffer.mDataByteSize) / 4)
                    guard n > 0 else { continue }
                    var sum: Float = 0
                    vDSP_svesq(data.assumingMemoryBound(to: Float.self), 1, &sum, vDSP_Length(n))
                    energy += sum
                    count += n
                }
                if count > 0 && energy.isFinite {
                    meter.sample.store(sqrt(energy / Float(count)).bitPattern, ordering: .relaxed)
                }
            }
        )
        var tap: MTAudioProcessingTap?
        guard MTAudioProcessingTapCreate(nil, &callbacks, kMTAudioProcessingTapCreationFlag_PostEffects, &tap) == noErr,
              let tap else { return false }
        let parameters = AVMutableAudioMixInputParameters(track: track)
        parameters.audioTapProcessor = tap
        let mix = AVMutableAudioMix()
        mix.inputParameters = [parameters]
        item.audioMix = mix
        return true
    }
}
