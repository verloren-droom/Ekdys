import Flutter
import Foundation

// The Flutter channel and its outstanding reply belong to the main thread.
final class ServerProfileChannel {
  private let queue = DispatchQueue(label: "app.ekdys.server-profile", qos: .userInitiated)
  private var pending: ProfileRequest?

  init(messenger: FlutterBinaryMessenger) {
    FlutterMethodChannel(name: "app.ekdys/server-profile", binaryMessenger: messenger)
      .setMethodCallHandler { [weak self] call, result in
        guard let self else {
          result(FlutterError(code: "server_runtime_unavailable", message: nil, details: nil))
          return
        }
        self.handle(call, result)
      }
  }

  func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    switch call.method {
    case "available":
      result(true)
    case "cancel":
      pending?.cancel()
      result(nil)
    case "inspect":
      guard pending == nil else {
        result(FlutterError(code: "server_runtime_unavailable", message: nil, details: nil))
        return
      }
      guard let fields = call.arguments as? [String: Any],
            let profile = fields["profile"] as? FlutterStandardTypedData,
            let discover = fields["discoverServices"] as? Bool else {
        result(FlutterError(code: "server_request_invalid", message: nil, details: nil))
        return
      }
      let origin = fields["expectedOrigin"] as? String
      guard fields["expectedOrigin"] == nil || origin?.isEmpty == false else {
        result(FlutterError(code: "server_origin_invalid", message: nil, details: nil))
        return
      }
      let request = ProfileRequest()
      let profileBytes = profile.data
      let originBytes = Data((origin ?? "").utf8)
      pending = request
      queue.async { [weak self] in
        let response = request.inspect(profileBytes, origin: originBytes, discover: discover)
        DispatchQueue.main.async {
          if self?.pending === request { self?.pending = nil }
          if self == nil || request.cancelled {
            result(FlutterError(code: "gui_request_cancelled", message: nil, details: nil))
          } else if response.success {
            result(response.text)
          } else {
            result(FlutterError(code: response.text, message: nil, details: nil))
          }
        }
      }
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  deinit { pending?.cancel() }
}

private final class ProfileRequest: @unchecked Sendable {
  private let lock = NSLock()
  private var ended = false
  // The worker and its synchronous callback are the sole users of this value.
  private var response = (success: false, text: "server_profile_response_invalid")

  var cancelled: Bool { lock.withLock { ended } }
  func cancel() { lock.withLock { ended = true } }

  func inspect(_ profile: Data, origin: Data, discover: Bool) -> (success: Bool, text: String) {
    let context = Unmanaged.passUnretained(self).toOpaque()
    profile.withUnsafeBytes { (profile: UnsafeRawBufferPointer) in
      origin.withUnsafeBytes { (origin: UnsafeRawBufferPointer) in
        ekdys_ios_server_profile(
          profile.bindMemory(to: UInt8.self).baseAddress, profile.count,
          origin.bindMemory(to: UInt8.self).baseAddress, origin.count,
          discover, context,
          { context in Unmanaged<ProfileRequest>.fromOpaque(context!).takeUnretainedValue().cancelled },
          { context, success, bytes, count in
            let request = Unmanaged<ProfileRequest>.fromOpaque(context!).takeUnretainedValue()
            let text = String(decoding: UnsafeBufferPointer(start: bytes, count: count), as: UTF8.self)
            request.response = (success, text)
          })
      }
    }
    return response
  }
}
