import AppKit
import Foundation

@main struct ClipboardNativeTests {
    static func main() throws {
        let board = NSPasteboard(name: .init("dev.ekdys.clipboard.test.\(UUID().uuidString)"))
        defer { board.releaseGlobally() }
        let adapter = ClipboardAdapter(board: board)
        func exchange(_ request: [String: Any]) throws -> [String: Any] {
            let input = try JSONSerialization.data(withJSONObject: request)
            return try JSONSerialization.jsonObject(with: adapter.perform(input)) as! [String: Any]
        }
        func read(_ bound: Int = 8192) throws -> [String: Any] {
            try exchange(["clipboardVersion": 1, "operation": "read", "maxBytes": bound])
        }
        func write(_ text: String) throws {
            _ = try exchange(["clipboardVersion": 1, "operation": "write", "text": text])
        }
        func rejects(_ expected: ClipboardFailure, _ operation: () throws -> Void) throws {
            do { try operation(); fatalError("expected rejection") }
            catch let error as ClipboardFailure { precondition(error == expected) }
        }
        // Duplicate/escaped keys must fail before a native read or write, not
        // silently select whichever value the platform JSON dictionary kept.
        for input in [
            Data(#"{"clipboardVersion":1,"operation":"write","text":"first","text":"second"}"#.utf8),
            Data(#"{"clipboardVersion":1,"operation":"write","text":"first","te\u0078t":"second"}"#.utf8),
            Data(#"{"clipboardVersion":1,"operation":"read","maxBytes":1,"maxBytes":8192}"#.utf8),
            Data(#"{"clipboardVersion":1,"operation":"read","maxBytes":true}"#.utf8),
            Data(#"{"clipboardVersion":1,"operation":"write","text":"x","extra":0}"#.utf8),
            Data([0xff]),
            #"{"clipboardVersion":1,"operation":"read","maxBytes":8192}"#.data(using: .utf16)!,
            Data([0xef, 0xbb, 0xbf]) + Data(#"{"clipboardVersion":1,"operation":"read","maxBytes":8192}"#.utf8),
        ] {
            let before = board.changeCount
            try rejects(.invalid) { _ = try adapter.perform(input) }
            precondition(board.changeCount == before)
        }
        let outer = #"{"protocolVersion":1,"mode":"call","source":"ekdys.clipboard.v1","input":"{}","input":"{}"}"#
        try rejects(.invalid) { _ = try ClipboardJSON.object(Data(outer.utf8)) }
        try write("escaped\":\\\n:文字🙂")
        let escaped = try read()
        precondition(escaped["text"] as? String == "escaped\":\\\n:文字🙂")
        board.clearContents()
        let empty = try read(); precondition(empty["text"] is NSNull)
        try write("synthetic\n文字🙂")
        let reply = try read()
        precondition(reply["text"] as? String == "synthetic\n文字🙂")
        try rejects(.large) { _ = try read(1) }
        try rejects(.large) { try write(String(repeating: "x", count: 8193)) }
        try write("")
        let blank = try read(); precondition(blank["text"] as? String == "")
        let file = NSPasteboardItem()
        file.setString("file:///not-opened", forType: .fileURL)
        board.clearContents(); board.writeObjects([file])
        try rejects(.type) { _ = try read() }
        let a = NSPasteboardItem(), b = NSPasteboardItem()
        a.setString("a", forType: .string); b.setString("b", forType: .string)
        board.clearContents(); board.writeObjects([a, b])
        try rejects(.type) { _ = try read() }
        try write("recovered")
        let recovered = try read(); precondition(recovered["text"] as? String == "recovered")
        print("macOS private pasteboard: 8 original checks and malformed-input journey passed")
    }
}
