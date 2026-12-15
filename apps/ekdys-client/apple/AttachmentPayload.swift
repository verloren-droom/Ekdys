import Foundation
#if os(macOS)
import FlutterMacOS
#else
import Flutter
import UIKit
#endif

/// An explicit copy carries one opaque attachment and an optional display name.
struct AttachmentPayload {
  static let maximumBytes = 512 * 1024
  static let dataType = "app.ekdys.attachment"
  static let nameType = "app.ekdys.attachment-name"

  let bytes: Data
  let name: String?

  static func validName(_ name: String) -> Bool {
    !name.isEmpty && name.utf8.count <= 64 && !name.hasPrefix(".") &&
      name == name.trimmingCharacters(in: .whitespacesAndNewlines) &&
      name.rangeOfCharacter(from: .controlCharacters.union(CharacterSet(charactersIn: "\\/:*?\"<>|"))) == nil
  }

  init?(bytes: Data, name: String?) {
    guard (1...Self.maximumBytes).contains(bytes.count), name.map(Self.validName) ?? true else { return nil }
    self.bytes = bytes
    self.name = name
  }

  init?(_ arguments: Any?) {
    guard let fields = arguments as? [String: Any], fields.count == 2,
          let bytes = fields["bytes"] as? FlutterStandardTypedData,
          let name = fields["name"], name is NSNull || name is String else { return nil }
    self.init(bytes: bytes.data, name: name as? String)
  }

  var value: [String: Any] {
    var result: [String: Any] = ["bytes": FlutterStandardTypedData(bytes: bytes)]
    if let name { result["name"] = name }
    return result
  }
}

#if os(iOS)
extension AttachmentPayload {
  func copy(to board: UIPasteboard) {
    var item = [Self.dataType: bytes]
    if let name { item[Self.nameType] = Data(name.utf8) }
    board.setItems([item], options: [.localOnly: true])
  }

  static func paste(from board: UIPasteboard) -> Any? {
    let version = board.changeCount
    guard board.numberOfItems == 1, board.types.contains(dataType) else { return nil }
    let invalid = FlutterError(code: "local_attachment_invalid", message: nil, details: nil)
    var name: String?
    if board.types.contains(nameType) {
      guard let data = board.data(forPasteboardType: nameType), data.count <= 64,
            let text = String(data: data, encoding: .utf8) else { return invalid }
      name = text
    }
    guard let bytes = board.data(forPasteboardType: dataType), board.changeCount == version,
          let payload = AttachmentPayload(bytes: bytes, name: name) else { return invalid }
    return payload.value
  }
}
#endif
