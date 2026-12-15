import Flutter
import UIKit
import UniformTypeIdentifiers

/// The selected folder belongs to one export. Only its token crosses the channel.
final class AttachmentExport {
  private let picker: DocumentPicker
  private var destination: (folder: URL, name: String)?
  private var token: Int64 = 0
  private var partial: PendingExport?
  private var writing = false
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
            !writing, let target = destination, let bytes = fields["bytes"] as? FlutterStandardTypedData,
            !bytes.data.isEmpty else { result(unavailable); return }
      let more = fields["more"] as? Bool == true
      writing = true
      io.async {
        let saved: Bool
        do {
          if self.partial == nil {
            self.partial = try PendingExport(folder: target.folder, name: target.name)
          }
          try self.partial!.append(bytes.data, last: !more)
          saved = true
        } catch {
          saved = false
        }
        if !more || !saved { self.partial = nil }
        DispatchQueue.main.async {
          self.writing = false
          if !more || !saved { self.destination = nil }
          result(saved ? nil : FlutterError(code: "attachment_save_failed", message: nil, details: nil))
        }
      }
    case "releaseAttachmentDestination":
      guard call.arguments as? Int64 == token, destination != nil else { result(nil); return }
      destination = nil
      io.async {
        self.partial = nil
        DispatchQueue.main.async { result(nil) }
      }
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  /// The exported name only becomes visible when the last block is complete.
  private final class PendingExport {
    let folder: URL
    let name: String
    let temporary: URL
    let output: FileHandle

    init(folder: URL, name: String) throws {
      guard folder.startAccessingSecurityScopedResource() else { throw CocoaError(.fileWriteNoPermission) }
      self.folder = folder
      self.name = name
      temporary = folder.appendingPathComponent(".ekdys-\(UUID().uuidString)")
      let fd = temporary.withUnsafeFileSystemRepresentation { path in
        path.map { open($0, O_CREAT | O_EXCL | O_WRONLY | O_CLOEXEC, 0o600) } ?? -1
      }
      guard fd >= 0 else {
        folder.stopAccessingSecurityScopedResource()
        throw CocoaError(.fileWriteUnknown)
      }
      output = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    }

    func append(_ data: Data, last: Bool) throws {
      try output.write(contentsOf: data)
      guard last else { return }
      try output.synchronize()
      var error: NSError?
      var published = false
      NSFileCoordinator().coordinate(writingItemAt: folder, options: .forMerging, error: &error) { directory in
        guard ownsTemporaryFile else { return }
        do {
          try AttachmentExport.createCopy(at: directory.appendingPathComponent(name)) {
            try FileManager.default.moveItem(at: temporary, to: $0)
          }
          published = true
        } catch { return }
      }
      if !published { throw error ?? CocoaError(.fileWriteUnknown) as NSError }
    }

    private var ownsTemporaryFile: Bool {
      var opened = stat()
      var entry = stat()
      return fstat(output.fileDescriptor, &opened) == 0 && lstat(temporary.path, &entry) == 0 &&
        opened.st_dev == entry.st_dev && opened.st_ino == entry.st_ino
    }

    deinit {
      if ownsTemporaryFile { try? FileManager.default.removeItem(at: temporary) }
      try? output.close()
      folder.stopAccessingSecurityScopedResource()
    }
  }

  static func createCopy(at url: URL, write: (URL) throws -> Void) throws {
    do {
      try write(url)
    } catch CocoaError.fileWriteFileExists {
      let stem = url.deletingPathExtension().lastPathComponent
      let copy = url.deletingLastPathComponent().appendingPathComponent("\(stem)-\(UUID().uuidString)")
      try write(url.pathExtension.isEmpty ? copy : copy.appendingPathExtension(url.pathExtension))
    }
  }
}
