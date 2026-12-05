import Cocoa
import FlutterMacOS

/// Main-thread owner of security-scoped URLs. Flutter receives opaque IDs and the selected document.
final class ReviewedDocumentAccess {
  private struct Entry {
    let url: URL
    let scoped: Bool
    func release() { if scoped { url.stopAccessingSecurityScopedResource() } }
  }
  private var files = [String:Entry]()
  private var generation = UUID()

  func close() {
    generation = UUID()
    for entry in files.values { entry.release() }
    files.removeAll()
  }

  func handle(_ call: FlutterMethodCall, window: NSWindow, privateScreen: Bool, result: @escaping FlutterResult) {
    if call.method == "chooseReviewedDocument" {
      guard call.arguments == nil, files.count < 8, window.attachedSheet == nil else {
        result(Self.error("document_unavailable")); return
      }
      let generation = self.generation
      let panel = NSOpenPanel()
      panel.allowsMultipleSelection = false
      panel.canChooseDirectories = false
      panel.resolvesAliases = false
      if privateScreen { panel.sharingType = .none }
      panel.beginSheetModal(for: window) { response in
        guard response == .OK, let url = panel.url, self.generation == generation else { result(nil); return }
        let entry = Entry(url: url, scoped: url.startAccessingSecurityScopedResource())
        DispatchQueue.global(qos: .userInitiated).async {
          let opened = Result { try ReviewedDocument.read(url) }
          DispatchQueue.main.async {
            guard self.generation == generation else { entry.release(); result(nil); return }
            switch opened {
            case .success(let snapshot):
              let token = UUID().uuidString
              self.files[token] = entry
              result(["token":token, "name":url.lastPathComponent, "revision":snapshot.revision,
                      "data":FlutterStandardTypedData(bytes: snapshot.data)] as [String:Any])
            case .failure:
              entry.release()
              result(Self.error("document_unavailable"))
            }
          }
        }
      }
      return
    }
    if call.method == "releaseReviewedDocument" {
      if let token = call.arguments as? String { files.removeValue(forKey:token)?.release() }
      result(nil); return
    }
    guard let args = call.arguments as? [String:Any], let token = args["token"] as? String,
          let entry = files[token], let revision = args["revision"] as? String,
          let data = (args["data"] as? FlutterStandardTypedData)?.data else {
      result(Self.error("document_unavailable")); return
    }
    DispatchQueue.global(qos: .userInitiated).async {
      let response: Any
      do { response = try ReviewedDocument.save(entry.url, revision: revision, data: data) }
      catch ReviewedDocument.Failure.changed { response = Self.error("document_changed") }
      catch ReviewedDocument.Failure.unknown { response = Self.error("document_unknown") }
      catch { response = Self.error("document_unavailable") }
      DispatchQueue.main.async { result(response) }
    }
  }

  private static func error(_ code:String) -> FlutterError {
    FlutterError(code:code,message:nil,details:nil)
  }
}
