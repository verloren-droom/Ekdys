// Native macOS key source reference. Secret material travels only through pipes.
import Darwin
import Foundation
import LocalAuthentication
import Security

private let service = "dev.ekdys.key-source-check"
private let materialBytes = 48

private enum Failure: String, Error {
    case arguments = "keychain_invalid_arguments"
    case input = "keychain_invalid_input"
    case inputIO = "keychain_input_failed"
    case output = "keychain_output_failed"
    case inputPipe = "keychain_input_pipe_required"
    case outputPipe = "keychain_output_pipe_required"
    case duplicate = "keychain_duplicate"
    case missing = "keychain_missing"
    case signing = "keychain_signing_required"
    case interaction = "keychain_interaction_required"
    case authentication = "keychain_authentication_failed"
    case cancelled = "keychain_authentication_cancelled"
    case unavailable = "keychain_unavailable"
    case configuration = "keychain_invalid_configuration"
    case protection = "keychain_protection_mismatch"
    case material = "keychain_invalid_material"
    case operation = "keychain_operation_failed"
}

private func check(_ status: OSStatus) throws {
    switch status {
    case errSecSuccess: return
    case errSecDuplicateItem: throw Failure.duplicate
    case errSecItemNotFound: throw Failure.missing
    case errSecMissingEntitlement: throw Failure.signing
    case errSecInteractionNotAllowed: throw Failure.interaction
    case errSecAuthFailed: throw Failure.authentication
    case errSecUserCanceled: throw Failure.cancelled
    case errSecNotAvailable, errSecUnimplemented: throw Failure.unavailable
    case errSecParam: throw Failure.configuration
    case errSecDecode: throw Failure.material
    default: throw Failure.operation
    }
}

private func clear(_ data: inout Data) {
    data.resetBytes(in: 0..<data.count)
    data.removeAll(keepingCapacity: false)
}

private func readInput(expected: Int) throws -> Data {
    var input = Data()
    var complete = false
    defer { if !complete { clear(&input) } }
    do {
        while input.count <= expected {
            guard var part = try FileHandle.standardInput.read(upToCount: expected + 1 - input.count),
                !part.isEmpty
            else { break }
            input.append(part)
            clear(&part)
        }
    } catch {
        throw Failure.inputIO
    }
    guard input.count == expected else { throw Failure.input }
    complete = true
    return input
}

private func requirePipe(_ descriptor: Int32, failure: Failure) throws {
    var info = stat()
    guard fstat(descriptor, &info) == 0,
        info.st_mode & mode_t(S_IFMT) == mode_t(S_IFIFO)
    else { throw failure }
    // fstat identifies a pipe/FIFO. The trusted controller owns the anonymous
    // pipe; this check does not prove who receives or retains its contents.
}

private func writeOutput(_ data: Data) throws {
    do { try FileHandle.standardOutput.write(contentsOf: data) }
    catch { throw Failure.output }
}

private func configurePipeErrors() throws {
    var action = sigaction()
    action.__sigaction_u.__sa_handler = SIG_IGN
    guard sigemptyset(&action.sa_mask) == 0,
        sigaction(SIGPIPE, &action, nil) == 0
    else { throw Failure.unavailable }
}

private func run() throws {
    let arguments = CommandLine.arguments
    guard arguments.count == 3,
        ["provision", "fetch", "remove"].contains(arguments[1]),
        arguments[2].utf8.count == 32,
        arguments[2].utf8.allSatisfy({ (48...57).contains($0) || (97...102).contains($0) })
    else { throw Failure.arguments }
    try configurePipeErrors()
    let mode = arguments[1]
    if mode == "provision" { try requirePipe(STDIN_FILENO, failure: .inputPipe) }
    if mode == "fetch" { try requirePipe(STDOUT_FILENO, failure: .outputPipe) }
    var input = try readInput(expected: mode == "provision" ? materialBytes : 0)
    defer { clear(&input) }

    let context = LAContext()
    context.interactionNotAllowed = true
    defer { context.invalidate() }
    let query: [String: Any] = [
        kSecClass as String: kSecClassGenericPassword,
        kSecAttrService as String: service,
        kSecAttrAccount as String: arguments[2],
        kSecUseDataProtectionKeychain as String: true,
        kSecAttrSynchronizable as String: false,
        kSecUseAuthenticationContext as String: context,
    ]
    switch mode {
    case "provision":
        var attributes = query
        attributes[kSecAttrAccessible as String] = kSecAttrAccessibleWhenUnlockedThisDeviceOnly
        attributes[kSecValueData as String] = input
        let status = SecItemAdd(attributes as CFDictionary, nil)
        attributes[kSecValueData as String] = nil
        try check(status)
        try writeOutput(Data("{\"stage\":\"provisioned\"}\n".utf8))
    case "fetch":
        var attributes = query
        attributes[kSecMatchLimit as String] = kSecMatchLimitOne
        attributes[kSecReturnAttributes as String] = true
        attributes[kSecReturnData as String] = true
        var result: CFTypeRef?
        try check(SecItemCopyMatching(attributes as CFDictionary, &result))
        guard var returned = result as? [String: Any] else { throw Failure.material }
        result = nil
        guard var material = returned.removeValue(forKey: kSecValueData as String) as? Data
        else { throw Failure.material }
        defer { clear(&material) }
        guard let protection = returned[kSecAttrAccessible as String] as? String,
            protection == kSecAttrAccessibleWhenUnlockedThisDeviceOnly as String
        else { throw Failure.protection }
        guard material.count == materialBytes else { throw Failure.material }
        try writeOutput(material)
    case "remove":
        try check(SecItemDelete(query as CFDictionary))
        try writeOutput(Data("{\"stage\":\"removed\"}\n".utf8))
    default:
        throw Failure.arguments
    }
}

do {
    try run()
} catch {
    let failure = (error as? Failure) ?? .operation
    // A reporting failure still exits unsuccessfully; never send errors or
    // diagnostic material through the binary key output channel.
    do { try FileHandle.standardError.write(contentsOf: Data((failure.rawValue + "\n").utf8)) }
    catch { exit(EXIT_FAILURE) }
    exit(EXIT_FAILURE)
}
