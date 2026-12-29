// A single native request over executor-owned anonymous stdio; never executes JS.
import Darwin
import Foundation

enum ClipboardTransport {
    static func run(makeAdapter: () -> ClipboardAdapter) {
        var limit = rlimit(rlim_cur: 0, rlim_max: 0)
        guard chdir("/") == 0, setrlimit(RLIMIT_CORE, &limit) == 0,
            getrlimit(RLIMIT_CORE, &limit) == 0, limit.rlim_cur == 0, limit.rlim_max == 0,
            CommandLine.arguments.count == 1
        else { exit(78) }
        do {
            let header = try readExact(4)
            let length = header.reduce(0) { ($0 << 8) | Int($1) }
            guard length > 0, length <= 1_048_576 else { exit(1) }
            var body = try readExact(length)
            defer { body.resetBytes(in: 0..<body.count) }
            guard try FileHandle.standardInput.read(upToCount: 1)?.isEmpty != false
            else { exit(1) }
            let request = try ClipboardJSON.object(body, limit: 1_048_576)
            guard
                Set(request.keys) == ["protocolVersion", "mode", "source", "input"],
                request["mode"] as? String == "call",
                let version = request["protocolVersion"] as? NSNumber,
                CFGetTypeID(version) != CFBooleanGetTypeID(), version.doubleValue == 1,
                request["source"] as? String == "ekdys.clipboard.v1",
                let input = request["input"] as? String, input.utf8.count <= 65536
            else { exit(1) }
            var result: Data
            do { result = try makeAdapter().perform(Data(input.utf8)) }
            catch {
                let code = (error as? ClipboardFailure)?.rawValue ?? "clipboard_unavailable"
                result = try JSONSerialization.data(withJSONObject: [
                    "clipboardVersion": 1, "operation": "error", "code": code,
                ])
            }
            defer { result.resetBytes(in: 0..<result.count) }
            var response = try JSONSerialization.data(withJSONObject: [
                "protocolVersion": 1, "kind": "ok",
                "data": String(decoding: result, as: UTF8.self), "worker": NSNull(),
            ])
            defer { response.resetBytes(in: 0..<response.count) }
            guard response.count <= 1_048_576 else { exit(1) }
            let size = UInt32(response.count)
            let prefix = Data([UInt8(size >> 24), UInt8((size >> 16) & 255),
                UInt8((size >> 8) & 255), UInt8(size & 255)])
            try FileHandle.standardOutput.write(contentsOf: prefix)
            try FileHandle.standardOutput.write(contentsOf: response)
        } catch { exit(1) }
    }
    private static func readExact(_ count: Int) throws -> Data {
        var result = Data()
        while result.count < count {
            guard let next = try FileHandle.standardInput.read(upToCount: count - result.count),
                !next.isEmpty else { throw ClipboardFailure.invalid }
            result.append(next)
        }
        return result
    }
}
