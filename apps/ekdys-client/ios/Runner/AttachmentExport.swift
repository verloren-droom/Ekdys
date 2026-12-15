import Flutter
import UIKit
import UniformTypeIdentifiers

/// The selected folder belongs to one export. Only its token crosses the channel.
final class AttachmentExport: NSObject, UIDocumentPickerDelegate {
  private var pending: (picker: UIDocumentPickerViewController, name: String, result: FlutterResult)?
  private var destination: (folder: URL, name: String)?
  private var token: Int64 = 0
  private let io = DispatchQueue(label: "app.ekdys.export", qos: .userInitiated)

  private var unavailable: FlutterError {
    FlutterError(code: "attachment_save_unavailable", message: nil, details: nil)
  }

  func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    switch call.method {
    case "chooseAttachmentDestination":
      guard pending == nil, destination == nil, token < Int64.max,
            let name = call.arguments as? String, Self.validName(name),
            let presenter = DevicePlatform.presenter else { result(unavailable); return }
      let picker = UIDocumentPickerViewController(forOpeningContentTypes: [.folder])
      picker.delegate = self
      pending = (picker, name, result)
      presenter.present(picker, animated: true)
    case "writeAttachment":
      guard let fields = call.arguments as? [String: Any], fields["token"] as? Int64 == token,
            let target = destination, let bytes = fields["bytes"] as? FlutterStandardTypedData,
            (1...LocalMediaPlayback.maximumBytes).contains(bytes.data.count) else { result(unavailable); return }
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

  static func validName(_ name: String) -> Bool {
    !name.isEmpty && name.utf8.count <= 64 && !name.hasPrefix(".") &&
      name == name.trimmingCharacters(in: .whitespacesAndNewlines) &&
      name.rangeOfCharacter(from: .controlCharacters.union(CharacterSet(charactersIn: "\\/:*?\"<>|"))) == nil
  }

  func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
    guard let selection = pending, selection.picker === controller else { return }
    pending = nil
    guard let folder = urls.first, folder.isFileURL else { selection.result(nil); return }
    token += 1
    destination = (folder, selection.name)
    selection.result(token)
  }

  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
    documentPicker(controller, didPickDocumentsAt: [])
  }

  func close() {
    destination = nil
    guard let selection = pending else { return }
    pending = nil
    selection.picker.dismiss(animated: false)
    selection.result(nil)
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
