import CryptoKit
import Foundation

// One authenticated local connection to the bundled CLI's existing login command.
// File handles and the child remain owned by this session until it is reaped.
final class AccountSession {
  private let process: Process
  private let channel: AccountChannel
  let exchange: AccountExchange

  enum Operation: String {
    case account = "connect-public-account"
    case management = "manage-public"
    case registration = "register-public"
  }

  init(cli: URL, publicBinding: String, operation: Operation = .account, approvalChannel: FileHandle? = nil) throws {
    var root = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
    defer { root.resetBytes(in: 0..<root.count) }
    guard let binding = AccountChannel.hex(publicBinding, length: 32) else {
      throw AccountSessionError.invalid
    }
    let (parent, peer) = try AccountChannel.socketPair()
    let child = FileHandle(fileDescriptor: peer, closeOnDealloc: true)
    defer { try? child.close() }
    channel = AccountChannel(handle: parent, profile: binding, root: root)
    exchange = AccountExchange(channel: channel)
    process = Process()
    process.executableURL = cli
    process.arguments = ["server", operation.rawValue, publicBinding] + (approvalChannel == nil ? [] : ["--protected-approvals"])
    process.environment = ["LANG": "en_US.UTF-8"]
    process.standardInput = child
    process.standardOutput = FileHandle.nullDevice
    process.standardError = approvalChannel ?? FileHandle.nullDevice
    try process.run()
    do {
      try channel.initialize(root)
    } catch {
      cancel()
      process.waitUntilExit()
      throw error
    }
  }

  func observeExit(_ ended: @escaping () -> Void) {
    process.terminationHandler = { _ in ended() }
  }

  var running: Bool { process.isRunning }
  func cancel() { channel.cancel() }
  @discardableResult
  func join() -> Bool {
    process.waitUntilExit()
    return process.terminationReason == .exit && process.terminationStatus == 0
  }
}
