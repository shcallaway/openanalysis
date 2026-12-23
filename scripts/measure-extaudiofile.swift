// Reads audio files through CoreAudio's ExtAudioFile, the way Mixxx's macOS decoder does, and
// prints where the first click lands (first frame above 0.1 in amplitude), the file length in
// frames and the converter's prime info. Usage:
//   swiftc -O scripts/measure-extaudiofile.swift -o /tmp/ea && /tmp/ea vectors/click-*.mp3 vectors/click-*.m4a
import AudioToolbox
import Foundation

for path in CommandLine.arguments.dropFirst() {
    var ref: ExtAudioFileRef?
    let url = URL(fileURLWithPath: path) as CFURL
    guard ExtAudioFileOpenURL(url, &ref) == noErr, let f = ref else {
        print(path, "open failed")
        continue
    }
    var fmt = AudioStreamBasicDescription()
    var sz = UInt32(MemoryLayout<AudioStreamBasicDescription>.size)
    ExtAudioFileGetProperty(f, kExtAudioFileProperty_FileDataFormat, &sz, &fmt)
    var len: Int64 = 0
    var lsz = UInt32(8)
    ExtAudioFileGetProperty(f, kExtAudioFileProperty_FileLengthFrames, &lsz, &len)
    let ch = Int(fmt.mChannelsPerFrame)
    var client = AudioStreamBasicDescription(
        mSampleRate: fmt.mSampleRate, mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked,
        mBytesPerPacket: UInt32(4 * ch), mFramesPerPacket: 1, mBytesPerFrame: UInt32(4 * ch),
        mChannelsPerFrame: UInt32(ch), mBitsPerChannel: 32, mReserved: 0)
    ExtAudioFileSetProperty(
        f, kExtAudioFileProperty_ClientDataFormat,
        UInt32(MemoryLayout<AudioStreamBasicDescription>.size), &client)
    // The prime info, as soundsourcecoreaudio.cpp reads it.
    var converter: AudioConverterRef?
    var csz = UInt32(8)
    ExtAudioFileGetProperty(f, kExtAudioFileProperty_AudioConverter, &csz, &converter)
    var prime = AudioConverterPrimeInfo()
    var psz = UInt32(MemoryLayout<AudioConverterPrimeInfo>.size)
    let perr = converter.map { AudioConverterGetProperty($0, kAudioConverterPrimeInfo, &psz, &prime) } ?? -1
    var first: Int64 = -1
    var total: Int64 = 0
    let n: UInt32 = 4096
    var buf = [Float](repeating: 0, count: Int(n) * ch)
    while true {
        var frames = n
        let ok: Bool = buf.withUnsafeMutableBytes { p in
            var abl = AudioBufferList(
                mNumberBuffers: 1,
                mBuffers: AudioBuffer(
                    mNumberChannels: UInt32(ch), mDataByteSize: n * UInt32(4 * ch), mData: p.baseAddress))
            return ExtAudioFileRead(f, &frames, &abl) == noErr
        }
        if !ok || frames == 0 { break }
        if first < 0 {
            for i in 0..<Int(frames) {
                var m: Float = 0
                for c in 0..<ch { m = max(m, abs(buf[i * ch + c])) }
                if m > 0.1 { first = total + Int64(i); break }
            }
        }
        total += Int64(frames)
    }
    let name = URL(fileURLWithPath: path).lastPathComponent
    let lead = perr == noErr ? Int(prime.leadingFrames) : -1
    print("\(name) fileLengthFrames=\(len) read=\(total) firstClick=\(first) leadingFrames=\(lead)")
}
