import Flutter
import Security
import UIKit

/// Holds the Flutter replies and session selection on the main thread.
/// The serial I/O queue owns account exchanges and Keychain access.
final class AccountLogin {
  private struct Selection {
    let profile: String
    let digest: String
    let authority: String
    let deployment: String
    let origin: String
    let hasRegistration: Bool

    init?(_ fields: [String: Any]) {
      guard let profile = fields["publicProfile"] as? String, profile.utf8.count <= 131072,
            let parsed = (try? JSONSerialization.jsonObject(with: Data(profile.utf8))) as? [String: String],
            let origin = parsed["origin"], origin == fields["origin"] as? String,
            let authority = parsed["account_authority"], AccountChannel.hex(authority, length: 32) != nil,
            let deployment = parsed["account_deployment"], AccountChannel.hex(deployment, length: 32) != nil,
            let digest = fields["connectionSha256"] as? String, AccountChannel.hex(digest, length: 32) != nil
      else { return nil }
      self.profile = profile
      self.digest = digest
      self.authority = authority
      self.deployment = deployment
      self.origin = origin
      hasRegistration = parsed["registration_authority"] != nil && parsed["registration_port"] != nil
    }

    var identity: [String: String] { ["authority": authority, "deployment": deployment] }
  }

  private final class Attempt {
    let id: Int
    let selection: Selection
    let result: FlutterResult
    var transport: AccountTransport?

    init(_ id: Int, selection: Selection, result: @escaping FlutterResult) {
      self.id = id
      self.selection = selection
      self.result = result
    }
  }

  private final class Session {
    let attempt: Int
    let transport: AccountTransport
    let saved: SavedAccount
    let identity: [String: String]
    var sequence = 0
    var busy = false

    init(attempt: Attempt, transport: AccountTransport, saved: SavedAccount) {
      self.attempt = attempt.id
      self.transport = transport
      self.saved = saved
      identity = attempt.selection.identity.merging(["id": saved.user]) { first, _ in first }
    }
  }

  private let channel: FlutterMethodChannel
  private let io = DispatchQueue(label: "app.ekdys.account", qos: .userInitiated)
  private var attempt: Attempt?
  private var session: Session?
  private var form: AccountForm?
  private let registration = AccountRegistration()
  private var emailFlow: AccountEmailFlow?
  private var pendingRegistration: (digest: String, mailbox: String)?
  private var retained: [SavedAccount] = []

