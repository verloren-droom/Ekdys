import AVFoundation
import Flutter
import UIKit
import XCTest
@testable import Ekdys

final class RunnerTests: XCTestCase {
  @MainActor
  func testReviewRequiresCurrentSelectionAndRevision() async throws {
    let access = ReviewedDocumentAccess()
    let file = FileManager.default.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    defer {
      access.close()
      try? FileManager.default.removeItem(at: file)
    }
    func call(_ method: String, _ args: Any? = nil, select: URL? = nil) async -> Any? {
      await withCheckedContinuation { continuation in
        access.handle(FlutterMethodCall(methodName: method, arguments: args), result: {
          continuation.resume(returning: $0)
        }) { selected in
          selected(select)
          return true
        }
      }
    }
    let cancelled = await call("chooseReviewedDocument")
    XCTAssertNil(cancelled)
    let original = Data("base".utf8)
    try original.write(to: file)
    let opened = await call("chooseReviewedDocument", select: file)
    let snapshot = try XCTUnwrap(opened as? [String: Any])
    let token = try XCTUnwrap(snapshot["token"] as? String)
    let revision = try XCTUnwrap(snapshot["revision"] as? String)
    XCTAssertEqual((snapshot["data"] as? FlutterStandardTypedData)?.data, original)
    var fields: [String: Any] = ["token": token, "revision": revision,
                                 "data": FlutterStandardTypedData(bytes: Data([0xff]))]
    let invalid = await call("saveReviewedDocument", fields)
    XCTAssertEqual((invalid as? FlutterError)?.code, "document_unavailable")
    XCTAssertEqual(try Data(contentsOf: file), original)
    let edited = Data("edited".utf8)
    fields["data"] = FlutterStandardTypedData(bytes: edited)
    let saved = await call("saveReviewedDocument", fields)
    fields["revision"] = try XCTUnwrap(saved as? String)
    XCTAssertEqual(try Data(contentsOf: file), edited)
    try original.write(to: file)
    let stale = await call("saveReviewedDocument", fields)
    XCTAssertEqual((stale as? FlutterError)?.code, "document_changed")
    _ = await call("releaseReviewedDocument", token)
    let retired = await call("saveReviewedDocument", fields)
    XCTAssertEqual((retired as? FlutterError)?.code, "document_unavailable")
    XCTAssertEqual(try Data(contentsOf: file), original)
  }

  func testFileExportPreservesExistingFilesAndRejectsPaths() throws {
    for name in ["", ".", "..", ".hidden", "dir/file", "a\\b", "a:b", "a\n", String(repeating: "文", count: 22)] {
      XCTAssertFalse(AttachmentPayload.validName(name))
    }
    let name = "server-login.json"
    XCTAssertTrue(AttachmentPayload.validName(name))
    let files = FileManager.default
    let folder = files.temporaryDirectory.appendingPathComponent(UUID().uuidString)
    try files.createDirectory(at: folder, withIntermediateDirectories: false)
    defer { try? files.removeItem(at: folder) }
    let file = folder.appendingPathComponent(name)
    try AttachmentExport.createCopy(at: file) { try Data([1]).write(to: $0, options: .withoutOverwriting) }
    try AttachmentExport.createCopy(at: file) { try Data([2]).write(to: $0, options: .withoutOverwriting) }
    XCTAssertEqual(try Data(contentsOf: file), Data([1]))
    let copies = try files.contentsOfDirectory(at: folder, includingPropertiesForKeys: nil)
      .filter { $0.lastPathComponent != name }
    XCTAssertEqual(copies.count, 1)
    let copy = try XCTUnwrap(copies.first)
    XCTAssertEqual(copy.pathExtension, "json")
    XCTAssertEqual(try Data(contentsOf: copy), Data([2]))
    XCTAssertThrowsError(try AttachmentExport.createCopy(at: file.appendingPathComponent("missing")) {
      try Data([3]).write(to: $0, options: .withoutOverwriting)
    })
  }

  func testNativeAccountTransportCancelsAndAcceptsANewExchange() throws {
    let binding = String(repeating: "a", count: 64)
    for operation in [AccountTransport.Operation.login, .management, .registration] {
      let transport = try AccountTransport(binding: binding, operation: operation)
      let ended = expectation(description: "Rust releases the endpoint")
      transport.observeExit { ended.fulfill() }
      transport.cancel()
      XCTAssertEqual(transport.wait(), "server_channel_failed")
      XCTAssertFalse(transport.running)
      wait(for: [ended], timeout: 1)
    }

    let transport = try AccountTransport(binding: binding, operation: .login)
    XCTAssertThrowsError(try transport.exchange.accountRequest(
      ["broken": true], sequence: 0, state: "logged-in", identity: [:]
    ))
    XCTAssertEqual(transport.wait(), "server_request_invalid")
    var alreadyEnded = false
    transport.observeExit { alreadyEnded = true }
    XCTAssertTrue(alreadyEnded)
  }

