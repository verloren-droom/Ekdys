import Darwin
import FlutterMacOS
import Foundation

/// Owns the CLI for the lifetime of the native application. Flutter borrows
/// its public pipes. Approval custody uses a separate private socket.
final class PluginRuntime {
  private struct Checkpoint {
    let sequence: Int
    let hello: [String: Any]
  }

  private final class Child {
    let process: Process
    let root: String
    let input: FileHandle
    let output: FileHandle
    var operations = 0
    var checkpoint: Checkpoint?
    var waiting: FlutterResult?

    func endWait(_ status: Int?) {
      let reply = waiting
      waiting = nil
      reply?(status)
    }

    init(_ process: Process, root: String, input: FileHandle, output: FileHandle) {
      self.process = process
      self.root = root
      self.input = input
      self.output = output
    }
  }

  private var child: Child?
  private(set) var lease: Int64 = 0
  private var channel: FlutterMethodChannel?
  private let writes = DispatchQueue(label: "app.ekdys.plugin-runtime.write")
  private let reads = DispatchQueue(label: "app.ekdys.plugin-runtime.read")
  private var finishing: (() -> Void)?

  var processID: Int32? {
    guard let child, child.process.isRunning else { return nil }
    return child.process.processIdentifier
  }

  var parkedSequence: Int? { child?.checkpoint?.sequence }

  var canDetach: Bool {
    guard let child else { return true }
    return child.operations == 0 && (!child.process.isRunning || child.checkpoint != nil)
  }

