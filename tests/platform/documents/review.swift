import Foundation
import Darwin

@main
struct ReviewProbe {
  static func main() throws {
    let dir = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let manager = FileManager.default
    try manager.createDirectory(at: dir, withIntermediateDirectories:false)
    defer { try? manager.removeItem(at: dir) }
    let file = dir.appendingPathComponent("layout.txt")
    let original = Data("width=600\r\ngap=8\r\n".utf8)
    let changed = Data("width=640\r\ngap=8\r\n".utf8)
    try original.write(to:file)
    try manager.setAttributes([.posixPermissions:0o640], ofItemAtPath:file.path)
    let base = try ReviewedDocument.openSnapshot(file)
    let applied = try ReviewedDocument.save(file, revision:base.revision, data:changed)
    let verified = try ReviewedDocument.openSnapshot(file)
    precondition(verified.data == changed && verified.revision == applied)
    let permissions = try manager.attributesOfItem(atPath:file.path)[.posixPermissions] as? NSNumber
    precondition(permissions?.intValue == 0o640)
    let undone = try ReviewedDocument.save(file, revision:applied, data:original)
    let reverted = try Data(contentsOf:file)
    precondition(reverted == original)
    let external = Data("width=900\r\ngap=8\r\n".utf8)
    try external.write(to:file)
    do {
      _ = try ReviewedDocument.save(file, revision:undone, data:original)
      fatalError("accepted stale revision")
    } catch ReviewedDocument.Failure.changed { }
    let retained = try Data(contentsOf:file)
    precondition(retained == external)
    let alias = dir.appendingPathComponent("alias")
    try manager.createSymbolicLink(at:alias,withDestinationURL:file)
    do { _ = try ReviewedDocument.openSnapshot(alias); fatalError("followed symbolic link") }
    catch ReviewedDocument.Failure.unsupported {}
    try manager.removeItem(at:alias)
    try manager.linkItem(at:file,to:alias)
    do { _ = try ReviewedDocument.openSnapshot(file); fatalError("accepted hard link") }
    catch ReviewedDocument.Failure.unsupported {}
    print("Non-Git document apply, undo, permissions, external-change and link checks passed.")
  }
}
