import Cocoa
import FlutterMacOS
import Testing
import Darwin
@testable import Ekdys

private final class DeviceMessenger: NSObject, FlutterBinaryMessenger {
  func send(onChannel channel: String, message: Data?) {}
  func send(onChannel channel: String, message: Data?, binaryReply callback: FlutterBinaryReply?) {}
  func setMessageHandlerOnChannel(_ channel: String, binaryMessageHandler handler: FlutterBinaryMessageHandler?)
    -> FlutterBinaryMessengerConnection { 1 }
  func cleanUpConnection(_ connection: FlutterBinaryMessengerConnection) {}
}

@MainActor
struct RunnerTests {
  @Test func passiveNotificationsSurviveWindowChangesButRespectCancellation() throws {
    let events = NotificationCenter()
    var pending: ((String) -> Void)?
    var results: [String] = []
    let devices = DeviceAccess(messenger: DeviceMessenger(), notifications: events) { _, _, _, reply in
      pending = reply
    }
    defer { devices.close() }
    let request = String(repeating: "a", count: 32)
    func start() throws -> (String) -> Void {
      pending = nil
      let call = FlutterMethodCall(methodName: "perform", arguments: [
        "request": request, "capability": "client.notification.show",
        "timeoutMs": 1000, "passive": true, "notification": ["title", "body"],
      ])
      devices.handle(call) { results.append(($0 as? [String: String])?["status"] ?? "invalid") }
      return try #require(pending)
    }

    let first = try start()
    events.post(name: DevicePlatform.resigned, object: nil)
    events.post(name: DevicePlatform.didHide, object: nil)
    #expect(results.isEmpty)
    first("ok")
    let second = try start()
    devices.handle(FlutterMethodCall(methodName: "cancel", arguments: request)) { _ in }
    let third = try start()
    second("ok")
    #expect(results == ["ok", "unknown"])
    devices.close()
    third("ok")
    #expect(results == ["ok", "unknown", "unknown"])
  }

  @Test func closingAnEngineRevokesOnlyItsOwnFileSelections() async throws {
    let url = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    let original = Data([11, 12])
    try original.write(to: url, options: .withoutOverwriting)
    defer { try? FileManager.default.removeItem(at: url) }
    let sources = AttachmentSources()
    defer { sources.close() }
    func select() async throws -> Int64 {
      let token: Int64? = await withCheckedContinuation { reply in
        sources.select([url]) { files in reply.resume(returning: files.first?["source"] as? Int64) }
      }
      return try #require(token)
    }
    func read(_ token: Int64) async -> Any? {
      await withCheckedContinuation { reply in
        let call = FlutterMethodCall(methodName: "readAttachmentSource", arguments: [token, Int64(2)])
        _ = sources.handle(call) { reply.resume(returning: $0) }
      }
    }
    let retired = try await select()
    sources.close()
    let current = try await select()
    #expect(retired != current)
    sources.release([retired])
    let oldReply = await read(retired)
    #expect((oldReply as? FlutterError)?.code == "attachment_read_failed")
    let newReply = await read(current)
    #expect((newReply as? FlutterStandardTypedData)?.data == original)
  }