  func attach(_ messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "app.ekdys/plugin-runtime", binaryMessenger: messenger)
    self.channel = channel
    channel.setMethodCallHandler { [weak self, weak channel] call, reply in
      guard let self, let channel, self.channel === channel else { return }
      self.handle(call, reply, channel: channel)
    }
  }

  func detach() {
    channel?.setMethodCallHandler(nil)
    channel = nil
    child?.waiting = nil
  }

  func finish(_ completion: @escaping () -> Void) {
    detach()
    guard let child, child.process.isRunning else {
      child = nil
      completion()
      return
    }
    finishing = completion
    writes.async { try? child.input.close() }
    DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self, weak child] in
      guard let self, let child, self.child === child, child.process.isRunning else { return }
      child.process.terminate()
      DispatchQueue.main.asyncAfter(deadline: .now() + 1) { [weak self, weak child] in
        guard let self, let child, self.child === child, child.process.isRunning else { return }
        Darwin.kill(child.process.processIdentifier, SIGKILL)
      }
    }
  }

  private func launch(root: String, reply: @escaping FlutterResult) {
    guard let executable = bundledExecutable
    else { reply(Self.unavailable); return }
    let keeper: FileHandle?
    do {
      keeper = try ApprovalCustody.channel(library: root)
    } catch {
      reply(FlutterError(code: "gui_permission_state_unavailable", message: nil, details: nil))
      return
    }
    defer { try? keeper?.close() }
    let process = Process()
    let input = Pipe(), output = Pipe()
    let child = Child(process, root: root, input: input.fileHandleForWriting, output: output.fileHandleForReading)
    process.executableURL = executable
    process.environment = ["LANG": "en_US.UTF-8"]
    process.arguments = ["gui", root] + (keeper == nil ? [] : ["--protected-approvals"])
    process.standardInput = input
    process.standardOutput = output
    process.standardError = keeper ?? FileHandle.nullDevice
    process.terminationHandler = { [weak self, weak child] process in
      DispatchQueue.main.async {
        guard let child else { return }
        child.checkpoint = nil
        child.endWait(Int(process.terminationStatus))
        guard let self, self.child === child else { return }
        let completion = self.finishing
        self.finishing = nil
        if let completion {
          self.child = nil
          completion()
        }
      }
    }
    do {
      try process.run()
      self.child = child
      lease += 1
      reply([Int(process.processIdentifier), lease] as [Any])
    } catch {
      reply(Self.unavailable)
    }
  }

  private static var unavailable: FlutterError {
    FlutterError(code: "gui_runtime_unavailable", message: nil, details: nil)
  }

  private var bundledExecutable: URL? {
    guard let directory = Bundle.main.executableURL?.deletingLastPathComponent() else { return nil }
    let cli = directory.appendingPathComponent("ekdys-cli")
    let worker = directory.appendingPathComponent("ekdys-worker")
    guard FileManager.default.isExecutableFile(atPath: cli.path),
          FileManager.default.isExecutableFile(atPath: worker.path) else { return nil }
    return cli
  }

  private func handle(_ call: FlutterMethodCall, _ reply: @escaping FlutterResult,
                      channel: FlutterMethodChannel) {
    if call.method == "launchInfo" {
      guard let executable = bundledExecutable else { reply(Self.unavailable); return }
      reply([executable.path, "resumable"])
      return
    }
    if call.method == "attach" {
      guard let root = call.arguments as? String, lease < Int64.max else { reply(Self.unavailable); return }
      if let child, child.process.isRunning {
        guard child.root == root, let checkpoint = child.checkpoint
        else { reply(Self.unavailable); return }
        child.checkpoint = nil
        lease += 1
        reply([Int(child.process.processIdentifier), lease, checkpoint.sequence, checkpoint.hello])
      } else {
        // An exit can already be observable while its handler is still queued.
        if let child { child.endWait(Int(child.process.terminationStatus)) }
        launch(root: root, reply: reply)
      }
      return
    }
    guard let child, let args = call.arguments as? [Any], args.count == 2,
          args[0] as? Int64 == lease else { reply(Self.unavailable); return }
    let queue: DispatchQueue
    let work: () throws -> Any?
    switch call.method {
    case "park":
      guard child.process.isRunning, child.operations == 0, child.checkpoint == nil,
            let checkpoint = args[1] as? [Any], checkpoint.count == 2,
            let sequence = checkpoint[0] as? Int, (0..<9007199254740991).contains(sequence),
            let hello = checkpoint[1] as? [String: Any], hello.count == 4,
            hello["version"] as? Int == 1,
            let session = hello["session"] as? String, session.utf8.count == 64,
            let version = hello["cliVersion"] as? String, version.utf8.count <= 20,
            let capabilities = hello["capabilities"] as? [String],
            capabilities == ["widget.echo", "plugin.library"] ||
              capabilities == ["widget.echo", "plugin.library", "plugin.approvals"] else {
        reply(false)
        return
      }
      child.checkpoint = Checkpoint(sequence: sequence, hello: hello)
      child.endWait(nil)
      reply(true)
      return
    case "read":
      guard child.checkpoint == nil else { reply(Self.unavailable); return }
      queue = reads
      work = {
        var bytes = [UInt8](repeating: 0, count: 32768)
        var count: Int
        repeat { count = Darwin.read(child.output.fileDescriptor, &bytes, bytes.count) }
        while count < 0 && errno == EINTR
        guard count >= 0 else { throw ApprovalCustody.Failure.unavailable }
        return FlutterStandardTypedData(bytes: Data(bytes.prefix(count)))
      }
    case "write":
      guard child.checkpoint == nil, let data = args[1] as? FlutterStandardTypedData,
            data.data.count <= 2 * 1024 * 1024 else { reply(Self.unavailable); return }
      queue = writes
      work = { try child.input.write(contentsOf: data.data); return nil }
    case "finishInput":
      child.checkpoint = nil
      queue = writes
      work = { try child.input.close(); return nil }
    case "wait":
      guard child.waiting == nil, child.checkpoint == nil else { reply(Self.unavailable); return }
      if child.process.isRunning {
        child.waiting = reply
      } else {
        reply(Int(child.process.terminationStatus))
      }
      return
    case "stop":
      child.checkpoint = nil
      if child.process.isRunning {
        if args[1] as? Bool == true { Darwin.kill(child.process.processIdentifier, SIGKILL) }
        else { child.process.terminate() }
      }
      reply(nil)
      return
    default: reply(FlutterMethodNotImplemented); return
    }
    child.operations += 1
    queue.async { [weak self, weak channel] in
      let result: Any?
      do { result = try work() }
      catch { result = Self.unavailable }
      DispatchQueue.main.async {
        child.operations -= 1
        guard let self, let channel, self.channel === channel else { return }
        reply(self.child === child ? result : Self.unavailable)
      }
    }
  }
}
