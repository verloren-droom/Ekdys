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
