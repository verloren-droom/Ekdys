import AVFoundation
import UniformTypeIdentifiers
#if os(macOS)
import AppKit
import AVKit
import FlutterMacOS
#else
import Flutter
import UIKit
#endif

final class LocalMediaPlayback: NSObject, FlutterPlatformViewFactory {
  static let maximumBytes = 512 * 1024
  private let messenger: FlutterBinaryMessenger

  init(messenger: FlutterBinaryMessenger) {
    self.messenger = messenger
  }

  #if os(macOS)
  func createArgsCodec() -> (any FlutterMessageCodec & NSObjectProtocol)? {
    FlutterStandardMessageCodec.sharedInstance()
  }

  func create(withViewIdentifier viewId: Int64, arguments args: Any?) -> NSView {
    makeView(viewId, args: args)
  }
  #else
  func createArgsCodec() -> any FlutterMessageCodec & NSObjectProtocol {
    FlutterStandardMessageCodec.sharedInstance()
  }

  func create(withFrame frame: CGRect, viewIdentifier viewId: Int64,
              arguments args: Any?) -> FlutterPlatformView {
    let view = makeView(viewId, args: args)
    view.frame = frame
    return view
  }
  #endif

  private func makeView(_ viewId: Int64, args: Any?) -> LocalMediaView {
    guard let arguments = args as? [String: Any],
          let format = arguments["format"] as? String,
          format == "video" || format == "audio",
          let bytes = (arguments["bytes"] as? FlutterStandardTypedData)?.data,
          !bytes.isEmpty, bytes.count <= Self.maximumBytes else { return LocalMediaView(frame: .zero) }
    let view = LocalMediaView(frame: .zero)
    let channel = FlutterMethodChannel(name: "app.ekdys/media/\(viewId)", binaryMessenger: messenger)
    view.playback = MediaPlayback(data: bytes, video: format == "video", channel: channel)
    return view
  }
}

private final class MediaBytes: NSObject, AVAssetResourceLoaderDelegate {
  private var data: Data
  let url: URL
  private let type: UTType

  init(_ data: Data, video: Bool) {
    self.data = data
    self.type = video ? .mpeg4Movie : .mpeg4Audio
    self.url = URL(string: video ? "ekdys-media://memory/clip.mp4" : "ekdys-media://memory/clip.m4a")!
  }

  // Resource loader callbacks and destruction both run on the main queue.
  func clear() {
    data.resetBytes(in: data.startIndex..<data.endIndex)
    data.removeAll()
  }

  func resourceLoader(
    _ resourceLoader: AVAssetResourceLoader,
    shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest
  ) -> Bool {
    guard request.request.url == url, !data.isEmpty else { return false }
    if let info = request.contentInformationRequest {
      info.contentType = type.identifier
      info.contentLength = Int64(data.count)
      info.isByteRangeAccessSupported = true
    }
    if let input = request.dataRequest {
      guard input.currentOffset >= input.requestedOffset,
            let offset = Int(exactly: input.currentOffset),
            offset >= 0, offset <= data.count,
            let start = Int(exactly: input.requestedOffset),
            start >= 0, input.requestedLength >= offset - start else {
        request.finishLoading(with: CocoaError(.fileReadCorruptFile))
        return true
      }
      let available = data.count - offset
      let count = input.requestsAllDataToEndOfResource
        ? available : min(available, input.requestedLength - (offset - start))
      if count > 0 { input.respond(with: data.subdata(in: offset..<(offset + count))) }
    }
    request.finishLoading()
    return true
  }
}

#if os(macOS)
private final class LocalMediaView: AVPlayerView {
  var playback: MediaPlayback? {
    didSet {
      controlsStyle = .none
      player = playback?.player
    }
  }

  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    if window == nil { playback = nil }
  }
}
#else
private final class LocalMediaView: UIView, FlutterPlatformView {
  override class var layerClass: AnyClass { AVPlayerLayer.self }
  var playback: MediaPlayback? {
    didSet { (layer as? AVPlayerLayer)?.player = playback?.player }
  }

  func view() -> UIView { self }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    if window == nil { playback = nil }
  }
}
#endif

private final class MediaPlayback {
  private let bytes: MediaBytes
  private let asset: AVURLAsset
  let player: AVPlayer
  private let channel: FlutterMethodChannel
  private var observation: NSKeyValueObservation?

  init(data: Data, video: Bool, channel: FlutterMethodChannel) {
    let bytes = MediaBytes(data, video: video)
    self.bytes = bytes
    self.asset = AVURLAsset(url: bytes.url)
    self.channel = channel
    asset.resourceLoader.setDelegate(bytes, queue: .main)
    let item = AVPlayerItem(asset: asset)
    player = AVPlayer(playerItem: item)
    player.allowsExternalPlayback = false
    observation = item.observe(\.status, options: [.initial, .new]) { [weak self] item, _ in
      DispatchQueue.main.async {
        guard let self, self.player.currentItem === item else { return }
        if item.status == .failed {
          self.releasePlayer()
        } else if item.status == .readyToPlay {
          self.player.seek(to: .zero, toleranceBefore: .zero, toleranceAfter: .zero)
        }
      }
    }
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self, let item = self.player.currentItem else {
        result(["status": "failed"])
        return
      }
      let player = self.player
      let seconds = item.duration.seconds
      guard item.status == .readyToPlay, seconds.isFinite, seconds > 0 else {
        result(["status": "loading"])
        return
      }
      guard seconds <= 30 else {
        self.releasePlayer()
        result(["status": "failed"])
        return
      }
      let duration = Int((seconds * 1000).rounded())
      let time = player.currentTime().seconds
      var position = time.isFinite ? Int((max(0, min(time, seconds)) * 1000).rounded()) : 0
      switch call.method {
      case "state": break
      case "play":
        if position == duration {
          player.seek(to: .zero)
          position = 0
        }
        player.play()
      case "pause":
        player.pause()
      case "seek":
        if let target = call.arguments as? Int, (0...duration).contains(target) {
          player.seek(to: CMTime(value: Int64(target), timescale: 1000))
          position = target
        }
      default:
        result(FlutterMethodNotImplemented)
        return
      }
      result(["status": "ready", "duration": duration, "position": position,
              "playing": player.timeControlStatus != .paused])
    }
  }

  private func releasePlayer() {
    observation?.invalidate()
    observation = nil
    player.pause()
    player.replaceCurrentItem(with: nil)
    asset.resourceLoader.setDelegate(nil, queue: nil)
    asset.cancelLoading()
    bytes.clear()
  }

  deinit {
    channel.setMethodCallHandler(nil)
    releasePlayer()
  }
}
