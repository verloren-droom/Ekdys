import CryptoKit
import Foundation

// One operation owns the Rust worker and its peer. Account exchanges stay
// serialized by the caller and cancellation can interrupt a pending read.
final class AccountTransport {
  enum Operation: UInt8, Sendable {
    case login = 0
    case management = 1
    case registration = 2
  }

  private let channel: AccountChannel
  let exchange: AccountExchange
  private let completion: Completion

  init(binding: String, operation: Operation) throws {
    guard let profile = AccountChannel.hex(binding, length: 32), profile.contains(where: { $0 != 0 })
    else { throw AccountSessionError.invalid }
    let selector = Data(binding.utf8)
    guard AccountChannel.protectInput() else { throw AccountSessionError.transport }

    var root = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
    defer { root.resetBytes(in: 0..<root.count) }
    let (parent, socket) = try AccountChannel.socketPair()
    channel = AccountChannel(handle: parent, profile: profile, root: root)
    exchange = AccountExchange(channel: channel)
    let completion = Completion()
    self.completion = completion
    DispatchQueue.global(qos: .userInitiated).async {
      selector.withUnsafeBytes { bytes in
        ekdys_ios_account_run(socket, operation.rawValue, bytes.bindMemory(to: UInt8.self).baseAddress,
                              bytes.count, Unmanaged.passUnretained(completion).toOpaque()) { context, error, count in
          let completion = Unmanaged<Completion>.fromOpaque(context!).takeUnretainedValue()
          let code = error.map { String(decoding: UnsafeBufferPointer(start: $0, count: count), as: UTF8.self) }
          completion.finish(code)
        }
      }
    }
    do {
      try channel.initialize(root)
    } catch {
      channel.cancel()
      _ = completion.wait()
      throw error
    }
  }

  func authenticate(_ endpoint: AccountEndpoint, user: String, credential: [String: String])
    -> (user: String, value: [String: Any])? {
    let request = [
      "user": user, "profile": endpoint.profile, "connectionSha256": endpoint.digest,
    ].merging(credential) { first, _ in first }
    if endpoint.administrator {
      guard var status = management(endpoint, request: request.merging(["action": "status"]) { first, _ in first }),
            let subject = AccountManagement.authenticatedUser(user, status: &status) else { return nil }
      return (subject, ["id": subject, "role": "administrator", "status": status])
    }
    var identity = endpoint.identity
    if AccountExchange.validSubject(user) { identity["id"] = user }
    do {
      let reply = try exchange.accountRequest(request, sequence: 0, state: "logged-in", identity: identity)
      return (reply.id, ["id": reply.id, "traffic": reply.traffic])
    } catch {
      cancel()
      _ = wait()
      return nil
    }
  }

  // The in-process peer owns one management operation and checks final delivery before exiting.
  func management(_ endpoint: AccountEndpoint, request: [String: Any],
                  submitting: (() -> Void)? = nil) -> [String: Any]? {
    let receipt = try? exchange.management(request, authority: endpoint.authority,
                                          deployment: endpoint.deployment, submitting: submitting)
    if receipt == nil { cancel() }
    return wait() == nil ? receipt : nil
  }

  var running: Bool { completion.running }
  func observeExit(_ observer: @escaping () -> Void) { completion.observe(observer) }
  func cancel() { channel.cancel() }
  func wait() -> String? { completion.wait() }
  deinit { channel.cancel() }
}

private final class Completion: @unchecked Sendable {
  private let condition = NSCondition()
  private var finished = false
  private var error: String?
  private var observer: (() -> Void)?

  var running: Bool { condition.withLock { !finished } }

  func observe(_ callback: @escaping () -> Void) {
    let ended = condition.withLock {
      if !finished { observer = callback }
      return finished
    }
    if ended { callback() }
  }

  func finish(_ code: String?) {
    condition.lock()
    error = code
    finished = true
    let callback = observer
    observer = nil
    condition.broadcast()
    condition.unlock()
    callback?()
  }

  func wait() -> String? {
    condition.lock()
    defer { condition.unlock() }
    while !finished { condition.wait() }
    return error
  }
}
