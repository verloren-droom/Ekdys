import Flutter
import UIKit
import UniformTypeIdentifiers

/// The selected folder belongs to one export. Only its token crosses the channel.
final class AttachmentExport {
  private let picker: DocumentPicker
  private var destination: (folder: URL, name: String)?
  private var token: Int64 = 0
  private let io = DispatchQueue(label: "app.ekdys.export", qos: .userInitiated)

  init(picker: DocumentPicker) { self.picker = picker }

  private var unavailable: FlutterError {
    FlutterError(code: "attachment_save_unavailable", message: nil, details: nil)
  }

  func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "chooseAttachmentDestination":
      guard destination == nil, token < Int64.max, let name = call.arguments as? String,
            AttachmentPayload.validName(name) else { result(unavailable); return }
      let started = picker.choose(.folder) { [weak self] folder in
        guard let self, let folder else { result(nil); return }
        self.token += 1
        self.destination = (folder, name)
        result(self.token)
      }
      if !started { result(unavailable) }
    case "writeAttachment":
      guard let fields = call.arguments as? [String: Any], fields["token"] as? Int64 == token,
            let target = destination, let bytes = fields["bytes"] as? FlutterStandardTypedData,
            (1...AttachmentPayload.maximumBytes).contains(bytes.data.count) else { result(unavailable); return }
      destination = nil
      io.async {
        let saved = Self.save(bytes.data, to: target.folder, name: target.name)
        DispatchQueue.main.async {
          result(saved ? nil : FlutterError(code: "attachment_save_failed", message: nil, details: nil))
        }
      }
    case "releaseAttachmentDestination":
      if call.arguments as? Int64 == token { destination = nil }
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private static func save(_ data: Data, to folder: URL, name: String) -> Bool {
    guard folder.startAccessingSecurityScopedResource() else { return false }
    defer { folder.stopAccessingSecurityScopedResource() }
    var error: NSError?
    var saved = false
    NSFileCoordinator().coordinate(writingItemAt: folder, options: .forMerging, error: &error) { directory in
      saved = (try? write(data, to: directory.appendingPathComponent(name))) != nil
    }
    return saved && error == nil
  }

  static func write(_ data: Data, to url: URL) throws {
    do {
      try data.write(to: url, options: .withoutOverwriting)
    } catch CocoaError.fileWriteFileExists {
      let stem = url.deletingPathExtension().lastPathComponent
      let copy = url.deletingLastPathComponent().appendingPathComponent("\(stem)-\(UUID().uuidString)")
      let target = url.pathExtension.isEmpty ? copy : copy.appendingPathExtension(url.pathExtension)
      try data.write(to: target, options: .withoutOverwriting)
    }
  }
}
