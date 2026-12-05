import AVFoundation

/// Converts the device's negotiated sample format on the capture queue.
final class DevicePCM {
  private var converter: AVAudioConverter?

  func convert(_ sample: CMSampleBuffer, remaining: Int) -> Data? {
    let count = CMSampleBufferGetNumSamples(sample)
    guard (1...8000).contains(remaining), (1...16384).contains(count),
          let description = CMSampleBufferGetFormatDescription(sample) else { return nil }
    let format = AVAudioFormat(cmAudioFormatDescription: description)
    guard (8000...192000).contains(format.sampleRate), (1...8).contains(format.channelCount),
          format.streamDescription.pointee.mFormatID == kAudioFormatLinearPCM,
          let input = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(count))
    else { return nil }
    input.frameLength = input.frameCapacity
    guard CMSampleBufferCopyPCMDataIntoAudioBufferList(sample, at: 0, frameCount: Int32(count),
            into: input.mutableAudioBufferList) == noErr else { return nil }
    return convert(input, remaining: remaining)
  }

  func convert(_ input: AVAudioPCMBuffer, remaining: Int) -> Data? {
    guard (1...8000).contains(remaining) else { return nil }
    if converter == nil {
      guard let mono = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 8000, channels: 1, interleaved: false)
      else { return nil }
      converter = AVAudioConverter(from: input.format, to: mono)
    }
    guard let converter, converter.inputFormat == input.format,
          let output = AVAudioPCMBuffer(pcmFormat: converter.outputFormat, frameCapacity: AVAudioFrameCount(remaining))
    else { return nil }
    var supplied = false
    let status = converter.convert(to: output, error: nil) { _, inputStatus in
      if supplied { inputStatus.pointee = .noDataNow; return nil }
      supplied = true
      inputStatus.pointee = .haveData
      return input
    }
    guard status != .error, let channel = output.int16ChannelData?[0] else { return nil }
    return Data((0..<Int(output.frameLength)).map { UInt8(truncatingIfNeeded: channel[$0] >> 8) ^ 0x80 })
  }
}