  @Test func pluginInputsReadOnlyTheSelectedFilesAndReleaseTheirGrants() async throws {
    let files = FileManager.default
    let root = files.temporaryDirectory.appendingPathComponent(UUID().uuidString, isDirectory: true)
    try files.createDirectory(at: root, withIntermediateDirectories: false)
    defer { try? files.removeItem(at: root) }
    let manifest = Data(#"{"main":"plugin.js","resources":[{}]}"#.utf8)
    try manifest.write(to: root.appendingPathComponent("plugin.json"))
    let script = root.appendingPathComponent("plugin.js")
    try Data([42]).write(to: script)
    let part = root.appendingPathComponent("resources-0.bin")
    let archive = root.appendingPathComponent("bundle.tgz")
    try Data([1, 2, 3, 4]).write(to: part)
    try Data([7, 8, 9]).write(to: archive)
    let inputs = PluginInputs()
    defer { inputs.close() }
    func select(_ url: URL) async -> Int64? {
      await withCheckedContinuation { reply in
        inputs.select(url, directory: url.hasDirectoryPath) { result, _ in
          reply.resume(returning: result?["pluginInput"] as? Int64)
        }
      }
    }
    func read(_ fields: [Int64]) async -> Data? {
      await withCheckedContinuation { reply in
        let call = FlutterMethodCall(methodName: "readPluginInput", arguments: fields)
        _ = inputs.handle(call) { reply.resume(returning: ($0 as? FlutterStandardTypedData)?.data) }
      }
    }
    let package = try #require(await select(root))
    let standalone = try #require(await select(archive))
    #expect(await read([package, 0, 4, 0, 2]) == Data([1, 2]))
    try Data([5, 6, 7, 8]).write(to: part, options: .atomic)
    #expect(await read([package, 0, 4, 2, 2]) == Data([3, 4]))
    // Reading the last byte retired the original descriptor.
    #expect(await read([package, 0, 4, 1, 2]) == Data([6, 7]))
    #expect(await read([package, 0, 3, 0, 2]) == nil)
    #expect(await read([package, 0, 4, 3, 2]) == nil)
    #expect(await read([package, -1, 3, 0, 1]) == nil)
    #expect(await read([standalone, 0, 4, 0, 1]) == nil)
    try files.removeItem(at: part)
    try files.createSymbolicLink(at: part, withDestinationURL: archive)
    #expect(await read([package, 0, 3, 0, 1]) == nil)
    try files.removeItem(at: script)
    try files.createSymbolicLink(at: script, withDestinationURL: archive)
    #expect(await select(root) == nil)
    inputs.release(package)
    inputs.release(package)
    #expect(await read([package, 0, 4, 0, 1]) == nil)
    try files.removeItem(at: archive)
    try Data([0, 0, 0]).write(to: archive)
    #expect(await read([standalone, -1, 3, 0, 3]) == Data([7, 8, 9]))
    inputs.close()
    #expect(await read([standalone, -1, 3, 0, 3]) == nil)
    #expect(await select(archive) == nil)
  }

  @Test func windowCloseReleasesFlutterAndCanReopen() async throws {
    let app = NSApplication.shared
    let delegate = try #require(app.delegate as? FlutterAppDelegate)
    let window = try #require(delegate.mainFlutterWindow as? MainFlutterWindow)
    func waitUntil(_ description: String, _ condition: () -> Bool) async throws {
      for _ in 0..<500 {
        if condition() { return }
        try await Task.sleep(nanoseconds: 20_000_000)
      }
      try #require(condition(), Comment(rawValue: description))
    }

    try await waitUntil("initial window and tray") { window.isVisible && window.interfaceReady }
    try await waitUntil("bundled CLI launched") { window.pluginRuntime.processID != nil }
    let cli = try #require(window.pluginRuntime.processID)
    func action(_ id: String, in menu: NSMenu) -> NSMenuItem? {
      for item in menu.items {
        if let token = item.representedObject as? String,
           token == id || token.hasPrefix(id + ":") { return item }
        if let submenu = item.submenu, let match = action(id, in: submenu) { return match }
      }
      return nil
    }
    func residentMemory() throws -> UInt64 {
      var stats = mach_task_basic_info()
      var count = mach_msg_type_number_t(MemoryLayout<mach_task_basic_info>.size / MemoryLayout<integer_t>.size)
      let result = withUnsafeMutablePointer(to: &stats) { pointer in
        pointer.withMemoryRebound(to: integer_t.self, capacity: Int(count)) {
          task_info(mach_task_self_, task_flavor_t(MACH_TASK_BASIC_INFO), $0, &count)
        }
      }
      try #require(result == KERN_SUCCESS)
      return UInt64(stats.resident_size)
    }

    var sequence = 0
    for cycle in 1...3 {
      let lease = window.pluginRuntime.lease
      #expect(lease > 0)
      weak var engine = (window.contentViewController as? FlutterViewController)?.engine
      try #require(engine != nil)
      window.orderOut(nil)
      try await Task.sleep(nanoseconds: 300_000_000)
      let hidden = try residentMemory()
      try #require(engine != nil)
      window.showFromTray()
      let menu = try #require(window.tray?.menu)
      let account = try #require(action("signIn", in: menu) ?? action("signOut", in: menu))
      let accountId = try #require(account.representedObject as? String)
      #expect(accountId.contains(":"))
      #expect(account.menu?.supermenu === menu)
      #expect(!account.keyEquivalent.isEmpty)
      if accountId.hasPrefix("signOut:") {
        let change = try #require(action("switchAccount", in: menu))
        #expect(change.menu === account.menu)
        #expect(change.representedObject as? String == "switchAccount:" + accountId.dropFirst("signOut:".count))
      } else {
        #expect(action("switchAccount", in: menu) == nil)
      }
      let plugins = try #require(action("plugins", in: menu))
      #expect(!plugins.keyEquivalent.isEmpty)
      window.performClose(nil)
      try await waitUntil("window detached in cycle \(cycle)") { !window.isVisible && window.contentViewController == nil }
      try await waitUntil("engine released in cycle \(cycle)") { engine == nil }
      #expect(window.tray?.menu === menu)
      #expect(window.pluginRuntime.processID == cli)
      #expect(window.pluginRuntime.lease == lease)
      #expect(kill(cli, 0) == 0)
      let parked = try #require(window.pluginRuntime.parkedSequence)
      // Reopening refreshes the library through the original sequenced pipe.
      #expect(parked > sequence)
      sequence = parked
      try await Task.sleep(nanoseconds: 300_000_000)
      let resident = try residentMemory()
      let start = DispatchTime.now()
      if cycle == 2 {
        let selector = try #require(plugins.action)
        #expect(app.sendAction(selector, to: plugins.target, from: plugins))
      } else {
        #expect(app.delegate?.applicationShouldHandleReopen?(app, hasVisibleWindows: false) == true)
      }
      try await waitUntil("window and tray ready in cycle \(cycle)") { window.isVisible && window.interfaceReady }
      try await waitUntil("new CLI attachment in cycle \(cycle)") {
        window.pluginRuntime.lease > lease && window.pluginRuntime.parkedSequence == nil
      }
      #expect(window.pluginRuntime.processID == cli)
      let elapsed = (DispatchTime.now().uptimeNanoseconds - start.uptimeNanoseconds) / 1_000_000
      print("EKDYS_TRAY_SAMPLE \(cycle) hidden=\(hidden) tray=\(resident) reopen_ms=\(elapsed)")
      #expect(delegate.mainFlutterWindow === window)
    }
    try await waitUntil("last reopen attached the CLI") {
      window.pluginRuntime.processID == cli && window.pluginRuntime.parkedSequence == nil
    }
    try await Task.sleep(nanoseconds: 300_000_000)
    // Reopening in the same turn as an idle handoff must keep the live engine.
    let activeEngine = try #require((window.contentViewController as? FlutterViewController)?.engine)
    let previousLease = window.pluginRuntime.lease
    window.orderOut(nil)
    window.suspendHidden()
    window.showFromTray()
    try await waitUntil("reopen interrupted the idle handoff") {
      window.isVisible && window.interfaceReady && window.pluginRuntime.lease > previousLease &&
        window.pluginRuntime.parkedSequence == nil
    }
    #expect((window.contentViewController as? FlutterViewController)?.engine === activeEngine)
    #expect(window.pluginRuntime.processID == cli)
    try await Task.sleep(nanoseconds: 300_000_000)
    window.performClose(nil)
    try await waitUntil("ready to quit from tray") { window.contentViewController == nil }
    await withCheckedContinuation { continuation in
      window.finishTray { continuation.resume() }
    }
    #expect(window.pluginRuntime.processID == nil)
    #expect(kill(cli, 0) == -1 && errno == ESRCH)
  }
}
