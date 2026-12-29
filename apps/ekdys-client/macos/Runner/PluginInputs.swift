import Darwin
import FlutterMacOS
import Foundation

private extension ScopedInput {
  func readRegular(
    _ name: String, limit: Int, permissionDenied: inout Bool
  ) -> Data? {
    let directory = file.fileDescriptor
    var info = stat()
    guard fstatat(directory, name, &info, AT_SYMLINK_NOFOLLOW) == 0 else {
      permissionDenied = errno == EACCES || errno == EPERM
      return nil
    }
    guard info.st_mode & S_IFMT == S_IFREG, info.st_size > 0, info.st_size <= limit else { return nil }
    let fd = openat(directory, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
    guard fd >= 0 else {
      permissionDenied = errno == EACCES || errno == EPERM
      return nil
    }
    defer { Darwin.close(fd) }
    return Self.contents(fd, limit: limit)
  }
}

/// Confined to PluginInputs.io. Retain the current pack across reads so a
/// rename cannot splice bytes from a different file into the same transfer.
private final class PluginInput {
  private let source: ScopedInput
  private var pack: (number: Int64, fd: Int32)?

  init(_ source: ScopedInput) { self.source = source }

  deinit { closePack() }

  private func closePack() {
    if let pack { Darwin.close(pack.fd) }
    pack = nil
  }

  private func descriptor(for number: Int64) -> Int32? {
    if !source.directory { return number == -1 ? source.file.fileDescriptor : nil }
    guard number >= 0 else { return nil }
    if let pack, pack.number == number { return pack.fd }
    closePack()
    let fd = openat(source.file.fileDescriptor, "resources-\(number).bin",
                    O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
    guard fd >= 0 else { return nil }
    pack = (number, fd)
    return fd
  }

  func read(part: Int64, length: Int64, offset: Int64, count: Int64) -> Data? {
    var keepPack = false
    defer { if !keepPack { closePack() } }
    var info = stat()
    guard length > 0, offset >= 0, count > 0, count <= 256 * 1024, offset <= length - count,
          let fd = descriptor(for: part), fstat(fd, &info) == 0,
          info.st_mode & S_IFMT == S_IFREG, info.st_size == length,
          let data = ScopedInput.read(fd, offset: offset, count: Int(count)) else { return nil }
    keepPack = offset + count < length
    return data
  }
}

/// A single security scope and a held directory (or archive) per picker result.
final class PluginInputs {
  private let io = DispatchQueue(label: "app.ekdys.plugin.input", qos: .userInitiated)
  private var inputs: [Int64: PluginInput] = [:]
  private var sequence: Int64 = 0
  private var closed = false

  func select(_ url: URL, directory: Bool, complete: @escaping ([String: Any]?, Bool) -> Void) {
    io.async {
      var denied = false
      let files = self.describe(url, directory: directory, denied: &denied)
      let permissionDenied = denied
      DispatchQueue.main.async { complete(files, permissionDenied) }
    }
  }

  private func describe(_ url: URL, directory: Bool, denied: inout Bool) -> [String: Any]? {
    guard !closed, let source = ScopedInput(url, directory: directory, denied: &denied) else { return nil }
    var fields: [String: Any] = [:]
    if directory {
      guard let manifest = source.readRegular("plugin.json", limit: 16_384, permissionDenied: &denied),
            let metadata = (try? JSONSerialization.jsonObject(with: manifest)) as? [String: Any],
            let main = metadata["main"] as? String, main == "plugin.js" || main == "plugin.lua",
            let script = source.readRegular(main, limit: 1024 * 1024, permissionDenied: &denied)
      else { return nil }
      fields["manifest"] = FlutterStandardTypedData(bytes: manifest)
      fields["source"] = FlutterStandardTypedData(bytes: script)
      guard let entries = metadata["resources"] as? [Any], !entries.isEmpty else { return fields }
    } else {
      guard source.size > 0 else { return nil }
      fields["archiveBytes"] = source.size
    }
    sequence += 1
    inputs[sequence] = PluginInput(source)
    fields["pluginInput"] = sequence
    return fields
  }

  func release(_ id: Int64, completion: (() -> Void)? = nil) {
    io.async {
      self.inputs.removeValue(forKey: id)
      if let completion { DispatchQueue.main.async { completion() } }
    }
  }

  func close() {
    io.async {
      self.closed = true
      self.inputs.removeAll()
    }
  }

  func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) -> Bool {
    switch call.method {
    case "readPluginInput":
      guard let fields = call.arguments as? [Int64], fields.count == 5 else { result(nil); return true }
      io.async {
        let bytes = self.inputs[fields[0]]?.read(part: fields[1], length: fields[2], offset: fields[3], count: fields[4])
        DispatchQueue.main.async { result(bytes.map { FlutterStandardTypedData(bytes: $0) }) }
      }
    case "releasePluginInput":
      guard let id = call.arguments as? Int64 else { result(nil); return true }
      release(id) { result(nil) }
    default: return false
    }
    return true
  }
}