  func testAdministratorRouteIsBoundToTheDiscoveredServer() throws {
    var fields = ["origin": "https://example.test:443", "account_authority": String(repeating: "a", count: 64),
                  "account_deployment": String(repeating: "b", count: 64), "certificate": "pinned"]
    func profile() throws -> String {
      String(decoding: try JSONSerialization.data(withJSONObject: fields), as: UTF8.self)
    }
    let account = try XCTUnwrap(AccountEndpoint(profile: profile(), digest: String(repeating: "d", count: 64)))
    fields["origin"] = "https://example.test:444"
    fields["account_authority"] = String(repeating: "c", count: 64)
    fields["account_role"] = "administrator"
    func route() throws -> AdministratorRoute? {
      AdministratorRoute([
        "profile": try profile(), "digest": String(repeating: "e", count: 64),
        "selectors": ["1a86f7f44fcca23614339d2d7c00f3e8e56c702142a75e184325fc1d7b9a8c62"],
      ], from: account)
    }
    let selected = try XCTUnwrap(route())
    XCTAssertTrue(selected.matches("Admin@EXAMPLE.test"))
    XCTAssertFalse(selected.matches("admin@example.test"))
    for (key, value) in ["origin": "https://other.test:444", "certificate": "other",
                         "account_deployment": String(repeating: "f", count: 64), "account_role": "ordinary"] {
      let original = fields.updateValue(value, forKey: key)
      XCTAssertNil(try route())
      fields[key] = original
    }
  }

  func testAdministratorLoginRequiresAuthenticatedIdentityAndStatus() {
    let user = "user:" + String(repeating: "1", count: 32)
    var status: [String: Any] = ["state": "ready", "generation": 1]
    XCTAssertNil(AccountManagement.authenticatedUser("Admin@example.test", status: &status))
    status["accountId"] = user
    XCTAssertEqual(AccountManagement.authenticatedUser("Admin@example.test", status: &status), user)
    XCTAssertNil(status["accountId"])
    status["state"] = "rejected"
    XCTAssertNil(AccountManagement.authenticatedUser(user, status: &status))
    XCTAssertTrue(AccountManagement.validAction(["registration": ["operation": "get-mail-domains"]]))
    XCTAssertFalse(AccountManagement.validAction(["registration": ["operation": "get-mail-domains", "extra": true]]))
  }

  func testFailedManagementReleasesTransport() throws {
    let binding = String(repeating: "d", count: 64)
    let profile = ["origin": "https://example.test:443", "account_authority": String(repeating: "a", count: 64),
                   "account_deployment": String(repeating: "b", count: 64), "account_role": "administrator"]
    let json = String(decoding: try JSONSerialization.data(withJSONObject: profile), as: UTF8.self)
    let endpoint = try XCTUnwrap(AccountEndpoint(profile: json, digest: binding))
    for _ in 0..<3 {
      let link = try AccountTransport(binding: binding, operation: .management)
      XCTAssertNil(link.authenticate(endpoint, user: "invalid", credential: [:]))
      XCTAssertFalse(link.running)
      XCTAssertNotNil(link.wait())
    }
  }

  @MainActor
  func testNativeAccountChannelAdvertisesOnlyConnectedFlows() async throws {
    let accounts = try XCTUnwrap((UIApplication.shared.delegate as? AppDelegate)?.accounts)
    func call(_ method: String, _ args: Any? = nil) async -> Any? {
      await withCheckedContinuation { continuation in
        accounts.handle(FlutterMethodCall(methodName: method, arguments: args)) {
          continuation.resume(returning: $0)
        }
      }
    }
    let capabilities = await call("capabilities")
    XCTAssertEqual(capabilities as? [String], ["ordinarySignIn", "accountEmail", "administratorSignIn"])
    for method in ["signIn", "resume", "signInAdministrator", "resumeAdministrator",
                   "manageAdministrator", "signOut", "changePassword", "checkSession"] {
      let response = await call(method)
      XCTAssertEqual((response as? FlutterError)?.code, "account_connection_failed")
    }
    let cancelled = await call("cancel")
    XCTAssertNil(cancelled)
  }

