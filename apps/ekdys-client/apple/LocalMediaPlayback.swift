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

// NSNumber also bridges booleans and whole-valued doubles to Swift integers.
private func mediaInteger(_ value: Any?) -> Int64? {
  guard let number = value as? NSNumber, CFGetTypeID(number) == CFNumberGetTypeID(),
        !CFNumberIsFloatType(number) else { return nil }
  return Int64(exactly: number)
}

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
    let view = LocalMediaView(frame: .zero)
    view.connect(FlutterMethodChannel(name: "app.ekdys/media/\(viewId)", binaryMessenger: messenger))
    guard let arguments = args as? [String: Any],
          let format = arguments["format"] as? String,
          format == "video" || format == "audio",
          let id = mediaInteger(arguments["id"]), id > 0,
          let size = mediaInteger(arguments["size"]), size > 0 else { return view }
    let source = FlutterMethodChannel(name: "app.ekdys/media/source", binaryMessenger: messenger)
    let bytes = MediaBytes(source, id: id, size: size, video: format == "video")
    view.playback = MediaPlayback(bytes: bytes)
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
  var isVideo: Bool { type == .mpeg4Movie }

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
private typealias MediaViewBase = AVPlayerView
#else
private typealias MediaViewBase = UIView
#endif

private final class LocalMediaView: MediaViewBase {
  private var channel: FlutterMethodChannel?
  var playback: MediaPlayback? {
    didSet {
      #if os(macOS)
      controlsStyle = .none
      player = playback?.player
      #else
      (layer as? AVPlayerLayer)?.player = playback?.player
      #endif
    }
  }

  // The view can receive commands before playback is ready or after it has failed.
  func connect(_ channel: FlutterMethodChannel) {
    self.channel = channel
    channel.setMethodCallHandler { [weak self] call, result in
      if call.method == "dispose" {
        self?.playback = nil
        result(nil)
      } else if let playback = self?.playback {
        playback.command(call, result)
      } else {
        result(["status": "failed"])
      }
    }
  }

  deinit {
    channel?.setMethodCallHandler(nil)
  }

  #if os(macOS)
  override func viewDidMoveToWindow() {
    super.viewDidMoveToWindow()
    if window == nil { playback = nil }
  }
  #else
  override class var layerClass: AnyClass { AVPlayerLayer.self }

  override func didMoveToWindow() {
    super.didMoveToWindow()
    if window == nil { playback = nil }
  }
  #endif
}

#if !os(macOS)
extension LocalMediaView: FlutterPlatformView {
  func view() -> UIView { self }
}
#endif

private final class MediaPlayback {
  private let bytes: MediaBytes
  private let asset: AVURLAsset
  let player: AVPlayer
  private var needsFirstFrame: Bool
  private var observation: NSKeyValueObservation?

  init(bytes: MediaBytes) {
    self.bytes = bytes
    self.asset = AVURLAsset(url: bytes.url)
    needsFirstFrame = bytes.isVideo
    asset.resourceLoader.setDelegate(bytes, queue: .main)
    let item = AVPlayerItem(asset: asset)
    player = AVPlayer(playerItem: item)
    player.allowsExternalPlayback = false
    observation = item.observe(\.status, options: [.initial, .new]) { [weak self] item, change in
      guard let status = change.newValue, status != .unknown else { return }
      DispatchQueue.main.async { [weak self, weak item] in
        guard let self, let item, self.player.currentItem === item, item.status == status else { return }
        if status == .failed {
          self.releasePlayer()
        } else if status == .readyToPlay && self.needsFirstFrame {
          self.needsFirstFrame = false
          self.player.seek(to: .zero, toleranceBefore: .zero, toleranceAfter: .zero)
        }
      }
    }
  }

  func command(_ call: FlutterMethodCall, _ result: FlutterResult) {
    guard let item = player.currentItem else {
      result(["status": "failed"])
      return
    }
    if item.status == .unknown && player.status != .failed {
      result(["status": "loading"])
      return
    }
    let seconds = item.duration.seconds
    guard player.status != .failed, item.status == .readyToPlay, seconds.isFinite,
          let duration = Int(exactly: (seconds * 1000).rounded()), duration > 0 else {
      self.releasePlayer()
      result(["status": "failed"])
      return
    }
    let time = player.currentTime().seconds
    var position = time.isFinite ? Int((max(0, min(time, seconds)) * 1000).rounded()) : 0
    switch call.method {
    case "state": break
    case "play":
      needsFirstFrame = false
      if position == duration {
        player.seek(to: .zero)
        position = 0
      }
      player.play()
    case "pause":
      player.pause()
    case "seek":
      guard let target = mediaInteger(call.arguments), target >= 0, target <= duration else {
        result(["status": "failed"])
        return
      }
      needsFirstFrame = false
      player.seek(to: CMTime(value: target, timescale: 1000))
      position = Int(target)
    default:
      result(FlutterMethodNotImplemented)
      return
    }
    result(["status": "ready", "duration": duration, "position": position,
            "playing": player.timeControlStatus != .paused])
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
    releasePlayer()
  }
}
