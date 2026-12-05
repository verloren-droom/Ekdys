import AppKit
import Foundation

// Exercise the product transport/adapter over the actual Rust executor without
// touching the user's clipboard. Each invocation owns a private synthetic board.
@main struct ClipboardTestWorker {
    static func main() {
        let board = NSPasteboard(name: .init("dev.ekdys.clipboard.transport.\(UUID().uuidString)"))
        defer { board.releaseGlobally() }
        board.clearContents()
        board.setString("synthetic", forType: .string)
        ClipboardTransport.run { ClipboardAdapter(board: board) }
    }
}
