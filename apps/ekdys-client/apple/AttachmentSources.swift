import Foundation
#if os(macOS)
import FlutterMacOS
#else
import Flutter
#endif

/// A selection retains the security scope and the original file descriptor
/// until Flutter has captured the stream or abandoned the selection.
final class AttachmentSources {
  private let io = DispatchQueue(label: "app.ekdys.attachment.input", qos: .userInitiated)
  private var sources: [Int64: ScopedInput] = [:]
  private var sequence: Int64 = 0

  func select(_ urls: [URL], completion: @escaping ([[String: Any]]) -> Void) {
    io.async {
      let files = urls.map { url -> [String: Any] in
        self.sequence += 1
        self.sources[self.sequence] = ScopedInput(url)
        var fields: [String: Any] = ["source": self.sequence, "name": url.lastPathComponent]
        fields["size"] = self.sources[self.sequence]?.size
        return fields
      }
      DispatchQueue.main.async { completion(files) }
    }
  }

  /// Queue revocation behind in-flight reads and before the next engine's selections.
  func close() {
    io.async { self.sources.removeAll() }
  }

  func release(_ tokens: [Int64], completion: (() -> Void)? = nil) {
    io.async {
      for token in tokens { self.sources.removeValue(forKey: token) }
      if let completion { DispatchQueue.main.async { completion() } }
    }
  }

  func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) -> Bool {
    switch call.method {
    case "readAttachmentSource":
      guard let args = call.arguments as? [Int64], args.count == 2, args[1] > 0 else {
        result(FlutterError(code: "attachment_read_failed", message: nil, details: nil))
        return true
      }
      io.async {
        do {
          guard let source = self.sources[args[0]] else { throw CocoaError(.fileReadUnknown) }
          let data = try source.file.read(upToCount: Int(args[1]))
          DispatchQueue.main.async { result(data.map { FlutterStandardTypedData(bytes: $0) }) }
        } catch {
          DispatchQueue.main.async { result(FlutterError(code: "attachment_read_failed", message: nil, details: nil)) }
        }
      }
    case "releaseAttachmentSources":
      guard let tokens = call.arguments as? [Int64] else { return false }
      release(tokens) { result(nil) }
    default:
      return false
    }
    return true
  }
}
