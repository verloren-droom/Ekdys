import Cocoa
import FlutterMacOS
import Testing
import Darwin
@testable import Ekdys

@MainActor
struct RunnerTests {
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
        if item.representedObject as? String == id { return item }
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
      #expect(account.menu?.supermenu === menu)
      #expect(!account.keyEquivalent.isEmpty)
      if account.representedObject as? String == "signOut" {
        #expect(action("switchAccount", in: menu)?.menu === account.menu)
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
    window.performClose(nil)
    try await waitUntil("ready to quit from tray") { window.contentViewController == nil }
    await withCheckedContinuation { continuation in
      window.finishTray { continuation.resume() }
    }
    #expect(window.pluginRuntime.processID == nil)
    #expect(kill(cli, 0) == -1 && errno == ESRCH)
  }
}