  @MainActor
  func testNativeServerProfileRejectsMalformedInput() async throws {
    let profiles = try XCTUnwrap((UIApplication.shared.delegate as? AppDelegate)?.serverProfiles)
    func call(_ method: String, _ args: Any? = nil) async -> Any? {
      await withCheckedContinuation { continuation in
        profiles.handle(FlutterMethodCall(methodName: method, arguments: args)) {
          continuation.resume(returning: $0)
        }
      }
    }
    let available = await call("available")
    XCTAssertEqual(available as? Bool, true)
    let request: [String: Any] = [
      "request": 2,
      "profile": FlutterStandardTypedData(bytes: Data("{}{}".utf8)),
      "discoverServices": false,
    ]
    let missing = await call("inspect")
    XCTAssertEqual((missing as? FlutterError)?.code, "server_request_invalid")
    for id: Any? in [nil, false, true, 0, -1, 1.0, "2"] {
      let value = await call("cancel", id)
      XCTAssertEqual((value as? FlutterError)?.code, "server_request_invalid")
    }
    for id in [1, 2] {
      // Both messages run on the main thread before the worker can deliver its reply.
      let code: String? = await withCheckedContinuation { continuation in
        profiles.handle(FlutterMethodCall(methodName: "inspect", arguments: request)) {
          continuation.resume(returning: ($0 as? FlutterError)?.code)
        }
        profiles.handle(FlutterMethodCall(methodName: "cancel", arguments: id)) {
          XCTAssertNil($0)
        }
      }
      XCTAssertEqual(code, id == 2 ? "gui_request_cancelled" : "server_request_invalid")
    }
  }

  @MainActor
  func testAttachmentClipboardKeepsOneBoundedLocalItem() throws {
    let board = UIPasteboard.withUniqueName()
    defer { UIPasteboard.remove(withName: board.name) }
    let data = Data([0, 255, 1])
    let name = "报告.pdf"
    let payload = try XCTUnwrap(AttachmentPayload(bytes: data, name: name))
    payload.copy(to: board)
    let saved = try XCTUnwrap(AttachmentPayload.paste(from: board) as? [String: Any])
    XCTAssertEqual(saved["name"] as? String, name)
    XCTAssertEqual((saved["bytes"] as? FlutterStandardTypedData)?.data, data)
    XCTAssertEqual(DevicePlatform.clipboard("client.clipboard.read", text: nil, board: board).0, "unavailable")
    board.string = "plain text"
    XCTAssertNil(AttachmentPayload.paste(from: board))
    let item = [AttachmentPayload.dataType: data]
    board.items = [item, item]
    XCTAssertNil(AttachmentPayload.paste(from: board))
    board.items = [[AttachmentPayload.dataType: data, AttachmentPayload.nameType: Data("../x".utf8)]]
    XCTAssertTrue(AttachmentPayload.paste(from: board) is FlutterError)
    XCTAssertNil(AttachmentPayload(bytes: Data(), name: nil))
    XCTAssertNil(AttachmentPayload(bytes: Data(count: AttachmentPayload.maximumBytes + 1), name: nil))
    XCTAssertNotNil(AttachmentPayload(bytes: Data(count: AttachmentPayload.maximumBytes), name: nil))
  }

  @MainActor
  func testLocalClipboard() throws {
    let board = UIPasteboard.withUniqueName()
    defer { UIPasteboard.remove(withName: board.name) }
    let text = String(repeating: "好", count: 170) + "ab"
    func read() -> (String, [String: Any]) {
      DevicePlatform.clipboard("client.clipboard.read", text: nil, board: board)
    }
    func write(_ value: String) -> String {
      DevicePlatform.clipboard("client.clipboard.write", text: value, board: board).0
    }
    XCTAssertEqual(write(text), "ok")
    XCTAssertEqual(read().1["text"] as? String, text)
    XCTAssertEqual(write(text + "c"), "failed")
    XCTAssertEqual(read().1["text"] as? String, text)
    board.items = [["public.url": URL(string: "https://example.invalid")!]]
    XCTAssertEqual(read().0, "unavailable")
    board.items = []
    XCTAssertTrue(read().1["text"] is NSNull)
  }

  func testTagAcceptsOnlyBoundedUTF8Text() {
    let header = Data([2, 101, 110])
    XCTAssertEqual(TagText.decode(header + Data("你好".utf8)), "你好")
    XCTAssertNotNil(TagText.decode(header + Data(repeating: 65, count: 256)))
    for invalid in [header, Data([0x82, 101, 110, 65]), header + Data([0xff]),
                    header + Data([0x0a]), header + Data(repeating: 65, count: 257)] {
      XCTAssertNil(TagText.decode(invalid))
    }
  }

