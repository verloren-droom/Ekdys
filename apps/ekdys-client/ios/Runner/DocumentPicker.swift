import UIKit
import UniformTypeIdentifiers

/// One modal selection for the current engine, either an export folder or an original document.
final class DocumentPicker: NSObject, UIDocumentPickerDelegate {
  private var pending: (picker: UIDocumentPickerViewController, selected: ([URL]) -> Void)?

  func choose(_ type: UTType, selected: @escaping (URL?) -> Void) -> Bool {
    choose([type], multiple: false) { selected($0.first) }
  }

  func choose(_ types: [UTType], multiple: Bool, selected: @escaping ([URL]) -> Void) -> Bool {
    guard pending == nil, let presenter = DevicePlatform.presenter else { return false }
    let picker = UIDocumentPickerViewController(forOpeningContentTypes: types, asCopy: false)
    picker.allowsMultipleSelection = multiple
    picker.delegate = self
    pending = (picker, selected)
    presenter.present(picker, animated: true)
    return true
  }

  func documentPicker(_ controller: UIDocumentPickerViewController, didPickDocumentsAt urls: [URL]) {
    guard let selection = pending, selection.picker === controller else { return }
    pending = nil
    selection.selected(urls.filter(\.isFileURL))
  }

  func documentPickerWasCancelled(_ controller: UIDocumentPickerViewController) {
    documentPicker(controller, didPickDocumentsAt: [])
  }

  func close() {
    guard let selection = pending else { return }
    pending = nil
    selection.picker.dismiss(animated: false)
    selection.selected([])
  }
}
