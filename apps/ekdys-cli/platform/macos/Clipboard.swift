// Trusted CLI platform adapter. No UI policy, plugin grants or arbitrary selectors.
import AppKit
import Foundation

enum ClipboardFailure: String, Error {
    case invalid = "clipboard_request_invalid"
    case type = "clipboard_empty_type"
    case large = "clipboard_too_large"
    case unavailable = "clipboard_unavailable"
}

// Only flat scalar objects are accepted by the two clipboard envelopes below.
// Foundation discards duplicate keys. Count member separators outside strings
// in the original bytes as well, so duplicate/escaped names cannot be hidden by
// dictionary construction. Syntax and Unicode decoding stay with Foundation.
enum ClipboardJSON {
    static func object(_ input: Data, limit: Int = 65536) throws -> [String: Any] {
        guard input.count <= limit,
            input.first(where: { ![9, 10, 13, 32].contains($0) }) == 123
        else { throw ClipboardFailure.invalid }
        let decoded: Any
        do { decoded = try JSONSerialization.jsonObject(with: input) }
        catch { throw ClipboardFailure.invalid }
        guard let result = decoded as? [String: Any] else { throw ClipboardFailure.invalid }
        var quoted = false, escaped = false
        var members = 0
        for byte in input {
            // Raw NUL is never UTF-8 JSON. Reject auto-detected UTF-16/32 too.
            guard byte != 0 else { throw ClipboardFailure.invalid }
            if quoted {
                if escaped { escaped = false }
                else if byte == 92 { escaped = true }
                else if byte == 34 { quoted = false }
            } else if byte == 34 { quoted = true }
            else if byte == 58 { members += 1 }
        }
        guard members == result.count else { throw ClipboardFailure.invalid }
        return result
    }
}

struct ClipboardAdapter {
    let board: NSPasteboard
    init() { board = .general }
    // Internal injection lets tests use a private named pasteboard, never the
    // user's general pasteboard. No board name exists in the plugin protocol.
    init(board: NSPasteboard) { self.board = board }

    func perform(_ input: Data) throws -> Data {
        let request = try ClipboardJSON.object(input)
        guard let version = request["clipboardVersion"] as? NSNumber,
            CFGetTypeID(version) != CFBooleanGetTypeID(), version.doubleValue == 1,
            let operation = request["operation"] as? String
        else { throw ClipboardFailure.invalid }
        var reply: [String: Any] = ["clipboardVersion": 1, "operation": operation]
        switch operation {
        case "read":
            guard Set(request.keys) == ["clipboardVersion", "operation", "maxBytes"],
                let max = request["maxBytes"] as? NSNumber,
                CFGetTypeID(max) != CFBooleanGetTypeID(),
                max.doubleValue >= 1, max.doubleValue <= 8192,
                max.doubleValue.rounded(.down) == max.doubleValue
            else { throw ClipboardFailure.invalid }
            guard let items = board.pasteboardItems else { throw ClipboardFailure.unavailable }
            if items.isEmpty {
                reply["text"] = NSNull()
            } else {
                guard items.count == 1, items[0].types.contains(.string)
                else { throw ClipboardFailure.type }
                // Data remains a native snapshot until its byte bound is known;
                // do not coerce URLs, HTML or multiple items to a String.
                guard let data = items[0].data(forType: .string)
                else { throw ClipboardFailure.unavailable }
                guard data.count <= max.intValue else { throw ClipboardFailure.large }
                guard let text = String(data: data, encoding: .utf8)
                else { throw ClipboardFailure.type }
                reply["text"] = text
            }
        case "write":
            guard Set(request.keys) == ["clipboardVersion", "operation", "text"],
                let text = request["text"] as? String
            else { throw ClipboardFailure.invalid }
            guard text.utf8.count <= 8192 else { throw ClipboardFailure.large }
            let item = NSPasteboardItem()
            guard item.setString(text, forType: .string) else { throw ClipboardFailure.unavailable }
            // Clearing/write failure is not rolled back: another app may already
            // own newer contents. Rust reports unknown for any failed write.
            board.clearContents()
            guard board.writeObjects([item]) else { throw ClipboardFailure.unavailable }
        default: throw ClipboardFailure.invalid
        }
        return try JSONSerialization.data(withJSONObject: reply, options: [.sortedKeys])
    }
}
