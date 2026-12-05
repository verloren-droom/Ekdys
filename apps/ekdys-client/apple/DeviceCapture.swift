import ImageIO
import AVFoundation
import CoreImage

/// Captures a single bounded sample in memory. Session and buffers belong to the serial queue.
final class DeviceCapture: NSObject, AVCaptureVideoDataOutputSampleBufferDelegate,
                           AVCaptureAudioDataOutputSampleBufferDelegate {
  private let queue = DispatchQueue(label: "app.ekdys.capture")
  private let session = AVCaptureSession()
  private let type: AVMediaType
  private var stopped = false
  private let audio = DevicePCM()
  private var samples = Data()
  private let result: (String, [String: Any]) -> Void

  init(type: AVMediaType, result: @escaping (String, [String: Any]) -> Void) {
    self.type = type
    self.result = result
  }

  func start() {
    queue.async {
      guard !self.stopped, AVCaptureDevice.authorizationStatus(for: self.type) == .authorized,
            let device = AVCaptureDevice.default(for: self.type),
            let input = try? AVCaptureDeviceInput(device: device), self.session.canAddInput(input)
      else { self.finish("unavailable"); return }
      self.session.addInput(input)
      if self.type == .video {
        if self.session.canSetSessionPreset(.vga640x480) { self.session.sessionPreset = .vga640x480 }
        let output = AVCaptureVideoDataOutput()
        output.alwaysDiscardsLateVideoFrames = true
        output.videoSettings = [kCVPixelBufferPixelFormatTypeKey as String: kCVPixelFormatType_32BGRA]
        guard self.session.canAddOutput(output) else { self.finish("unavailable"); return }
        self.session.addOutput(output)
        output.setSampleBufferDelegate(self, queue: self.queue)
      } else {
        let output = AVCaptureAudioDataOutput()
        guard self.session.canAddOutput(output) else { self.finish("unavailable"); return }
        self.session.addOutput(output)
        output.setSampleBufferDelegate(self, queue: self.queue)
      }
      self.session.startRunning()
      if !self.session.isRunning { self.finish("failed") }
    }
  }

  func stop() { queue.async { self.end() } }

  private func end() {
    stopped = true
    if session.isRunning { session.stopRunning() }
    if !samples.isEmpty { samples.resetBytes(in: 0..<samples.count); samples.removeAll() }
  }

  private func finish(_ status: String, _ value: [String: Any] = [:]) {
    guard !stopped else { return }
    stopped = true
    // Stop the session after this delegate callback returns.
    queue.async {
      self.end()
      DispatchQueue.main.async { self.result(status, value) }
    }
  }

  func captureOutput(_ output: AVCaptureOutput, didOutput sample: CMSampleBuffer,
                     from connection: AVCaptureConnection) {
    guard !stopped, CMSampleBufferDataIsReady(sample) else { return }
    if type == .video {
      guard let buffer = CMSampleBufferGetImageBuffer(sample) else { finish("failed"); return }
      let image = CIImage(cvPixelBuffer: buffer)
      let context = CIContext(options: [.cacheIntermediates: false])
      for edge: CGFloat in [240, 160, 96] {
        let scale = min(1, edge / max(image.extent.width, image.extent.height))
        let preview = image.transformed(by: CGAffineTransform(scaleX: scale, y: scale))
        if let cg = context.createCGImage(preview, from: preview.extent),
           let bytes = Self.jpeg(cg), bytes.count <= 8192 {
          finish("ok", ["jpeg": bytes.base64EncodedString()])
          return
        }
      }
      finish("failed")
    } else {
      guard let bytes = audio.convert(sample, remaining: 8000 - samples.count) else { finish("failed"); return }
      samples.append(bytes)
      if samples.count == 8000 { finish("ok", ["pcm": samples.base64EncodedString()]) }
    }
  }

  private static func jpeg(_ image: CGImage) -> Data? {
    let data = NSMutableData()
    guard let destination = CGImageDestinationCreateWithData(data, "public.jpeg" as CFString, 1, nil) else { return nil }
    CGImageDestinationAddImage(destination, image, [kCGImageDestinationLossyCompressionQuality: 0.7] as CFDictionary)
    return CGImageDestinationFinalize(destination) ? data as Data : nil
  }
}