  func testAudioConversion() throws {
    let format = try XCTUnwrap(AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2))
    let buffer = try XCTUnwrap(AVAudioPCMBuffer(pcmFormat: format, frameCapacity: 960))
    buffer.frameLength = 960
    for ch in 0..<2 {
      for index in 0..<960 { buffer.floatChannelData![ch][index] = 0 }
    }
    let pcm = DevicePCM()
    var data = Data()
    for _ in 0..<60 where data.count < 8000 {
      data.append(try XCTUnwrap(pcm.convert(buffer, remaining: 8000 - data.count)))
    }
    XCTAssertEqual(data, Data(repeating: 128, count: 8000))
  }

  #if targetEnvironment(simulator)
  @MainActor
  func testSimulatorCapabilitiesAndForegroundGuards() async throws {
    let access = try XCTUnwrap((UIApplication.shared.delegate as? AppDelegate)?.devices)
    func call(_ method: String, _ args: Any) async -> Any? {
      await withCheckedContinuation { continuation in
        access.handle(FlutterMethodCall(methodName: method, arguments: args)) { continuation.resume(returning: $0) }
      }
    }
    let notifications = await call("available", "client.notification.show")
    XCTAssertEqual(notifications as? Bool, true)
    let malformed = await call("perform", [
      "request": String(repeating: "a", count: 32),
      "capability": "client.notification.show", "timeoutMs": 1000,
      "notification": ["missing body"],
    ] as [String: Any]) as? [String: String]
    XCTAssertEqual(malformed, ["status": "failed"])
    for op in ["bluetooth.scan", "camera.capture", "microphone.record", "nfc.read", "haptics.pulse"] {
      let available = await call("available", "client." + op)
      XCTAssertEqual(available as? Bool, false)
    }
    let args: [String: Any] = ["request": String(repeating: "a", count: 32),
                               "capability": "client.clipboard.read", "timeoutMs": 1000]
    XCTAssertTrue(DevicePlatform.foreground)
    let permission = await call("authorize", args) as? [String: String]
    XCTAssertEqual(permission, ["status": "authorized"])
    var expired = args
    expired["timeoutMs"] = 0
    let rejected = await call("perform", expired) as? [String: String]
    XCTAssertEqual(rejected, ["status": "unavailable"])
  }

  // Requires simctl to supply the synthetic coordinates and an isolated simulator.
  @MainActor
  func testSimulatedLocation() async throws {
    guard ProcessInfo.processInfo.environment["EKDYS_TEST_LOCATION"] == "1" else {
      throw XCTSkip("Requires the dedicated simulator location fixture")
    }
    let access = try XCTUnwrap((UIApplication.shared.delegate as? AppDelegate)?.devices)
    let args: [String: Any] = ["request": String(repeating: "b", count: 32),
                               "capability": "client.location.approximate", "timeoutMs": 12000]
    func status(_ method: String) async -> [String: Any]? {
      await withCheckedContinuation { continuation in
        access.handle(FlutterMethodCall(methodName: method, arguments: args)) {
          continuation.resume(returning: $0 as? [String: Any])
        }
      }
    }
    let permission = await status("authorize")
    XCTAssertEqual(permission?["status"] as? String, "authorized")
    // Cancel before CoreLocation delivers its first asynchronous callback.
    let cancelled = expectation(description: "Only the cancelled reply is delivered")
    access.handle(FlutterMethodCall(methodName: "perform", arguments: args)) { value in
      XCTAssertEqual(value as? [String: String], ["status": "cancelled"])
      cancelled.fulfill()
    }
    access.handle(FlutterMethodCall(methodName: "cancel", arguments: args["request"])) { _ in }
    await fulfillment(of: [cancelled], timeout: 2)
    let result = await status("perform")
    XCTAssertEqual(result?["status"] as? String, "ok")
    XCTAssertEqual(result?["latitudeTenths"] as? Int, 123)
    XCTAssertEqual(result?["longitudeTenths"] as? Int, 456)
  }
  @MainActor
  func testLocationWithoutOSPermission() async throws {
    guard ProcessInfo.processInfo.environment["EKDYS_TEST_DENIED_LOCATION"] == "1" else {
      throw XCTSkip("Requires a simulator with location permission revoked")
    }
    let access = try XCTUnwrap((UIApplication.shared.delegate as? AppDelegate)?.devices)
    let args: [String: Any] = ["request": String(repeating: "c", count: 32),
                               "capability": "client.location.approximate", "timeoutMs": 1000]
    let result: Any? = await withCheckedContinuation { continuation in
      access.handle(FlutterMethodCall(methodName: "perform", arguments: args)) {
        continuation.resume(returning: $0)
      }
    }
    XCTAssertEqual(result as? [String: String], ["status": "denied"])
  }
  #endif
}
