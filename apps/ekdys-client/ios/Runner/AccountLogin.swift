import Flutter
import Security
import UIKit

/// Holds the Flutter replies and session selection on the main thread.
/// The serial I/O queue owns account exchanges and Keychain access.
final class AccountLogin {
  private final class Attempt {
    let id: Int
    let selection: AccountEndpoint
    let route: AdministratorRoute?
    let result: FlutterResult
    var transport: AccountTransport?

    init(_ id: Int, selection: AccountEndpoint, route: AdministratorRoute?, result: @escaping FlutterResult) {
      self.id = id
      self.selection = selection
      self.route = route
      self.result = result
    }
  }

  private final class Session {
    let attempt: Int
    let endpoint: AccountEndpoint
    var transport: AccountTransport?
    var management: AccountTransport?
    let saved: SavedAccount
    let identity: [String: String]
    var sequence = 0
    var busy = false

    init(attempt: Attempt, endpoint: AccountEndpoint, transport: AccountTransport?, saved: SavedAccount) {
      self.attempt = attempt.id
      self.endpoint = endpoint
      self.transport = transport
      self.saved = saved
      identity = endpoint.identity.merging(["id": saved.user]) { first, _ in first }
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
      result(AccountChannel.protectInput() ? ["ordinarySignIn", "accountEmail", "administratorSignIn"] : [String]())
    case "signIn", "resume", "signInAdministrator", "resumeAdministrator":
      begin(call.arguments, restoring: call.method.hasPrefix("resume"),
            administrator: call.method.hasSuffix("Administrator"), result: result)
    case "manageAdministrator":
      manage(call.arguments, logout: false, result: result)
    case "cancel":
      cancel(result)
    case "signOut":
      if session?.endpoint.administrator == true { manage(call.arguments, logout: true, result: result) }
      else { command("logout", state: "logged-out", result: result) }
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

  private func begin(_ raw: Any?, restoring: Bool, administrator: Bool, result: @escaping FlutterResult) {
    guard attempt == nil, form == nil, session?.busy != true,
          let fields = raw as? [String: Any], let id = fields["attempt"] as? Int, id > 0,
          let profile = fields["publicProfile"] as? String, let digest = fields["connectionSha256"] as? String,
          let selection = AccountEndpoint(profile: profile, digest: digest),
          selection.origin == fields["origin"] as? String, selection.administrator == administrator,
          let initial = fields["initialAccount"] as? String,
          initial.isEmpty || AccountExchange.validLoginName(initial),
          fields["switchFrom"] as? Int == session?.attempt,
          let labels = Self.labels(fields, keys: [
            "title", "submit", "cancel", "id", "password", "invalidAccount", "invalidPassword", "showInput", "hideInput",
            "register", "forgotPassword",
          ]) else { result(Self.failure()); return }
    let email = fields["emailLabels"] as? [String: String]
    let route = fields["management"].flatMap { AdministratorRoute($0, from: selection) }
    guard fields["management"] == nil || (!restoring && route != nil),
          fields["emailLabels"] == nil || (!administrator && email.map(AccountRegistration.validLabels) == true)
    else { result(Self.failure()); return }
    let candidate = Attempt(id, selection: selection, route: route, result: result)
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
    let endpoint: AccountEndpoint
    if !restoring, let route = candidate.route, route.matches(user) {
      endpoint = route.endpoint
    } else {
      endpoint = candidate.selection
    }
    func failed() {
      candidate.transport = nil
      if let onFailure { onFailure() }
      else { finish(candidate, restoring ? nil : Self.failure()) }
    }
    let transport: AccountTransport
    do {
      transport = try AccountTransport(binding: endpoint.digest, operation: endpoint.administrator ? .management : .login)
    } catch { failed(); return }
    candidate.transport = transport
    io.async {
      let reply = transport.authenticate(endpoint, user: user, credential: credential)
      DispatchQueue.main.async {
        guard self.attempt === candidate else { return }
        guard let reply, endpoint.administrator || transport.running else { failed(); return }
        let saved = SavedAccount(user: reply.user, digest: endpoint.digest, token: token)
        let active = Session(attempt: candidate, endpoint: endpoint,
                             transport: endpoint.administrator ? nil : transport, saved: saved)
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
        self.finish(candidate, reply.value)
      }
    }
  }

  private func accept(_ active: Session) {
    let previous = session
    session = active
    retained.removeAll { $0.user == active.saved.user && $0.digest == active.saved.digest }
    if let previous {
      retireConnection(previous)
      if previous.saved.user != active.saved.user || previous.saved.digest != active.saved.digest {
        retained.insert(previous.saved, at: 0)
        if retained.count > 8 { retained.removeLast() }
      }
    }
    active.transport?.observeExit { [weak self, weak active] in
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
    if active.endpoint.administrator {
      guard operation == "workspace", let request = fields["request"] as? [String: Any]
      else { result(Self.failure()); return }
      participantWorkspace(active, request: request, result: result)
      return
    }
    guard let transport = active.transport else { result(Self.failure()); return }
    active.busy = true
    active.sequence += 1
    let sequence = active.sequence
    let request = fields.merging(["operation": operation, "sequence": sequence]) { first, _ in first }
    io.async {
      let logout = operation == "logout"
      let storageCleared = !logout || SavedAccount.remove()
      let reply = try? transport.exchange.accountRequest(
        request, sequence: sequence, state: state, identity: active.identity, pixels: pixels
      )
      let ending = logout || reply == nil
      // Keep the local peer alive until Rust finishes validating delivery.
      if reply == nil { transport.cancel() }
      let closed = ending && transport.wait() == nil
      DispatchQueue.main.async {
        guard self.session === active else { result(Self.failure()); return }
        active.busy = false
        if logout { self.retained.removeAll { $0.user == active.saved.user && $0.digest == active.saved.digest } }
        if ending || !transport.running { self.end(active) }
        guard storageCleared else { result(Self.failure("account_storage_failed")); return }
        guard let reply, logout ? closed : self.session === active else { result(Self.failure()); return }
        result(reply.flutterValue(for: operation))
      }
    }
  }

  private func manage(_ raw: Any?, logout: Bool, result: @escaping FlutterResult) {
    guard let active = session, active.endpoint.administrator, !active.busy, attempt == nil, form == nil,
          let fields = raw as? [String: Any], fields.count == (logout ? 2 : 3),
          fields["connectionSha256"] as? String == active.endpoint.digest,
          fields["publicProfile"] as? String == active.endpoint.profile,
          let action = logout ? "status" : fields["action"], AccountManagement.validAction(action)
    else { result(Self.failure()); return }

    let endpoint = active.endpoint
    let saved = active.saved
    var request: [String: Any] = [
      "profile": endpoint.profile, "connectionSha256": endpoint.digest,
      "user": saved.user, "resume": saved.token, "action": action,
    ]
    if logout {
      request["revoke"] = true
      retained.removeAll { $0.user == saved.user && $0.digest == saved.digest }
      retireConnection(active)
    }
    active.busy = true
    let transport = try? AccountTransport(binding: endpoint.digest, operation: .management)
    active.management = transport
    io.async { [request] in
      let cleared = !logout || SavedAccount.remove()
      var submitted = false
      let reply = transport?.management(endpoint, request: request, submitting: logout ? nil : { submitted = true })
      let error = submitted ? "account_management_unknown" : "account_connection_failed"
      DispatchQueue.main.async {
        guard self.session === active else { result(nil); return }
        active.management = nil
        active.busy = false
        if logout { self.end(active) }
        guard cleared else { result(Self.failure("account_storage_failed")); return }
        guard let reply else { result(Self.failure(error)); return }
        result(logout ? nil : reply)
      }
    }
  }

  private func retireConnection(_ active: Session) {
    guard let transport = active.transport else { return }
    active.transport = nil
    active.sequence = 0
    transport.cancel()
    io.async { _ = transport.wait() }
  }

  private func participantWorkspace(_ active: Session, request: [String: Any], result: @escaping FlutterResult) {
    if active.transport?.running == false { retireConnection(active) }
    let fresh = active.transport == nil
    if fresh {
      active.transport = try? AccountTransport(binding: active.endpoint.digest, operation: .login)
    }
    guard let participant = active.transport else { result(Self.failure("account_workspace_unavailable")); return }
    if fresh {
      participant.observeExit { [weak self, weak active, weak participant] in
        DispatchQueue.main.async {
          guard let self, let active, let participant, active.transport === participant else { return }
          self.retireConnection(active)
        }
      }
    }
    active.busy = true
    active.sequence += 1
    let sequence = active.sequence
    io.async {
      var error = "account_workspace_unavailable"
      let reply = try? { () throws -> AccountExchange.Reply in
        if fresh {
          let login = ["profile": active.endpoint.profile, "connectionSha256": active.endpoint.digest,
                       "user": active.saved.user, "resume": active.saved.token]
          _ = try participant.exchange.accountRequest(login, sequence: 0, state: "logged-in", identity: active.identity)
        }
        if request["operation"] as? String == "action" { error = "account_workspace_unknown" }
        return try participant.exchange.accountRequest(
          ["operation": "workspace", "sequence": sequence, "request": request],
          sequence: sequence, state: "workspace", identity: active.identity)
      }()
      DispatchQueue.main.async { [error] in
        guard self.session === active else { result(nil); return }
        active.busy = false
        if reply == nil || !participant.running { self.retireConnection(active) }
        guard let reply else { result(Self.failure(error)); return }
        result(reply.flutterValue(for: "workspace"))
      }
    }
  }

  private func changePassword(_ raw: Any?, result: @escaping FlutterResult) {
    guard let active = session, !active.endpoint.administrator, let transport = active.transport,
          !active.busy, attempt == nil, form == nil,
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
      self.replacePassword(active, transport: transport, password: values[0], newPassword: values[1], result: result)
    }
    view.onCancel = { [weak self] in self?.closeForm(); result(nil) }
    form = view
    presenter.present(view, animated: true)
  }

  private func replacePassword(_ active: Session, transport: AccountTransport, password: String, newPassword: String,
                               result: @escaping FlutterResult) {
    active.busy = true
    active.sequence += 1
    let sequence = active.sequence
    io.async {
      let reply = try? transport.exchange.replacePassword(
        password, newPassword: newPassword, sequence: sequence, identity: active.identity
      )
      let rejected = reply != nil && reply?.password == nil
      var cleared = true
      var confirmed = false
      if !rejected {
        if reply == nil { transport.cancel() }
        confirmed = transport.wait() == nil && reply?.password != nil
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
        if !rejected || !transport.running { self.end(active) }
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
    let transports = [session?.transport, session?.management, attempt?.transport].compactMap { $0 }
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
    session?.transport?.cancel()
    session?.management?.cancel()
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