  init(messenger: FlutterBinaryMessenger) {
    channel = FlutterMethodChannel(name: "app.ekdys/account", binaryMessenger: messenger)
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self else { result(FlutterMethodNotImplemented); return }
      self.handle(call, result)
    }
  }

  fileprivate static func failure(_ code: String = "account_connection_failed") -> FlutterError {
    FlutterError(code: code, message: nil, details: nil)
  }

  func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    switch call.method {
    case "capabilities":
      result(AccountChannel.protectInput() ? ["ordinarySignIn", "accountEmail"] : [String]())
    case "signIn", "resume":
      begin(call.arguments, restoring: call.method == "resume", result: result)
    case "cancel":
      cancel(result)
    case "signOut":
      command("logout", state: "logged-out", result: result)
    case "checkSession":
      command("whoami", state: "logged-in", result: result)
    case "profile":
      command("profile", state: "profile", result: result)
    case "setNickname":
      guard let name = call.arguments as? String, name.utf8.count <= 128 else { result(Self.failure()); return }
      command("setnickname", state: "nickname", fields: ["nickname": name], result: result)
    case "setAvatar":
      guard let pixels = (call.arguments as? FlutterStandardTypedData)?.data,
            AccountExchange.acceptsAvatar(pixels.count) else { result(Self.failure()); return }
      command("setavatar", state: "avatar-submitted", pixels: pixels, result: result)
    case "withdrawAvatar":
      guard let id = call.arguments as? String, AccountChannel.hex(id, length: 16) != nil
      else { result(Self.failure()); return }
      command("withdrawavatar", state: "avatar-withdrawal", fields: ["submission": id], result: result)
    case "announcement":
      guard let poll = call.arguments as? [String: Any] else { result(Self.failure()); return }
      command("announcement", state: "announcement", fields: ["poll": poll], result: result)
    case "workspace":
      guard let fields = call.arguments as? [String: Any], fields.count == 2,
            let owner = fields["attempt"] as? Int, owner == session?.attempt,
            let request = fields["request"] as? [String: Any]
      else { result(Self.failure()); return }
      command("workspace", state: "workspace", fields: ["request": request], result: result)
    case "changePassword":
      changePassword(call.arguments, result: result)
    case "forgetLogin":
      io.async {
        let removed = SavedAccount.remove()
        DispatchQueue.main.async { result(removed ? nil : Self.failure("account_storage_failed")) }
      }
    case "forgetRecentLogin":
      if let fields = call.arguments as? [String: String], fields.count == 2 {
        retained.removeAll { $0.user == fields["id"] && $0.digest == fields["digest"] }
      }
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func begin(_ raw: Any?, restoring: Bool, result: @escaping FlutterResult) {
    guard attempt == nil, form == nil, session?.busy != true,
          let fields = raw as? [String: Any], let id = fields["attempt"] as? Int, id > 0,
          let selection = Selection(fields),
          let initial = fields["initialAccount"] as? String,
          initial.isEmpty || AccountExchange.validLoginName(initial),
          fields["switchFrom"] as? Int == session?.attempt,
          let labels = Self.labels(fields, keys: [
            "title", "submit", "cancel", "id", "password", "invalidAccount", "invalidPassword", "showInput", "hideInput",
            "register", "forgotPassword",
          ]) else { result(Self.failure()); return }
    let email = fields["emailLabels"] as? [String: String]
    guard fields["emailLabels"] == nil || email.map(AccountRegistration.validLabels) == true
    else { result(Self.failure()); return }
    let candidate = Attempt(id, selection: selection, result: result)
    attempt = candidate

    if restoring {
      io.async {
        let saved = Result { try SavedAccount.read(selection.digest) }
        DispatchQueue.main.async {
          guard self.attempt === candidate else { return }
          switch saved {
          case .success(let item?):
            self.connect(candidate, user: item.user, credential: ["resume": item.token], token: item.token)
          case .success(nil):
            self.finish(candidate, nil)
          case .failure:
            self.channel.invokeMethod("sessionStorageUnavailable", arguments: id)
            self.finish(candidate, nil)
          }
        }
      }
      return
    }

    let present = {
      self.showLogin(candidate, labels: labels.merging(["origin": selection.origin]) { first, _ in first },
                     initial: initial, darkAppearance: fields["darkAppearance"] as? Bool,
                     email: email, mailConfigured: fields["mailConfigured"] as? Bool,
                     approvalRequired: fields["approvalRequired"] as? Bool)
    }
    if let saved = retained.first(where: { $0.user == fields["restoreUser"] as? String && $0.digest == selection.digest }) {
      connect(candidate, user: saved.user, credential: ["resume": saved.token], token: saved.token, onFailure: present)
    } else {
      present()
    }
  }

  private func showLogin(_ candidate: Attempt, labels: [String: String], initial: String, darkAppearance: Bool?,
                         email: [String: String]?, mailConfigured: Bool?, approvalRequired: Bool?) {
    guard let presenter = presenter(), AccountChannel.protectInput() else {
      finish(candidate, Self.failure())
      return
    }
    let view = AccountForm(labels: labels, darkAppearance: darkAppearance)
    let setLogin = { [weak self, weak view, weak candidate] (initial: String) in
      guard let view else { return }
      view.showPage([
        .init(label: labels["id"]!, initial: initial, keyboard: .asciiCapable, contentType: .username),
        .init(label: labels["password"]!, secret: true),
      ], title: labels["submit"]!) { [weak self, weak candidate] values in
        guard let self, let candidate, self.attempt === candidate else { return }
        let user = values[0].trimmingCharacters(in: .whitespacesAndNewlines)
        guard AccountExchange.validLoginName(user) else { self.form?.showError("invalidAccount", field: 0); return }
        guard AccountExchange.validUserPassword(values[1]) else { self.form?.showError("invalidPassword", field: 1); return }
        self.closeForm()
        self.channel.invokeMethod("accountSubmitted", arguments: ["attempt": candidate.id, "id": user])
        let token = SavedAccount.token()
        self.connect(candidate, user: user, credential: ["password": values[1], "remember": token], token: token)
      }
      view.setWorking(false)
    }
    setLogin(initial)
    if let email, candidate.selection.hasRegistration {
      let selection = candidate.selection
      let pending = pendingRegistration.flatMap { $0.digest == selection.digest ? $0.mailbox : nil }
      emailFlow = AccountEmailFlow(
        form: view, labels: labels, email: email, registration: registration, exchange: io,
        profile: selection.profile, digest: selection.digest, deployment: selection.deployment,
        mailConfigured: mailConfigured ?? true, approvalRequired: approvalRequired ?? false,
        initialAccount: initial, pending: pending,
        savePending: { [weak self] mailbox in self?.pendingRegistration = mailbox.map { (selection.digest, $0) } },
        showLogin: setLogin)
    }
    view.onCancel = { [weak self, weak candidate] in
      guard let self, let candidate else { return }
      self.finish(candidate, nil)
    }
    form = view
    presenter.present(view, animated: true)
  }

  private func connect(_ candidate: Attempt, user: String, credential: [String: String], token: String,
                       onFailure: (() -> Void)? = nil) {
    let restoring = credential["resume"] != nil
    let transport: AccountTransport
    do { transport = try AccountTransport(binding: candidate.selection.digest, operation: .login) }
    catch {
      if let onFailure { onFailure() }
      else { finish(candidate, restoring ? nil : Self.failure()) }
      return
    }
    candidate.transport = transport
    let selection = candidate.selection
    let request = [
      "user": user, "profile": selection.profile, "connectionSha256": selection.digest,
    ].merging(credential) { first, _ in first }
    var expected = selection.identity
    if AccountExchange.validSubject(user) { expected["id"] = user }
    let identity = expected
    io.async {
      let reply = try? transport.exchange.accountRequest(request, sequence: 0, state: "logged-in", identity: identity)
      if reply == nil { transport.cancel(); _ = transport.wait() }
      DispatchQueue.main.async {
        guard self.attempt === candidate else { return }
        guard let reply, transport.running else {
          candidate.transport = nil
          if let onFailure { onFailure() }
          else { self.finish(candidate, restoring ? nil : Self.failure()) }
          return
        }
        let saved = SavedAccount(user: reply.id, digest: selection.digest, token: token)
        let active = Session(attempt: candidate, transport: transport, saved: saved)
        self.accept(active)
        if !restoring || onFailure != nil {
          self.io.async {
            let status = saved.save()
            DispatchQueue.main.async {
              if status != errSecSuccess, self.session === active {
                self.channel.invokeMethod("sessionStorageUnavailable", arguments: active.attempt)
              }
            }
          }
        }
        self.finish(candidate, ["id": active.saved.user, "traffic": reply.traffic])
      }
    }
  }

  private func accept(_ active: Session) {
    let previous = session
    session = active
    retained.removeAll { $0.user == active.saved.user && $0.digest == active.saved.digest }
    if let previous {
      previous.transport.cancel()
      io.async { _ = previous.transport.wait() }
      if previous.saved.user != active.saved.user || previous.saved.digest != active.saved.digest {
        retained.insert(previous.saved, at: 0)
        if retained.count > 8 { retained.removeLast() }
      }
    }
    active.transport.observeExit { [weak self, weak active] in
      DispatchQueue.main.async {
        guard let self, let active, !active.busy else { return }
        self.end(active)
      }
    }
  }

  private func command(_ operation: String, state: String, fields: [String: Any] = [:], pixels: Data? = nil,
                       result: @escaping FlutterResult) {
    guard let active = session, !active.busy, attempt == nil, form == nil
    else { result(Self.failure()); return }
    active.busy = true
    active.sequence += 1
    let sequence = active.sequence
    let request = fields.merging(["operation": operation, "sequence": sequence]) { first, _ in first }
    io.async {
      let logout = operation == "logout"
      let storageCleared = !logout || SavedAccount.remove()
      let reply = try? active.transport.exchange.accountRequest(
        request, sequence: sequence, state: state, identity: active.identity, pixels: pixels
      )
      let ending = logout || reply == nil
      // Keep the local peer alive until Rust finishes validating delivery.
      if reply == nil { active.transport.cancel() }
      let closed = ending && active.transport.wait() == nil
      DispatchQueue.main.async {
        guard self.session === active else { result(Self.failure()); return }
        active.busy = false
        if logout { self.retained.removeAll { $0.user == active.saved.user && $0.digest == active.saved.digest } }
        if ending || !active.transport.running { self.end(active) }
        guard storageCleared else { result(Self.failure("account_storage_failed")); return }
        guard let reply, logout ? closed : self.session === active else { result(Self.failure()); return }
        result(reply.flutterValue(for: operation))
      }
    }
  }

  private func changePassword(_ raw: Any?, result: @escaping FlutterResult) {
    guard let active = session, !active.busy, attempt == nil, form == nil,
          let fields = raw as? [String: Any], fields["attempt"] as? Int == active.attempt,
          let labels = Self.labels(fields, keys: [
            "title", "submit", "cancel", "currentPassword", "newPassword", "repeatPassword",
            "invalidPassword", "passwordMismatch", "showInput", "hideInput",
          ]),
          let presenter = presenter() else { result(Self.failure()); return }
    let view = AccountForm(labels: labels,
                           fields: ["currentPassword", "newPassword", "repeatPassword"].map {
                             .init(label: labels[$0]!, secret: true)
                           }, darkAppearance: nil) { [weak self, weak active] values in
      guard let self, let active, self.session === active else { return }
      for index in 0..<2 where !AccountExchange.validUserPassword(values[index]) {
        self.form?.showError("invalidPassword", field: index)
        return
      }
      guard values[1] == values[2] else { self.form?.showError("passwordMismatch", field: 2); return }
      self.closeForm()
      self.replacePassword(active, password: values[0], newPassword: values[1], result: result)
    }
    view.onCancel = { [weak self] in self?.closeForm(); result(nil) }
    form = view
    presenter.present(view, animated: true)
  }

  private func replacePassword(_ active: Session, password: String, newPassword: String,
                               result: @escaping FlutterResult) {
    active.busy = true
    active.sequence += 1
    let sequence = active.sequence
    io.async {
      let reply = try? active.transport.exchange.replacePassword(
        password, newPassword: newPassword, sequence: sequence, identity: active.identity
      )
      let rejected = reply != nil && reply?.password == nil
      var cleared = true
      var confirmed = false
      if !rejected {
        if reply == nil { active.transport.cancel() }
        confirmed = active.transport.wait() == nil && reply?.password != nil
        cleared = SavedAccount.remove()
      }
      let outcome: Any = rejected ? Self.failure("account_password_rejected")
        : !confirmed ? Self.failure("account_password_change_unknown")
        : !cleared ? Self.failure("account_storage_failed") : true
      DispatchQueue.main.async {
        active.busy = false
        guard self.session === active else { result(nil); return }
        if !rejected {
          self.retained.removeAll { $0.user == active.saved.user && $0.digest == active.saved.digest }
        }
        if !rejected || !active.transport.running { self.end(active) }
        result(outcome)
      }
    }
  }

  private func finish(_ candidate: Attempt, _ response: Any?) {
    guard attempt === candidate else { return }
    attempt = nil
    let waitForEmail = emailFlow?.busy == true
    closeForm()
    if waitForEmail {
      io.async { DispatchQueue.main.async { candidate.result(response) } }
    } else {
      candidate.result(response)
    }
  }

  private func end(_ active: Session) {
    guard session === active else { return }
    session = nil
    if attempt == nil { form?.onCancel?() }
    channel.invokeMethod("ended", arguments: active.attempt)
  }

  private func cancel(_ result: @escaping FlutterResult) {
    let transports = [session?.transport, attempt?.transport].compactMap { $0 }
    transports.forEach { $0.cancel() }
    if let attempt { finish(attempt, nil) }
    if let session { end(session) }
    io.async {
      for transport in transports { _ = transport.wait() }
      DispatchQueue.main.async { result(nil) }
    }
  }

  func close() {
    channel.setMethodCallHandler(nil)
    cancel { _ in }
  }

  private func closeForm() {
    emailFlow?.cancel()
    emailFlow = nil
    let closing = form
    form = nil
    closing?.close()
  }

  private func presenter() -> UIViewController? {
    let root = UIApplication.shared.connectedScenes
      .compactMap { $0 as? UIWindowScene }
      .first { $0.activationState == .foregroundActive }?
      .windows.first { $0.isKeyWindow }?.rootViewController
    guard root?.presentedViewController == nil else { return nil }
    return root
  }

  private static func labels(_ fields: [String: Any], keys: [String]) -> [String: String]? {
    var labels: [String: String] = [:]
    for key in keys {
      guard let value = fields[key] as? String, !value.isEmpty, value.utf8.count <= 4096
      else { return nil }
      labels[key] = value
    }
    return labels
  }

  deinit {
    attempt?.transport?.cancel()
    session?.transport.cancel()
  }
}

private extension AccountExchange.Reply {
  func flutterValue(for operation: String) -> Any? {
    switch operation {
    case "profile":
      guard let nickname, let mailbox, let moderation else { return AccountLogin.failure() }
      let image: Any = pixels.map { FlutterStandardTypedData(bytes: $0) as Any } ?? NSNull()
      return ["traffic": traffic, "pixels": image, "nickname": nickname, "mailbox": mailbox, "moderation": moderation]
    case "setavatar":
      return ["traffic": traffic, "published": published as Any? ?? NSNull()]
    case "setnickname", "withdrawavatar":
      guard let accepted else { return AccountLogin.failure() }
      return ["traffic": traffic, "accepted": accepted]
    case "announcement":
      return announcement
    case "workspace":
      guard let workspace, let data = try? JSONSerialization.data(withJSONObject: workspace)
      else { return AccountLogin.failure() }
      return String(decoding: data, as: UTF8.self)
    default:
      return traffic
    }
  }
}
