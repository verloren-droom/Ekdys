import Cocoa
import FlutterMacOS

/// Main-thread owner of security-scoped URLs. Flutter receives opaque IDs and the selected document.
final class ReviewedDocumentAccess {
  private final class Entry {
    let url: URL
    let scoped: Bool
    var saving = false

    init(_ url: URL) {
      self.url = url
      scoped = url.startAccessingSecurityScopedResource()
    }

    deinit {
      if scoped { url.stopAccessingSecurityScopedResource() }
    }
  }
  private var files = [String:Entry]()
  private var generation = UUID()

  func close() {
    generation = UUID()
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
        guard self.files.count < 8 else { result(Self.error("document_unavailable")); return }
        let entry = Entry(url)
        let token = UUID().uuidString
        self.files[token] = entry
        DispatchQueue.global(qos: .userInitiated).async {
          let opened = Result { try ReviewedDocument.read(url) }
          DispatchQueue.main.async {
            guard self.files[token] === entry else { result(nil); return }
            switch opened {
            case .success(let snapshot):
              result(["token":token, "name":url.lastPathComponent, "revision":snapshot.revision,
                      "data":FlutterStandardTypedData(bytes: snapshot.data)] as [String:Any])
            case .failure:
              self.files.removeValue(forKey: token)
              result(Self.error("document_unavailable"))
            }
          }
        }
      }
      return
    }
    if call.method == "releaseReviewedDocument" {
      if let token = call.arguments as? String { files.removeValue(forKey:token) }
      result(nil); return
    }
    guard let args = call.arguments as? [String:Any], let token = args["token"] as? String,
          let entry = files[token], !entry.saving, let revision = args["revision"] as? String,
          let data = (args["data"] as? FlutterStandardTypedData)?.data else {
      result(Self.error("document_unavailable")); return
    }
    entry.saving = true
    DispatchQueue.global(qos: .userInitiated).async {
      let response: Any
      do { response = try ReviewedDocument.save(entry.url, revision: revision, data: data) }
      catch ReviewedDocument.Failure.changed { response = Self.error("document_changed") }
      catch ReviewedDocument.Failure.unknown { response = Self.error("document_unknown") }
      catch { response = Self.error("document_unavailable") }
      DispatchQueue.main.async {
        entry.saving = false
        result(response)
      }
    }
  }

  private static func error(_ code:String) -> FlutterError {
    FlutterError(code:code,message:nil,details:nil)
  }
}
