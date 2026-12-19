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
          let id = arguments["id"] as? Int64, id > 0,
          let size = arguments["size"] as? Int64, size > 0 else { return LocalMediaView(frame: .zero) }
    let view = LocalMediaView(frame: .zero)
    let channel = FlutterMethodChannel(name: "app.ekdys/media/\(viewId)", binaryMessenger: messenger)
    let source = FlutterMethodChannel(name: "app.ekdys/media/source", binaryMessenger: messenger)
    let bytes = MediaBytes(source, id: id, size: size, video: format == "video")
    view.playback = MediaPlayback(bytes: bytes, channel: channel)
    return view
  }
}

private final class MediaBytes: NSObject, AVAssetResourceLoaderDelegate {
  private var source: FlutterMethodChannel?
  private var pending = Set<AVAssetResourceLoadingRequest>()
  private let id: Int64
  private let size: Int64
  let url: URL
  private let type: UTType

  init(_ source: FlutterMethodChannel, id: Int64, size: Int64, video: Bool) {
    self.source = source
    self.id = id
    self.size = size
    self.type = video ? .mpeg4Movie : .mpeg4Audio
    self.url = URL(string: video ? "ekdys-media://local/clip.mp4" : "ekdys-media://local/clip.m4a")!
  }

  func clear() {
    source = nil
    let cancelled = pending
    pending.removeAll()
    for request in cancelled where !request.isCancelled && !request.isFinished {
      request.finishLoading(with: URLError(.cancelled))
    }
  }

  func resourceLoader(_ resourceLoader: AVAssetResourceLoader,
                      didCancel request: AVAssetResourceLoadingRequest) {
    pending.remove(request)
  }

  func resourceLoader(
    _ resourceLoader: AVAssetResourceLoader,
    shouldWaitForLoadingOfRequestedResource request: AVAssetResourceLoadingRequest
  ) -> Bool {
    guard request.request.url == url, source != nil else { return false }
    if let info = request.contentInformationRequest {
      info.contentType = type.identifier
      info.contentLength = size
      info.isByteRangeAccessSupported = true
    }
    respond(to: request)
    return true
  }

  private func respond(to request: AVAssetResourceLoadingRequest) {
    guard !request.isCancelled, !request.isFinished else { return }
    guard let input = request.dataRequest else { request.finishLoading(); return }
    let offset = input.currentOffset
    guard let source, input.requestedOffset >= 0, offset >= input.requestedOffset,
          offset <= size, input.requestedLength >= 0 else {
      request.finishLoading(with: CocoaError(.fileReadCorruptFile))
      return
    }
    let remaining = Int64(input.requestedLength) - (offset - input.requestedOffset)
    let count = input.requestsAllDataToEndOfResource ? size - offset : min(size - offset, remaining)
    guard count > 0 else { request.finishLoading(); return }
    pending.insert(request)
    source.invokeMethod("read", arguments: [id, offset, count]) { [weak self, weak request] result in
      guard let self, let request, self.pending.remove(request) != nil,
            !request.isCancelled, !request.isFinished else { return }
      guard self.source != nil, let input = request.dataRequest,
            let bytes = result as? FlutterStandardTypedData,
            !bytes.data.isEmpty, bytes.data.count <= count else {
        request.finishLoading(with: CocoaError(.fileReadCorruptFile))
        return
      }
      input.respond(with: bytes.data)
      self.respond(to: request)
    }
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

  init(bytes: MediaBytes, channel: FlutterMethodChannel) {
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
      if call.method == "dispose" {
        self?.releasePlayer()
        result(nil)
        return
      }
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
      guard let duration = Int(exactly: (seconds * 1000).rounded()), duration > 0 else {
        self.releasePlayer()
        result(["status": "failed"])
        return
      }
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
    guard observation != nil else { return }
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
