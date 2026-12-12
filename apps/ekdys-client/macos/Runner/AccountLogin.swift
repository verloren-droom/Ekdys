import Cocoa
import CryptoKit
import FlutterMacOS
import LocalAuthentication
import Security

final class AccountLogin {
  private static let signInKeys = ["title", "submit", "register", "cancel", "id", "password",
                                   "origin", "invalidAccount", "invalidPassword", "forgotPassword", "showInput", "hideInput"]
  private var channel: FlutterMethodChannel?
  private let traySessionEnded: () -> Void
  private weak var window: NSWindow?
  private var sheet: NSWindow?
  private weak var accountFormWindow: NSWindow?
  private var cancelAccountForm: (() -> Void)?
  var screenPrivacyEnabled = false {
    didSet { accountFormWindow?.sharingType = screenPrivacyEnabled ? .none : .readOnly }
  }
  private var session: AccountSession?
  private var attempt: Int?
  private var identity: [String: String] = [:]
  private var sequence = 0
  private var signInSelection: SignInSelection?
  private var signInDigest: String? { signInSelection?.digest }
  private var changingPassword = false
  private var participant: AccountSession?
  private var participantSequence = 0
  private typealias Administrator = (id: String, authority: String, deployment: String, server: String, digest: String, attempt: Int, token: String, profile: String, library: String?)
  private var administrator: Administrator?
  private var recovery: SavedAccount?
  private var retainedAccounts: [SavedAccount] = []
  private struct PreviousAccount {
    let attempt: Int
    let session: AccountSession?
    let identity: [String: String]
    let sequence: Int
    let selection: SignInSelection?
    let administrator: Administrator?
    let participant: AccountSession?
    let participantSequence: Int
    let recovery: SavedAccount?
  }
  private var previousAccount: PreviousAccount?
  private let io = DispatchQueue(label: "app.ekdys.account")
  private var registrationRoot: SymmetricKey?
  private var pendingRegistration: (digest: String, mailbox: String)?
  private var canReattach = false
  var announcementSession: AccountSession? { hasAnnouncementSession ? session : nil }

  init(window: NSWindow, traySessionEnded: @escaping () -> Void) {
    self.window = window
    self.traySessionEnded = traySessionEnded
  }

  func attach(_ messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "app.ekdys/account", binaryMessenger: messenger)
    self.channel = channel
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self else { result(nil); return }
      self.handle(call, result)
    }
  }

  var hasAccount: Bool { administrator != nil || hasAnnouncementSession }
  var hasAnnouncementSession: Bool { session?.running == true && !identity.isEmpty }
  var canDetach: Bool {
    sheet == nil && accountFormWindow == nil && !changingPassword && previousAccount == nil
  }

  func detach() {
    canReattach = hasAccount
    channel?.setMethodCallHandler(nil)
    channel = nil
  }

  func prepareToDetach(_ completion: @escaping () -> Void) {
    retireParticipant()
    io.async { DispatchQueue.main.async(execute: completion) }
  }

  func pollTrayAnnouncement(_ reply: @escaping (String?) -> Void) {
    guard channel == nil, hasAnnouncementSession else { reply(nil); return }
    accountCommand(.announcement, { result in
      let delivery = result as? [String: Any]
      let notice = delivery?["notice"] as? [String: Any]
      let id = notice?["id"] as? String
      reply(id.flatMap { AccountSession.hex($0, length: 16) != nil ? $0 : nil })
    }, poll: ["ack": NSNull(), "showing": NSNull()])
  }

  private func resume(_ call: FlutterMethodCall, _ result: @escaping FlutterResult,
                      management: Bool) {
    let reattach = canReattach
    canReattach = false
    if reattach {
      let fields = call.arguments as? [String: Any]
      let digest = fields?["connectionSha256"] as? String
      if management, let administrator, digest == administrator.digest {
        let saved = SavedAccount(user: administrator.id, digest: administrator.digest, token: administrator.token)
        end()
        manage(call.arguments, result, signingIn: true, restoring: true, savedOverride: saved)
        return
      }
      if !management, hasAnnouncementSession, digest == signInDigest,
         let id = fields?["attempt"] as? Int, id > 0, let subject = identity["id"],
         let selection = signInSelection,
         fields?["publicProfile"] as? String == selection.profile,
         fields?["pluginLibrary"] as? String == selection.library {
        attempt = id
        accountCommand(.check) { [weak self] traffic in
          guard self?.attempt == id, let sample = traffic as? [String: Int] else {
            result(nil)
            return
          }
          result(["id": subject, "traffic": sample])
        }
        return
      }
      closeWindow()
    }
    if management { manage(call.arguments, result, signingIn: true, restoring: true) }
    else { signIn(call.arguments, result, restoring: true) }
  }

  private func handle(_ call: FlutterMethodCall, _ result: @escaping FlutterResult) {
    switch call.method {
    case "capabilities":
      let available = (try? Self.cli()).map { FileManager.default.isExecutableFile(atPath: $0.path) } ?? false
      result(available ? ["signIn", "traySync", "keychainUpgrade"] : [String]())
    case "signIn":
      if canReattach { closeWindow() }
      switchableSignIn(call.arguments, result, management: false)
    case "resume": resume(call, result, management: false)
    case "changePassword": changePassword(call.arguments, result)
    case "signInAdministrator":
      if canReattach { closeWindow() }
      switchableSignIn(call.arguments, result, management: true)
    case "resumeAdministrator": resume(call, result, management: true)
    case "canSetUpKeychainLogin":
      guard call.arguments == nil, !hasAccount, SavedAccount.hasSignedApplicationIdentity
      else { result(false); return }
      io.async {
        let empty = SavedAccount.needsSetup()
        DispatchQueue.main.async { result(empty && !self.hasAccount) }
      }
    case "verifySavedSession":
      guard let owner = call.arguments as? Int, owner == attempt, hasAccount, let expected = recovery
      else { result(false); return }
      io.async {
        let saved = (try? SavedAccount.read(expected.digest)) == expected
        DispatchQueue.main.async {
          result(saved && self.attempt == owner && self.hasAccount && self.recovery == expected)
        }
      }
    case "manageAdministrator": manage(call.arguments, result, signingIn: false)
    case "checkSession": accountCommand(.check, result)
    case "signOut":
      if administrator != nil { signOutAdministrator(call.arguments, result) }
      else { accountCommand(.logout, result) }
    case "forgetRecentLogin":
      if let fields = call.arguments as? [String: String], fields.count == 2 {
        retainedAccounts.removeAll { $0.user == fields["id"] && $0.digest == fields["digest"] }
      }
      result(nil)
    case "forgetLogin":
      io.async {
        let removed = SavedAccount.remove()
        DispatchQueue.main.async { result(removed ? nil : self.failure("account_storage_failed")) }
      }
    case "profile": accountCommand(.profile, result)
    case "workspace":
      guard let fields = call.arguments as? [String: Any], fields.count == 2,
            let owner = fields["attempt"] as? Int, owner == attempt,
            let request = fields["request"] as? [String: Any]
      else { result(failure()); return }
      if administrator != nil { participantWorkspace(request, result) }
      else { accountCommand(.workspace, result, workspace: request) }
    case "setNickname":
      guard administrator == nil, let nickname = call.arguments as? String, nickname.utf8.count <= 128
      else { result(failure()); return }
      accountCommand(.setNickname, result, nickname: nickname)
    case "announcement":
      guard let poll = call.arguments as? [String: Any],
            ["ack", "showing"].allSatisfy({ key in
              poll[key] is NSNull || (poll[key] as? String).flatMap { AccountSession.hex($0, length: 16) } != nil
            }) else { result(failure()); return }
      if poll.count != 2 {
        guard poll.count == 3, poll["ack"] is NSNull, poll["showing"] is NSNull,
              let history = poll["history"] as? [String: Any], history.count == 1,
              history["rule"] is NSNull ||
                (history["rule"] as? String).flatMap({ AccountSession.hex($0, length: 16) }) != nil
        else { result(failure()); return }
      }
      accountCommand(.announcement, result, poll: poll)
    case "withdrawAvatar":
      guard administrator == nil, let id = call.arguments as? String, AccountSession.hex(id,length:16) != nil else {result(failure());return}
      accountCommand(.withdrawAvatar,result,submission:id)
    case "setAvatar":
      guard administrator == nil, let data = (call.arguments as? FlutterStandardTypedData)?.data,
            AccountSession.acceptsAvatar(data.count) else { result(failure()); return }
      accountCommand(.setAvatar, result, pixels: data)
    case "cancel":
      let active = session
      end()
      retirePrevious()
      io.async {
        active?.join()
        DispatchQueue.main.async { result(nil) }
      }
    default: result(FlutterMethodNotImplemented)
    }
  }

  func closeWindow(completion: (() -> Void)? = nil) {
    let active = session
    end()
    retirePrevious()
    if active != nil || completion != nil {
      io.async {
        active?.join()
        if let completion { DispatchQueue.main.async(execute: completion) }
      }
    }
  }

  private func arguments(_ raw: Any?, keys: [String], authenticated: Bool = false) -> (Int, [String: String])? {
    guard window != nil,
          let raw = raw as? [String: Any], raw.count == keys.count + 1,
          let id = raw["attempt"] as? Int, id > 0,
          authenticated ? attempt == id : attempt == nil else { return nil }
    var values: [String: String] = [:]
    for key in keys {
      guard let value = raw[key] as? String, !value.isEmpty, value.utf8.count <= 4096,
            !value.utf8.contains(0) else { return nil }
      values[key] = value
    }
    return (id, values)
  }

  private static func cli() throws -> URL {
    guard let directory = Bundle.main.executableURL?.deletingLastPathComponent() else {
      throw AccountSessionError.invalid
    }
    return directory.appendingPathComponent("ekdys-cli")
  }

  private struct SignInSelection {
    let profile: String
    let digest: String
    let authority: String
    let deployment: String
    let library: String?
  }

  fileprivate static func validAccount(_ account: String) -> Bool {
    AccountSession.validSubject(account)
  }

  fileprivate static func validMailbox(_ value: String) -> Bool {
    AccountSession.validMailbox(value)
  }

  fileprivate static func validLoginName(_ value: String) -> Bool {
    validMailbox(value) || validAccount(value)
  }

  private static func administratorSelector(_ authority: String, _ login: String) -> String {
    let name: String
    if let separator = login.lastIndex(of: "@") {
      name = String(login[...separator]) + login[login.index(after: separator)...].lowercased()
    } else {
      name = login
    }
    return SHA256.hash(data: Data("Ekdys administrator login route\u{0}\(authority)\u{0}\(name)".utf8))
      .map { String(format: "%02x", $0) }.joined()
  }

  fileprivate static func validPassword(_ password: String) -> Bool {
    password.utf8.count == 64 && password.utf8.allSatisfy { (48...57).contains($0) || (97...102).contains($0) }
  }

  fileprivate static func validUserPassword(_ value: String) -> Bool {
    value.unicodeScalars.count >= 8 && value.utf8.count <= 64
      && !value.unicodeScalars.contains { scalar in
        switch scalar.value {
        case 0x00ad, 0x034f, 0x061c, 0x115f...0x1160, 0x17b4...0x17b5,
             0x180b...0x180f, 0x200b...0x200f, 0x2028...0x202e, 0x2060...0x206f,
             0x2800, 0x3164, 0xe000...0xf8ff, 0xfe00...0xfe0f, 0xfeff,
             0xffa0, 0xfff0...0xffff, 0x13430...0x13455, 0x1bca0...0x1bca3,
             0x1d173...0x1d17a, 0xe0000...0xe0fff, 0xf0000...0x10ffff:
          return true
        default:
          return scalar.properties.isWhitespace || scalar.properties.generalCategory == .control
            || scalar.value & 0xfffe == 0xfffe
        }
      }
  }

  private static func takeInitialAccount(_ fields: inout [String: Any]) -> String? {
    guard let value = fields.removeValue(forKey: "initialAccount") as? String,
          value.isEmpty || validLoginName(value) else { return nil }
    return value
  }

  private func switchableSignIn(_ raw: Any?, _ result: @escaping FlutterResult, management: Bool) {
    guard var fields = raw as? [String: Any] else { result(failure()); return }
    fields.removeValue(forKey: "darkAppearance")
    let from = fields.removeValue(forKey: "switchFrom")
    let restoreUser = fields.removeValue(forKey: "restoreUser") as? String
    func run(_ values: [String: Any], _ callback: @escaping FlutterResult, saved: SavedAccount? = nil) {
      if management {
        manage(values, callback, signingIn: true, restoring: saved != nil, savedOverride: saved)
      } else {
        signIn(values, callback, restoring: saved != nil, savedOverride: saved)
      }
    }
    guard let from else { run(fields, result); return }
    guard let owner = from as? Int, owner == attempt, previousAccount == nil,
          !changingPassword, accountFormWindow == nil, administrator != nil || !identity.isEmpty
    else { result(failure()); return }
    let previous = PreviousAccount(attempt: owner, session: session, identity: identity,
      sequence: sequence, selection: signInSelection, administrator: administrator,
      participant: participant, participantSequence: participantSequence, recovery: recovery)
    previousAccount = previous
    attempt = nil
    session = nil
    identity = [:]
    sequence = 0
    signInSelection = nil
    administrator = nil
    participant = nil
    participantSequence = 0
    recovery = nil
    let complete: FlutterResult = { response in
      guard self.previousAccount?.attempt == owner else { result(nil); return }
      if response is [String: Any] {
        if let saved = previous.recovery,
           self.recovery?.user != saved.user || self.recovery?.digest != saved.digest {
          self.retainedAccounts.removeAll { $0.user == saved.user && $0.digest == saved.digest }
          self.retainedAccounts.insert(saved, at: 0)
          if self.retainedAccounts.count > 8 { self.retainedAccounts.removeLast() }
        }
        self.retirePrevious()
      } else {
        self.previousAccount = nil
        self.attempt = owner
        self.session = previous.session
        self.identity = previous.identity
        self.sequence = previous.sequence
        self.signInSelection = previous.selection
        self.administrator = previous.administrator
        self.participant = previous.participant
        self.participantSequence = previous.participantSequence
        self.recovery = previous.recovery
        if previous.session?.running == false { self.end() }
      }
      result(response)
    }
    if let saved = retainedAccounts.first(where: { $0.user == restoreUser && $0.digest == fields["connectionSha256"] as? String }) {
      var resumeFields = fields
      resumeFields.removeValue(forKey: "emailLabels")
      resumeFields.removeValue(forKey: "management")
      run(resumeFields, { response in
        guard self.previousAccount?.attempt == owner else { result(nil); return }
        if response is [String: Any] {
          self.retainedAccounts.removeAll { $0.user == saved.user && $0.digest == saved.digest }
          complete(response)
        } else {
          run(fields, complete)
        }
      }, saved: saved)
    } else {
      run(fields, complete)
    }
  }

  private func retirePrevious() {
    let previous = previousAccount
    previousAccount = nil
    for active in [previous?.session, previous?.participant].compactMap({ $0 }) {
      active.cancel()
      io.async { _ = active.join() }
    }
  }

  private func signIn(_ raw: Any?, _ result: @escaping FlutterResult, restoring: Bool = false,
                      savedOverride: SavedAccount? = nil) {
    guard var fields = raw as? [String: Any] else { result(failure()); return }
    let email = fields.removeValue(forKey: "emailLabels")
    let mailConfigured = fields.removeValue(forKey: "mailConfigured") as? Bool
    let approvalRequired = fields.removeValue(forKey: "approvalRequired") as? Bool
    let management = fields.removeValue(forKey: "management")
    let alternate: (profile: String, digest: String, selectors: Set<String>)?
    if let management {
      guard !restoring, let values = management as? [String: Any], values.count == 3,
            let selectors = values["selectors"] as? [String], (1...2).contains(selectors.count),
            Set(selectors).count == selectors.count,
            selectors.allSatisfy({ AccountSession.hex($0, length: 32) != nil }),
            let profile = values["profile"] as? String, profile.utf8.count <= 131072,
            let digest = values["digest"] as? String, AccountSession.hex(digest, length: 32) != nil else {
        result(failure()); return
      }
      alternate = (profile, digest, Set(selectors))
    } else {
      alternate = nil
    }
    let storedLibrary = fields.removeValue(forKey: "pluginLibrary")
    let library = storedLibrary as? String
    guard storedLibrary == nil || library.map({
            $0.hasPrefix("/") && $0.utf8.count <= 4096 && !$0.utf8.contains(0)
          }) == true,
          let initialAccount = Self.takeInitialAccount(&fields),
          let profile = fields.removeValue(forKey: "publicProfile") as? String,
          let digest = fields.removeValue(forKey: "connectionSha256") as? String,
          profile.utf8.count <= 131072,
          let (attempt, labels) = arguments(fields, keys: Self.signInKeys),
          AccountSession.protectInput(),
          let parsed = (try? JSONSerialization.jsonObject(with: Data(profile.utf8))) as? [String: String],
          let authority = parsed["account_authority"], let deployment = parsed["account_deployment"],
          parsed["origin"] == labels["origin"],
          AccountSession.hex(authority, length: 32) != nil,
          AccountSession.hex(deployment, length: 32) != nil,
          AccountSession.hex(digest, length: 32) != nil else { result(failure()); return }
    let alternateAuthority: String?
    if let alternate {
      guard let management = (try? JSONSerialization.jsonObject(with: Data(alternate.profile.utf8))) as? [String: String],
            management["account_role"] == "administrator",
            management["account_deployment"] == deployment,
            let authority = management["account_authority"], AccountSession.hex(authority, length: 32) != nil,
            let origin = management["origin"],
            let host = URL(string: labels["origin"]!)?.host, URL(string: origin)?.host == host,
            ["address", "certificate", "roots", "crls", "crl_sha256"].allSatisfy({ management[$0] == parsed[$0] })
      else {
        result(failure()); return
      }
      alternateAuthority = authority
    } else {
      alternateAuthority = nil
    }
    let selection = SignInSelection(profile: profile, digest: digest, authority: authority, deployment: deployment, library: library)
    let emailLabels: [String: String]?
    if let email {
      guard !restoring, let labels = email as? [String: String], SignInSheet.validEmailLabels(labels) else {
        result(failure()); return
      }
      emailLabels = labels
    } else {
      emailLabels = nil
    }
    if restoring {
      guard let saved = savedOverride ?? readSavedAccount(digest, attempt: attempt) else { result(nil); return }
      self.attempt = attempt
      start(attempt, user: saved.user, credential: ["resume": saved.token], selection: selection, result: result)
    } else {
      presentSignIn(labels, initialAccount: initialAccount, attempt: attempt, result: result,
                    emailLabels: emailLabels,
                    mailConfigured: mailConfigured ?? true, approvalRequired: approvalRequired ?? false,
                    selection: parsed["registration_authority"] != nil ? selection : nil) { user, password in
        if let alternate, let alternateAuthority,
           alternate.selectors.contains(Self.administratorSelector(alternateAuthority, user)) {
          var request: [String: Any] = labels
          request["attempt"] = attempt
          request["initialAccount"] = user
          request["publicProfile"] = alternate.profile
          request["connectionSha256"] = alternate.digest
          request["pluginLibrary"] = library
          self.manage(request, result, signingIn: true, submittedLogin: (user, password))
        } else {
          self.start(attempt, user: user, credential: ["password": password, "remember": SavedAccount.token()],
                     selection: selection, result: result)
        }
      }
    }
  }

  private func presentSignIn(_ labels: [String: String], initialAccount: String, attempt: Int,
                             result: @escaping FlutterResult, emailLabels: [String: String]? = nil,
                             mailConfigured: Bool = true, approvalRequired: Bool = false,
                             selection: SignInSelection? = nil,
                             submit: @escaping (String, String) -> Void) {
    guard let window else { result(failure()); return }
    self.attempt = attempt
    let standalone = !screenPrivacyEnabled
    let pending = pendingRegistration.flatMap { entry in
      entry.digest == selection?.digest ? entry.mailbox : nil
    }
    let form = SignInSheet(labels: labels, emailLabels: emailLabels,
                           initialAccount: initialAccount, pendingMailbox: pending,
                           mailConfigured: mailConfigured, approvalRequired: approvalRequired, standalone: standalone)
    if let selection, let emailLabels {
      form.requestEmail = { [weak self, weak form] recovery, mailbox, query, apply in
        guard let self, let form else { return }
        self.startEmail(attempt, form: form, selection: selection, labels: emailLabels,
                        mailbox: mailbox, recovery: recovery, query: query, apply: apply)
      }
    }
    accountFormWindow = form.panel
    let complete: (NSApplication.ModalResponse) -> Void = { [weak self] response in
      defer { form.clear() }
      guard let self, self.attempt == attempt else { result(nil); return }
      self.sheet = nil
      self.accountFormWindow = nil
      if response == .OK {
        let account = form.account.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        self.channel?.invokeMethod("accountSubmitted", arguments: ["attempt": attempt, "id": account])
        submit(account, form.password.stringValue)
      } else {
        self.end()
        result(nil)
      }
    }
    if standalone {
      form.select = { [weak self, weak form] response in
        guard let self, let form, self.accountFormWindow === form.panel else { return }
        self.cancelAccountForm = nil
        form.select = nil
        form.panel.orderOut(nil)
        complete(response)
      }
      cancelAccountForm = { form.select?(.cancel) }
      form.panel.center()
      form.panel.makeKeyAndOrderFront(nil)
    } else {
      sheet = form.panel
      form.select = { [weak window, weak form] response in
        guard let window, let form else { return }
        window.endSheet(form.panel, returnCode: response)
      }
      window.beginSheet(form.panel, completionHandler: complete)
    }
  }

  private func startEmail(_ id: Int, form: SignInSheet, selection: SignInSelection,
                          labels: [String: String], mailbox: String, recovery: Bool, query: Bool, apply: Bool) {
    guard attempt == id, session == nil, accountFormWindow === form.panel else { return }
    let failed = labels[recovery ? "recoveryFailed" : "registrationFailed"]!
    do {
      let active = try AccountSession(cli: Self.cli(), publicBinding: selection.digest, operation: .registration)
      session = active
      let proof = authenticationProof(deployment: selection.deployment, mailbox: mailbox)
      var request: [String: Any] = ["profile": selection.profile, "connectionSha256": selection.digest,
                                   "mailbox": mailbox, "proof": proof, "recover": recovery, "query": query]
      if apply { request["apply"] = true }
      let fields = request
      io.async {
        var answer: SignInSheet.CodeAnswer.Value?
        var submitted = false
        let receipt = try? active.register(fields, code: { prompt, expires in
          let awaiting = SignInSheet.CodeAnswer()
          DispatchQueue.main.async {
            guard self.attempt == id, self.session === active, self.accountFormWindow === form.panel else {
              awaiting.complete(nil)
              return
            }
            form.awaitCode(prompt, deadline: expires, reply: awaiting)
          }
          answer = awaiting.wait(until: expires)
          return answer?.code
        }, newPassword: { answer?.password }, confirm: { answer != nil }, submitted: { submitted = true })
        answer = nil
        if receipt == nil { active.cancel() }
        let closed = active.join()
        let verified = receipt.map { value in
          closed && submitted && value.count == (recovery ? 5 : 4)
            && value["role"] as? String == "user"
            && (value["id"] as? String).map(Self.validAccount) == true
            && (recovery ? (value["password"] as? String).map(Self.validPassword) == true
                         : value["password"] == nil)
        } ?? false
        DispatchQueue.main.async {
          guard self.attempt == id, self.session === active, self.accountFormWindow === form.panel else { return }
          self.session = nil
          if verified {
            if !recovery { self.pendingRegistration = nil }
            form.emailFinished(mailbox: mailbox, notice: labels[recovery ? "recovered" : "created"]!)
          } else if closed, receipt?.count == 1, let state = receipt?["state"] as? String {
            if !recovery {
              if state == "pending-approval" {
                self.pendingRegistration = (selection.digest, mailbox)
              } else if ["not-submitted", "approved", "rejected"].contains(state) {
                self.pendingRegistration = nil
              }
            }
            form.emailStatus(state)
          } else {
            let message = form.verificationExpired
              ? labels[recovery ? "recoveryEnded" : "registrationEnded"]!
              : submitted ? labels[recovery ? "recoveryUnknown" : "registrationUnknown"]! : failed
            form.emailFailed(message)
          }
        }
      }
    } catch {
      form.emailFailed(failed)
    }
  }

  private func authenticationProof(deployment: String, mailbox: String) -> String {
    let root = registrationRoot ?? loadRegistrationRoot()
    registrationRoot = root
    let input = Data("Ekdys registration applicant\u{0}\(deployment)\u{0}\(mailbox)".utf8)
    return HMAC<SHA256>.authenticationCode(for: input, using: root)
      .map { String(format: "%02x", $0) }.joined()
  }

  private func loadRegistrationRoot() -> SymmetricKey {
    let selector: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: "app.ekdys.registration",
      kSecAttrAccount as String: "applicant",
      kSecUseDataProtectionKeychain as String: true,
    ]
    var result: CFTypeRef?
    if SecItemCopyMatching(selector.merging([kSecReturnData as String: true]) { old, _ in old } as CFDictionary,
                           &result) == errSecSuccess, var bytes = result as? Data, bytes.count == 32 {
      defer { bytes.resetBytes(in: 0..<bytes.count) }
      return SymmetricKey(data: bytes)
    }
    let root = SymmetricKey(size: .bits256)
    var bytes = root.withUnsafeBytes { Data($0) }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    var attributes = selector
    attributes[kSecValueData as String] = bytes
    attributes[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
    SecItemAdd(attributes as CFDictionary, nil)
    return root
  }

  private func manage(_ raw: Any?, _ result: @escaping FlutterResult, signingIn: Bool, restoring: Bool = false,
                      savedOverride: SavedAccount? = nil, submittedLogin: (String, String)? = nil) {
    guard var fields = raw as? [String: Any],
          let digest = fields.removeValue(forKey: "connectionSha256") as? String,
          AccountSession.hex(digest, length: 32) != nil,
          let profile = fields.removeValue(forKey: "publicProfile") as? String,
          profile.utf8.count <= 131072,
          let publicFields = (try? JSONSerialization.jsonObject(with: Data(profile.utf8))) as? [String: String],
          publicFields["account_role"] == "administrator",
          let authority = publicFields["account_authority"],
          let deployment = publicFields["account_deployment"],
          let origin = publicFields["origin"],
          AccountSession.protectInput() else { result(failure("account_security_required")); return }
    let library = signingIn ? fields.removeValue(forKey: "pluginLibrary") as? String : nil
    if let library, (try? ApprovalCustody.libraryURL(library)) == nil { result(failure()); return }
    let action: Any = fields.removeValue(forKey: "action") ?? "status"
    let labels: [String: String]?
    let id: Int
    let initialAccount: String
    if signingIn {
      guard action as? String == "status", let account = Self.takeInitialAccount(&fields),
            let parsed = arguments(fields, keys: Self.signInKeys, authenticated: submittedLogin != nil),
            submittedLogin != nil || parsed.1["origin"] == origin else {
        result(failure()); return
      }
      id = parsed.0
      labels = parsed.1
      initialAccount = account
    } else {
      guard let administrator, attempt == administrator.attempt, session == nil,
            fields.isEmpty,
            administrator.authority == authority, administrator.deployment == deployment,
            administrator.server == origin, administrator.digest == digest,
            validManagementAction(action) else { result(failure()); return }
      id = administrator.attempt
      labels = nil
      initialAccount = administrator.id
    }
    let authenticate: (String, [String: String], String) -> Void = { user, credential, token in
      let selected = (id: user, authority: authority, deployment: deployment, server: origin)
      guard Self.validLoginName(selected.id),
            AccountSession.hex(selected.authority, length: 32) != nil,
            AccountSession.hex(selected.deployment, length: 32) != nil,
            !selected.server.isEmpty, selected.server.utf8.count <= 267 else {
        if signingIn { self.end() }
        result(self.failure()); return
      }
      do {
        let active = try AccountSession(cli: Self.cli(), publicBinding: digest, operation: .management)
        self.session = active
        let request: [String: Any] = [
          "profile": profile, "connectionSha256": digest,
          "user": selected.id, "action": action,
        ].merging(credential) { first, _ in first }
        self.io.async {
          var submitted = false
          let receipt = try? active.management(
            request, authority: authority, deployment: deployment,
            submitting: signingIn ? nil : { submitted = true })
          if receipt == nil { active.cancel() }
          let closed = active.join()
          DispatchQueue.main.async {
            guard self.attempt == id, self.session === active else { result(nil); return }
            self.session = nil
            guard closed, var receipt else {
              if signingIn { self.end() }
              result(restoring ? nil : self.failure(submitted ? "account_management_unknown" : "account_connection_failed"))
              return
            }
            if signingIn {
              guard let state = receipt["state"] as? String, ["ready", "stopped"].contains(state),
                    receipt["generation"] is Int else { self.end(); result(self.failure()); return }
              let account: String
              if Self.validMailbox(user) {
                guard let subject = receipt.removeValue(forKey: "accountId") as? String,
                      Self.validAccount(subject) else { self.end(); result(self.failure()); return }
                account = subject
              } else {
                account = user
              }
              let recovery = SavedAccount(user: account, digest: digest, token: token)
              self.recovery = recovery
              if credential["remember"] != nil || savedOverride != nil { self.remember(recovery, attempt: id) }
              self.administrator = (account, selected.authority, selected.deployment, selected.server, digest, id, token, profile, library)
              result(["id": account, "role": "administrator", "status": receipt])
            } else {
              result(receipt)
            }
          }
        }
      } catch {
        if signingIn { self.end() }
        result(restoring ? nil : self.failure())
      }
    }
    if let labels {
      if restoring {
        guard let saved = savedOverride ?? readSavedAccount(digest, attempt: id) else { result(nil); return }
        self.attempt = id
        authenticate(saved.user, ["resume": saved.token], saved.token)
      } else if let (user, password) = submittedLogin {
        let token = SavedAccount.token()
        authenticate(user, ["password": password, "remember": token], token)
      } else {
        presentSignIn(labels, initialAccount: initialAccount, attempt: id, result: result) { user, password in
          let token = SavedAccount.token()
          authenticate(user, ["password": password, "remember": token], token)
        }
      }
    } else if let administrator {
      authenticate(initialAccount, ["resume": administrator.token], administrator.token)
    }
  }

  private func signOutAdministrator(_ raw: Any?, _ result: @escaping FlutterResult) {
    guard let administrator, let fields = raw as? [String: String], fields.count == 2,
          fields["connectionSha256"] == administrator.digest, let profile = fields["publicProfile"],
          session == nil else { result(failure()); return }
    retireParticipant()
    // The server must still revoke the token if the local item cannot be removed.
    retainedAccounts.removeAll { $0.user == administrator.id && $0.digest == administrator.digest }
    let storageCleared = SavedAccount.remove()
    do {
      let active = try AccountSession(cli: Self.cli(), publicBinding: administrator.digest, operation: .management)
      session = active
      io.async {
        let confirmation = try? active.management([
          "profile": profile, "connectionSha256": administrator.digest,
          "user": administrator.id, "resume": administrator.token,
          "action": "status", "revoke": true,
        ], authority: administrator.authority, deployment: administrator.deployment)
        if confirmation == nil { active.cancel() }
        let closed = active.join()
        DispatchQueue.main.async {
          if self.session === active { self.end() }
          result(!storageCleared ? self.failure("account_storage_failed") : (closed && confirmation != nil ? nil : self.failure()))
        }
      }
    } catch {
      end()
      result(failure())
    }
  }

  private func retireParticipant() {
    let active = participant
    participant = nil
    participantSequence = 0
    active?.cancel()
    if let active { io.async { _ = active.join() } }
  }

  private func participantWorkspace(_ request: [String: Any], _ result: @escaping FlutterResult) {
    guard let owner = administrator, let library = owner.library else { result(failure("account_workspace_unavailable")); return }
    let fresh = participant == nil
    let failedRequest = request["operation"] as? String == "action"
      ? "account_workspace_unknown" : "account_workspace_unavailable"
    do {
      if fresh {
        let keeper = try ApprovalCustody.channel(library: library)
        defer { try? keeper?.close() }
        participant = try AccountSession(cli: Self.cli(), publicBinding: owner.digest, approvalChannel: keeper)
        participantSequence = 0
      }
      guard let active = participant else { throw AccountSessionError.invalid }
      let identity = ["id": owner.id, "authority": owner.authority, "deployment": owner.deployment]
      participantSequence += 1
      let sequence = participantSequence
      io.async {
        let reply = try? { () throws -> String in
          if fresh {
            _ = try active.accountRequest(["profile":owner.profile,"connectionSha256":owner.digest,
              "user":owner.id,"resume":owner.token,"library":library], sequence:0,state:"logged-in",identity:identity)
          }
          let response = try active.accountRequest(["operation":"workspace","sequence":sequence,"request":request],
            sequence:sequence,state:"workspace",identity:identity)
          guard let value = response.workspace else { throw AccountSessionError.invalid }
          let data = try JSONSerialization.data(withJSONObject:value, options:[.withoutEscapingSlashes])
          return String(decoding:data,as:UTF8.self)
        }()
        DispatchQueue.main.async {
          guard self.participant === active, self.attempt == owner.attempt else { result(nil); return }
          if let reply { result(reply) }
          else { self.retireParticipant(); result(self.failure(failedRequest)) }
        }
      }
    } catch { retireParticipant(); result(failure("account_workspace_unavailable")) }
  }

  private func validManagementAction(_ action: Any) -> Bool {
    if let action = action as? String { return ["status", "restart", "start", "stop", "check-native-update"].contains(action) }
    if let publication = action as? [String: [UInt8]], publication.count == 1,
       let hash = publication["publish-packages"] {
      return hash.count == 32
    }
    guard let envelope = action as? [String: [String: Any]], envelope.count == 1 else { return false }
    if let selection = envelope["apply-native-update"] {
      guard selection.count == 2, let current = selection["current"] as? String,
            let candidate = selection["candidate"] as? String, current != candidate else { return false }
      return AccountSession.hex(current, length: 32) != nil && AccountSession.hex(candidate, length: 32) != nil
    }
    func pluginTarget(_ target: [String: Any]) -> Bool {
      guard target.count == 3, let role = target["role"] as? String,
            ["application", "extension"].contains(role),
            let generation = target["generation"] as? Int, generation > 0,
            let digest = target["sha256"] as? String else { return false }
      return AccountSession.hex(digest, length: 32) != nil
    }
    if let change = envelope["maintenance"], let operation = change["operation"] as? String {
      switch operation {
      case "list": return change.count == 1
      case "cancel": return change.count == 2 && (change["id"] as? String).flatMap { AccountSession.hex($0, length: 16) } != nil
      case "save":
        guard change.count == 5, let generation = change["generation"] as? Int, generation >= 0,
              (change["previous"] is NSNull || (change["previous"] as? String).flatMap({ AccountSession.hex($0, length: 16) }) != nil),
              let selected = change["action"], let notice = change["notice"] as? [String: Any],
              notice["operation"] as? String == "create", ["immediate", "scheduled"].contains(notice["trigger"] as? String) else { return false }
        let lifecycle = (selected as? String).map { ["restart", "start", "stop"].contains($0) } ?? false
        let publication = (selected as? [String: [UInt8]]).map { $0.count == 1 && $0["publish-packages"]?.count == 32 } ?? false
        return (lifecycle || publication) && validManagementAction(["announcement": notice])
      default: return false
      }
    }
    if let target = envelope["review-plugin"] ?? envelope["plugin-logo"] { return pluginTarget(target) }
    if let storage = envelope["plugin-storage"] {
      guard let target = storage["target"] as? [String: Any], pluginTarget(target),
            let operation = storage["operation"] as? String else { return false }
      switch operation {
      case "inspect", "clear-cache":
        return storage.count == 2
      case "delete-data":
        guard storage.count == 3, let revision = storage["revision"] as? String,
              let value = UInt64(revision), value > 0, String(value) == revision
        else { return false }
        return true
      default:
        return false
      }
    }
    if let change = envelope["configure-plugin"] {
      guard change.count == 3, let target = change["target"] as? [String: Any], pluginTarget(target),
            let review = change["review"] as? String, AccountSession.hex(review, length: 32) != nil
      else { return false }
      if change["permissions"] is NSNull { return true }
      guard let permissions = change["permissions"] as? [String] else { return false }
      return permissions.count <= 8 && Set(permissions).count == permissions.count &&
        permissions.allSatisfy { !$0.isEmpty && $0.utf8.count <= 64 }
    }
    if let details = envelope["user-details"] {
      return details.count == 1 && (details["user"] as? String).map(Self.validAccount) == true
    }
    if let change = envelope["network-policy"] {
      if change["operation"] as? String == "read" { return change.count == 1 }
      guard change["operation"] as? String == "set", change.count == 4,
            let scope = change["scope"] as? String, AccountSession.hex(scope, length: 32) != nil,
            let revision = change["revision"] as? Int, UInt32(exactly: revision) != nil,
            let rules = change["rules"] as? [String: Any], rules.count == 4,
            let perIP = rules["maxPerIp"] as? Int, (1...8).contains(perIP),
            rules["maxConnections"] is NSNull || (rules["maxConnections"] as? Int).map({ (perIP...8).contains($0) }) == true,
            let allow = rules["allow"] as? [String], let deny = rules["deny"] as? [String]
      else { return false }
      return [allow, deny].allSatisfy { $0.count <= 32 && $0.allSatisfy { (1...18).contains($0.utf8.count) } }
    }
    if let change = envelope["file-transfer-policy"] {
      if change["operation"] as? String == "read" { return change.count == 1 }
      guard change["operation"] as? String == "set", change.count == 4,
            let revision = change["revision"] as? Int, UInt32(exactly: revision) != nil,
            change["enabled"] is Bool, let text = change["maxBytes"] as? String,
            let limit = UInt64(text), limit > 0, String(limit) == text else { return false }
      return true
    }
    if let change = envelope["profile-moderation"] {
      switch change["operation"] as? String {
      case "policy", "pending": return change.count == 1
      case "configure":
        guard change.count == 5, let revision = change["revision"] as? Int, UInt32(exactly: revision) != nil,
              change["avatar_review"] is Bool, change["nickname_filter"] is Bool,
              let words = change["words"] as? [String] else { return false }
        return words.count <= 32 && words.allSatisfy { (1...48).contains($0.utf8.count) }
      case "queue": return change.count == 2 && (change["after"] is NSNull || (change["after"] as? String).map(Self.validAccount) == true)
      case "preview", "decide":
        guard change.count == 4, (change["user"] as? String).map(Self.validAccount) == true,
              (change["submission"] as? String).flatMap({ AccountSession.hex($0, length: 16) }) != nil else { return false }
        return change["operation"] as? String == "preview" ? (change["offset"] as? Int).map { $0 >= 0 && $0 < AccountSession.avatarSizes.upperBound } == true : change["approve"] is Bool
      default: return false
      }
    }
    if let users = envelope["users"] {
      guard users["after"] is NSNull || (users["after"] as? String).map(Self.validAccount) == true else {
        return false
      }
      if users.count == 1 { return true }
      guard users.count == 2, let query = users["query"] as? String else { return false }
      return (1...254).contains(query.utf8.count) && query.utf8.allSatisfy { (33...126).contains($0) }
    }
    if let registration = envelope["registration"] {
      switch registration["operation"] as? String {
      case "list":
        return registration.count == 2 && (registration["after"] is NSNull ||
          (registration["after"] as? String).flatMap { AccountSession.hex($0, length: 16) } != nil)
      case "require": return registration.count == 2 && registration["required"] is Bool
      case "decide":
        return registration.count == 3 && registration["approved"] is Bool &&
          (registration["id"] as? String).flatMap { AccountSession.hex($0, length: 16) } != nil
      case "get-policy", "get-pending-count", "get-mail-template", "get-mail-sender", "get-mail-domains": return registration.count == 1
      case "set-mail-domains":
        guard registration.count == 2, let domains = registration["domains"] as? [String],
              domains.count <= 16 else { return false }
        return domains.reduce(0) { $0 + $1.utf8.count } <= 2048 &&
          domains.allSatisfy { (1...253).contains($0.utf8.count) }
      case "set-mail-sender":
        guard registration.count == 3, let revision = registration["revision"] as? Int,
              revision > 0, UInt32(exactly: revision) != nil,
              let sender = registration["sender"] as? [String: String], sender.count == 2,
              let mailbox = sender["mailbox"], mailbox.contains("@"),
              Self.validLoginName(mailbox),
              let authorization = sender["authorization"],
              (1...3072).contains(authorization.utf8.count) else { return false }
        return authorization.utf8.allSatisfy { (33...126).contains($0) }
      case "set-mail-template":
        guard registration.count == 3, let revision = registration["revision"] as? Int,
              UInt32(exactly: revision) != nil else { return false }
        if registration["template"] is NSNull { return true }
        guard let template = registration["template"] as? [String: String], template.count == 2,
              let subject = template["subject"], let body = template["body"] else { return false }
        return (1...96).contains(subject.utf8.count) && (1...512).contains(body.utf8.count)
      default: return false
      }
    }
    if let notice = envelope["announcement"] {
      switch notice["operation"] as? String {
      case "list": return notice.count == 1
      case "remove":
        return notice.count == 2 && (notice["id"] as? String).flatMap { AccountSession.hex($0, length: 16) } != nil
      case "create":
        guard notice.count == 7, let text = notice["text"] as? String,
              let title = notice["title"] as? String, (1...64).contains(title.utf8.count),
              let style = notice["style"] as? String, ["dialog", "toast"].contains(style),
              (1...(style == "dialog" ? 1024 : 240)).contains(text.utf8.count),
              let trigger = notice["trigger"] as? String else { return false }
        if !(notice["recipients"] is NSNull) {
          guard let recipients = notice["recipients"] as? [String],
                (1...12).contains(recipients.count), Set(recipients).count == recipients.count,
                recipients.allSatisfy(Self.validAccount) else { return false }
        }
        if ["scheduled", "daily"].contains(trigger) {
          return (notice["at"] as? Int).map { (1...4_102_444_800_000).contains($0) } == true
        }
        return ["immediate", "first_connection"].contains(trigger) && notice["at"] is NSNull
      default: return false
      }
    }
    guard let command = envelope["plugin"] as? [String: String], command.count == 2,
          let plugin = command["plugin"], !plugin.isEmpty, plugin.utf8.count <= 64,
          let value = command["value"], value.utf8.count <= 176 else { return false }
    return true
  }

  private func start(_ id: Int, user: String, credential: [String: String],
                     selection: SignInSelection,
                     result: @escaping FlutterResult) {
    let restoring = credential["resume"] != nil
    do {
      let keeper = try selection.library.flatMap { try ApprovalCustody.channel(library: $0) }
      defer { try? keeper?.close() }
      let active = try AccountSession(cli: Self.cli(), publicBinding: selection.digest, approvalChannel: keeper)
      var request = ["user": user, "profile": selection.profile,
                     "connectionSha256": selection.digest].merging(credential) { first, _ in first }
      if let library = selection.library { request["library"] = library }
      let login = request
      session = active
      let expected = ["authority": selection.authority, "deployment": selection.deployment]
        .merging(Self.validAccount(user) ? ["id": user] : [:]) { first, _ in first }
      active.observeExit { [weak self, weak active] in
        DispatchQueue.main.async {
          guard let self, let active, self.session === active, !self.changingPassword else { return }
          self.end()
        }
      }
      io.async {
        let reply = try? active.accountRequest(login, sequence: 0, state: "logged-in", identity: expected)
        DispatchQueue.main.async {
          guard self.attempt == id, self.session === active, let reply, active.running else {
            if self.attempt == id { self.end() }
            result(restoring ? nil : self.failure())
            return
          }
          self.identity = ["id": reply.id, "authority": selection.authority, "deployment": selection.deployment]
          self.signInSelection = selection
          if let token = credential["remember"] ?? credential["resume"] {
            let recovery = SavedAccount(user: reply.id, digest: selection.digest, token: token)
            self.recovery = recovery
            if !restoring || self.previousAccount != nil { self.remember(recovery, attempt: id) }
          }
          result(["id": reply.id, "traffic": reply.traffic])
        }
      }
    } catch {
      end()
      result(restoring ? nil : failure())
    }
  }

  private enum AccountCommand: String {
    case check = "whoami", logout, profile, announcement, workspace
    case withdrawAvatar = "withdrawavatar", setAvatar = "setavatar", setNickname = "setnickname"

    var state: String {
      switch self {
      case .check: return "logged-in"
      case .logout: return "logged-out"
      case .profile: return "profile"
      case .setNickname: return "nickname"
      case .announcement: return "announcement"
      case .workspace: return "workspace"
      case .withdrawAvatar: return "avatar-withdrawal"
      case .setAvatar: return "avatar-submitted"
      }
    }
  }

  private func accountCommand(_ command: AccountCommand, _ result: @escaping FlutterResult,
                              pixels: Data? = nil, poll: [String: Any]? = nil, nickname: String? = nil,
                              workspace: [String: Any]? = nil, submission: String? = nil) {
    guard let active = session, !identity.isEmpty else {
      result(failure())
      return
    }
    if command == .logout {
      retainedAccounts.removeAll { $0.user == identity["id"] && $0.digest == signInDigest }
    }
    let storageCleared = command != .logout || SavedAccount.remove()
    sequence += 1
    let next = sequence
    let selected = identity
    io.async {
      var fields: [String: Any] = ["operation": command.rawValue, "sequence": next]
      if let poll { fields["poll"] = poll }
      if let nickname { fields["nickname"] = nickname }
      if let submission { fields["submission"] = submission }
      if let workspace { fields["request"] = workspace }
      let response = try? active.accountRequest(
        fields,
        sequence: next, state: command.state, identity: selected, pixels: pixels
      )
      let ending = command == .logout || response == nil
      if ending { active.cancel() }
      let closed = ending && active.join()
      DispatchQueue.main.async {
        let current = self.session === active
        if current, ending { self.end() }
        if command == .logout && !storageCleared {
          result(self.failure("account_storage_failed"))
        } else if let response, command == .logout ? closed : current && active.running {
          if command == .profile, let nickname = response.nickname, let mailbox = response.mailbox, let moderation = response.moderation {
            let image: Any = response.pixels.map { FlutterStandardTypedData(bytes: $0) as Any } ?? NSNull()
            result(["traffic": response.traffic, "pixels": image, "nickname": nickname, "mailbox": mailbox, "moderation": moderation])
          } else if command == .setAvatar {
            result(["traffic": response.traffic, "published": response.published as Any? ?? NSNull()])
          } else if command == .setNickname || command == .withdrawAvatar, let accepted = response.accepted {
            result(["traffic": response.traffic, "accepted": accepted])
          } else if command == .announcement {
            result(response.announcement)
          } else if command == .workspace {
            guard let workspace = response.workspace,
                  let bytes = try? JSONSerialization.data(withJSONObject: workspace, options: [.withoutEscapingSlashes]),
                  let text = String(data: bytes, encoding: .utf8)
            else { result(self.failure()); return }
            result(text)
          } else {
            result(response.traffic)
          }
        } else {
          result(self.failure())
        }
      }
    }
  }

  private static let passwordFields = ["title", "submit", "cancel", "newPassword", "repeatPassword",
    "invalidPassword", "passwordMismatch"]

  private func changePassword(_ raw: Any?, _ result: @escaping FlutterResult) {
    guard let (owner, labels) = arguments(raw, keys: Self.passwordFields + ["currentPassword", "showInput", "hideInput"], authenticated: true),
          administrator == nil, let active = session, active.running,
          let digest = signInDigest, let who = identity["id"], let window,
          AccountSession.protectInput() else { result(failure()); return }
    let form = PasswordForm(labels: labels)
    sheet = form.alert.window
    form.alert.window.sharingType = screenPrivacyEnabled ? .none : .readOnly
    form.onSubmit = { [weak window, weak form] _, proposed in
      guard let window, let form else { return }
      form.replacement = proposed
      window.endSheet(form.alert.window, returnCode: .OK)
    }
    form.alert.beginSheetModal(for: window) { [weak self] reply in
      let old = form.account.stringValue
      let proposed = form.replacement
      form.clear()
      guard let self, self.session === active, self.attempt == owner else {
        result(nil); return
      }
      self.sheet = nil
      guard reply == .OK, let proposed else { result(nil); return }
      self.changingPassword = true
      self.sequence += 1
      let next = self.sequence
      let selected = self.identity
      self.io.async {
        let receipt = try? active.replacePassword(old, newPassword: proposed, sequence: next, identity: selected)
        if let receipt, receipt.password == nil {
          DispatchQueue.main.async {
            self.changingPassword = false
            guard self.attempt == owner else { result(nil); return }
            if self.session === active && !active.running { self.end() }
            result(self.failure("account_password_rejected"))
          }
          return
        }
        if receipt == nil { active.cancel() }
        let closed = active.join()
        let cleared = self.clearSavedPasswordSession(digest, user: who)
        DispatchQueue.main.async {
          self.changingPassword = false
          guard self.attempt == owner else { result(nil); return }
          self.retainedAccounts.removeAll { $0.user == who && $0.digest == digest }
          if self.session === active { self.end() }
          guard receipt?.password != nil else {
            result(self.failure("account_password_change_unknown")); return
          }
          if !closed { result(self.failure("account_password_change_unknown")) }
          else if !cleared { result(self.failure("account_storage_failed")) }
          else { result(true) }
        }
      }
    }
  }

  private func clearSavedPasswordSession(_ digest: String, user: String) -> Bool {
    do {
      return try SavedAccount.read(digest)?.user != user || SavedAccount.remove()
    } catch {
      return false
    }
  }

  private func readSavedAccount(_ digest: String, attempt: Int) -> SavedAccount? {
    do {
      return try SavedAccount.read(digest)
    } catch let error as NSError {
      channel?.invokeMethod(error.code == Int(errSecMissingEntitlement) ? "sessionSigningRequired" : "sessionStorageUnavailable",
                           arguments: attempt)
      return nil
    }
  }

  private func remember(_ account: SavedAccount, attempt: Int) {
    switch account.save() {
    case errSecSuccess: break
    case errSecMissingEntitlement:
      channel?.invokeMethod("sessionSigningRequired", arguments: attempt)
    default:
      channel?.invokeMethod("sessionStorageUnavailable", arguments: attempt)
    }
  }

  private func end() {
    canReattach = false
    let id = attempt
    attempt = nil
    cancelAccountForm?()
    cancelAccountForm = nil
    if let sheet, let window, sheet.sheetParent === window { window.endSheet(sheet) }
    sheet = nil
    accountFormWindow = nil
    retireParticipant()
    session?.cancel()
    session = nil
    identity = [:]
    signInSelection = nil
    sequence = 0
    administrator = nil
    recovery = nil
    if let id, previousAccount == nil {
      if let channel { channel.invokeMethod("ended", arguments: id) }
      else { traySessionEnded() }
    }
  }

  private func failure(_ code: String = "account_connection_failed") -> FlutterError {
    FlutterError(code: code, message: nil, details: nil)
  }

}

/// The single saved account is scoped to this install and exact server profile.
private struct SavedAccount: Codable, Equatable {
  let user: String
  let digest: String
  let token: String

  private static let item: [String: Any] = [
    kSecClass as String: kSecClassGenericPassword,
    kSecAttrService as String: "app.ekdys.account",
    kSecAttrAccount as String: "remembered-session",
    kSecUseDataProtectionKeychain as String: true,
    kSecAttrSynchronizable as String: false,
  ]

  private static var query: [String: Any] {
    let context = LAContext()
    context.interactionNotAllowed = true
    return item.merging([kSecUseAuthenticationContext as String: context]) { old, _ in old }
  }

  static func token() -> String {
    SymmetricKey(size: .bits256).withUnsafeBytes {
      $0.map { String(format: "%02x", $0) }.joined()
    }
  }

  static var hasSignedApplicationIdentity: Bool {
    guard let task = SecTaskCreateFromSelf(nil), let bundleID = Bundle.main.bundleIdentifier,
          let application = SecTaskCopyValueForEntitlement(task, "com.apple.application-identifier" as CFString, nil) as? String,
          let team = SecTaskCopyValueForEntitlement(task, "com.apple.developer.team-identifier" as CFString, nil) as? String
    else { return false }
    return !team.isEmpty && application.hasSuffix(".\(bundleID)")
  }

  static func needsSetup() -> Bool {
    SecItemCopyMatching(query as CFDictionary, nil) == errSecItemNotFound
  }

  static func read(_ digest: String) throws -> SavedAccount? {
    var result: CFTypeRef?
    let query = self.query.merging([kSecReturnData as String: true]) { old, _ in old }
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess, var bytes = result as? Data else {
      throw NSError(domain: NSOSStatusErrorDomain, code: Int(status == errSecSuccess ? errSecDecode : status))
    }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    guard bytes.count <= 256, let saved = try? JSONDecoder().decode(Self.self, from: bytes),
          AccountSession.hex(saved.digest, length: 32) != nil, AccountLogin.validAccount(saved.user),
          AccountSession.hex(saved.token, length: 32) != nil else {
      throw NSError(domain: NSOSStatusErrorDomain, code: Int(errSecDecode))
    }
    return saved.digest == digest ? saved : nil
  }

  func save() -> OSStatus {
    guard var bytes = try? JSONEncoder().encode(self) else { return errSecParam }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    let query = Self.query
    let values: [String: Any] = [
      kSecValueData as String: bytes,
      kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    ]
    let updated = SecItemUpdate(query as CFDictionary, values as CFDictionary)
    guard updated == errSecItemNotFound else { return updated }
    let attributes = query.merging(values) { first, _ in first }
    let added = SecItemAdd(attributes as CFDictionary, nil)
    if added == errSecDuplicateItem {
      return SecItemUpdate(query as CFDictionary, values as CFDictionary)
    }
    return added
  }

  static func remove() -> Bool {
    let status = SecItemDelete(query as CFDictionary)
    return status == errSecSuccess || status == errSecItemNotFound
  }
}

/// Secure AppKit inputs and a compact, adaptive system sheet.
/// Keep the value in just the active AppKit control, retaining the native
/// secure field editor for masked entry and restoring it when the window hides.
private final class SecretEditor: NSObject {
  let secure = NSSecureTextField()
  let plain = NSTextField()
  let eye = NSButton()
  var field: NSTextField { plain.isHidden ? secure : plain }
  private let showLabel: String
  private let hideLabel: String

  init(_ labels: [String: String]) {
    showLabel = labels["showInput"]!
    hideLabel = labels["hideInput"]!
    super.init()
    plain.isHidden = true
    plain.allowsEditingTextAttributes = false
    plain.allowsCharacterPickerTouchBarItem = false
    eye.isBordered = false
    eye.imagePosition = .imageOnly
    eye.target = self
    eye.action = #selector(toggle)
    updateEye()
  }

  func watch(_ window: NSWindow) {
    NotificationCenter.default.addObserver(self, selector: #selector(mask), name: NSWindow.didResignKeyNotification, object: window)
  }

  private func updateEye() {
    let label = plain.isHidden ? showLabel : hideLabel
    eye.image = NSImage(systemSymbolName: plain.isHidden ? "eye" : "eye.slash", accessibilityDescription: label)
    eye.toolTip = label
    eye.setAccessibilityLabel(label)
  }

  @objc func mask() {
    if !plain.isHidden { swap(focus: false) }
  }
  @objc private func toggle() {
    if field.isEnabled { swap(focus: true) }
  }

  private func swap(focus: Bool) {
    let old = field
    let next = old === secure ? plain : secure
    let editor = old.currentEditor()
    let selection = editor?.selectedRange
    let value = editor?.string ?? old.stringValue
    let window = old.window
    if editor != nil { window?.makeFirstResponder(nil) }
    next.stringValue = value
    next.placeholderString = old.placeholderString
    next.setAccessibilityLabel(old.placeholderString)
    next.isEnabled = old.isEnabled
    next.nextKeyView = old.nextKeyView
    old.stringValue = ""
    old.isHidden = true
    next.isHidden = false
    updateEye()
    if focus {
      window?.makeFirstResponder(next)
      if let text = next.currentEditor() as? NSTextView {
        text.allowsUndo = false
        text.isAutomaticTextCompletionEnabled = false
        text.isAutomaticSpellingCorrectionEnabled = false
        text.isContinuousSpellCheckingEnabled = false
        text.isAutomaticQuoteSubstitutionEnabled = false
        text.isAutomaticDashSubstitutionEnabled = false
        if let selection, NSMaxRange(selection) <= (value as NSString).length { text.setSelectedRange(selection) }
      }
    }
  }
}

private final class SignInSheet: NSObject, NSTextFieldDelegate {
  private enum Mode: Int { case login, registration, recovery }

  final class CodeAnswer {
    typealias Value = (code: String, password: String?)
    private let semaphore = DispatchSemaphore(value: 0)
    private var value: Value?
    func complete(_ answer: Value?) {
      value = answer
      semaphore.signal()
    }
    func wait(until deadline: DispatchTime) -> Value? {
      guard semaphore.wait(timeout: deadline) == .success else { return nil }
      return value
    }
  }

  static func validEmailLabels(_ labels: [String: String]) -> Bool {
    let keys = ["mailbox", "registrationCode", "recoveryCode", "send", "sendApplication", "approvalRetry", "codeExpires", "deliveryUnknown",
      "recoveryDelivery", "verificationRetry", "registrationEnded", "recoveryEnded", "registrationFailed",
      "recoveryFailed", "registrationUnknown", "recoveryUnknown", "registrationSent", "created", "recovered",
      "pending-approval", "waitingApproval", "approved", "rejected", "not-submitted", "email-unavailable", "mail-not-configured", "email-route-unavailable", "mailbox-in-use", "invalid", "confirm",
      "newPassword", "repeatPassword", "invalidPassword", "passwordMismatch"]
    return labels.count == keys.count && keys.allSatisfy { key in
      labels[key].map { !$0.isEmpty && $0.utf8.count <= 4096 && !$0.utf8.contains(0) } == true
    }
  }

  let panel: NSWindow
  let account = NSTextField()
  private lazy var passwordEditor = SecretEditor(labels)
  var password: NSTextField { passwordEditor.field }
  private let mailbox = NSTextField()
  private lazy var codeEditor = SecretEditor(labels)
  private var code: NSTextField { codeEditor.field }
  private lazy var newPasswordEditor = SecretEditor(labels)
  private var newPassword: NSTextField { newPasswordEditor.field }
  private lazy var repeatedEditor = SecretEditor(labels)
  private var repeated: NSTextField { repeatedEditor.field }
  private let modes = NSSegmentedControl()
  private let submitButton = NSButton()
  private let sendButton = NSButton()
  private lazy var cancelButton = NSButton(title: labels["cancel"]!, target: self, action: #selector(cancel))
  private let notice = NSTextField(wrappingLabelWithString: "")
  private let noticeBox = NSBox()
  private lazy var noticeHeight = noticeBox.heightAnchor.constraint(equalToConstant: 0)
  private let content = NSStackView()
  private let width: CGFloat = 365
  private let labels: [String: String]
  private let email: [String: String]?
  private var fields: [(NSTextField, NSBox)] = []
  private var signInRows: [NSView] = []
  private var mailRows: [NSView] = []
  private var mode = Mode.login
  private var registration: (mailbox: String, state: String)?
  private var progressMailbox: String?
  private var busy = false
  private var submitting = false
  private var answer: CodeAnswer?
  private var cooldown: DispatchTime?
  private var cooldownTimer: Timer?
  private var approvalTimer: Timer?
  private var approvalDelay: TimeInterval = 8
  private var queryingApproval = false
  private var mailConfigured: Bool
  private let approvalRequired: Bool
  var requestEmail: ((Bool, String, Bool, Bool) -> Void)?
  var select: ((NSApplication.ModalResponse) -> Void)?

  init(labels: [String: String], emailLabels: [String: String]? = nil, initialAccount: String,
       pendingMailbox: String? = nil,
       mailConfigured: Bool = true, approvalRequired: Bool = false,
       standalone: Bool = false) {
    self.labels = labels
    self.mailConfigured = mailConfigured
    self.approvalRequired = approvalRequired
    email = emailLabels
    panel = standalone
      ? NSWindow(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
      : NSPanel(contentRect: .zero, styleMask: [.titled], backing: .buffered, defer: true)
    super.init()
    content.orientation = .vertical
    content.alignment = .centerX
    content.spacing = 12
    content.edgeInsets = NSEdgeInsets(top: 24, left: 28, bottom: 20, right: 28)
    let header = Self.header(title: labels["title"]!, origin: labels["origin"]!, width: width)
    content.addArrangedSubview(header)
    content.setCustomSpacing(18, after: header)
    if email != nil {
      modes.segmentCount = 3
      modes.trackingMode = .selectOne
      modes.target = self
      modes.action = #selector(modeChanged(_:))
      for (index, key) in ["submit", "register", "forgotPassword"].enumerated() {
        modes.setLabel(labels[key]!, forSegment: index)
        modes.setWidth(width / 3 - 5, forSegment: index)
      }
      content.addArrangedSubview(modes)
      content.setCustomSpacing(16, after: modes)
    }

    func field(_ input: NSTextField, _ label: String, fullWidth: Bool = true, secret: SecretEditor? = nil) -> NSBox {
      let box = Self.outlinedField(input, caption: label, width: fullWidth ? width : nil, secret: secret)
      if let secret {
        secret.watch(panel)
        secret.plain.delegate = self
        fields.append((secret.plain, box))
      }
      fields.append((input, box))
      input.delegate = self
      return box
    }
    signInRows = [field(account, labels["id"]!), field(password, labels["password"]!, secret: passwordEditor)]
    signInRows.forEach(content.addArrangedSubview)
    account.stringValue = initialAccount
    account.nextKeyView = password
    if let email {
      let codeField = field(code, email["registrationCode"]!, fullWidth: false, secret: codeEditor)
      sendButton.target = self
      sendButton.action = #selector(sendCode)
      sendButton.controlSize = .large
      sendButton.bezelStyle = .rounded
      sendButton.setContentHuggingPriority(.required, for: .horizontal)
      sendButton.setContentCompressionResistancePriority(.required, for: .horizontal)
      sendButton.font = .monospacedDigitSystemFont(ofSize: NSFont.systemFontSize(for: .large), weight: .regular)
      sendButton.widthAnchor.constraint(greaterThanOrEqualToConstant: 116).isActive = true
      let codeRow = NSStackView(views: [codeField, sendButton])
      codeRow.orientation = .horizontal
      codeRow.alignment = .centerY
      codeRow.spacing = 8
      codeRow.widthAnchor.constraint(equalToConstant: width).isActive = true
      mailRows = [field(mailbox, email["mailbox"]!), codeRow,
                  field(newPassword, email["newPassword"]!, secret: newPasswordEditor), field(repeated, email["repeatPassword"]!, secret: repeatedEditor)]
      mailRows.prefix(2).forEach(content.addArrangedSubview)
      if let pendingMailbox {
        registration = (pendingMailbox, "pending-approval")
        mailbox.stringValue = pendingMailbox
      } else if AccountLogin.validMailbox(initialAccount) {
        mailbox.stringValue = initialAccount
      }
      mailbox.nextKeyView = code
    }

    notice.font = .systemFont(ofSize: 14)
    notice.textColor = .labelColor
    notice.preferredMaxLayoutWidth = width - 24
    noticeHeight.isActive = true
    noticeBox.boxType = .custom
    noticeBox.cornerRadius = 8
    noticeBox.borderWidth = 1
    noticeBox.borderColor = .controlAccentColor
    noticeBox.fillColor = .controlBackgroundColor
    noticeBox.contentView = notice
    noticeBox.contentViewMargins = NSSize(width: 12, height: 8)
    noticeBox.widthAnchor.constraint(equalToConstant: width).isActive = true
    noticeBox.isHidden = true
    content.addArrangedSubview(noticeBox)
    mailRows.dropFirst(2).forEach(content.addArrangedSubview)
    submitButton.target = self
    submitButton.action = #selector(submit)
    submitButton.keyEquivalent = "\r"
    submitButton.controlSize = .large
    submitButton.bezelStyle = .rounded
    submitButton.font = .systemFont(ofSize: 15, weight: .semibold)
    submitButton.widthAnchor.constraint(equalToConstant: width).isActive = true
    submitButton.heightAnchor.constraint(equalToConstant: 44).isActive = true
    content.addArrangedSubview(submitButton)
    cancelButton.isBordered = false
    cancelButton.keyEquivalent = "\u{1b}"
    content.addArrangedSubview(cancelButton)

    panel.isRestorable = false
    panel.sharingType = standalone ? .readOnly : .none
    panel.titleVisibility = .hidden
    panel.titlebarAppearsTransparent = true
    panel.contentView = content
    render()
    panel.initialFirstResponder = initialAccount.isEmpty ? account : password
  }

  private var mailboxAddress: String? {
    let entered = mailbox.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    guard AccountLogin.validMailbox(entered), let separator = entered.lastIndex(of: "@") else { return nil }
    return String(entered[...separator]) + entered[entered.index(after: separator)...].lowercased()
  }

  private var registrationState: String? {
    registration?.mailbox == mailboxAddress ? registration?.state : nil
  }

  private var remainingSeconds: UInt64 {
    guard let cooldown else { return 0 }
    let now = DispatchTime.now().uptimeNanoseconds
    guard cooldown.uptimeNanoseconds > now else { return 0 }
    return (cooldown.uptimeNanoseconds - now + 999_999_999) / 1_000_000_000
  }
  private var coolingDown: Bool { remainingSeconds > 0 }
  var verificationExpired: Bool { cooldown != nil && !coolingDown }
  private var checkingApproval: Bool { mode == .registration && registrationState == "pending-approval" }
  private var requestingApproval: Bool {
    mode == .registration && approvalRequired && registrationState == nil
  }
  private var canRequestMail: Bool {
    requestEmail != nil && mailboxAddress != nil && (mailConfigured || requestingApproval || checkingApproval)
      && !busy && !coolingDown
      && !(mode == .registration && ["rejected", "mailbox-in-use"].contains(registrationState ?? ""))
  }

  private var codeInput: String? {
    let raw = code.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
    if mode == .recovery {
      let entered = raw.uppercased()
      return raw.utf8.allSatisfy { $0 < 128 } && entered.utf8.count == 16
        && entered.utf8.allSatisfy("ABCDEFGHJKLMNPQRSTUVWXYZ23456789".utf8.contains) ? entered : nil
    }
    return raw.utf8.count == 8 && raw.utf8.allSatisfy { (48...57).contains($0) } ? raw : nil
  }

  private func render() {
    signInRows.forEach { $0.isHidden = mode != .login }
    mailRows.forEach { $0.isHidden = mode == .login }
    if email != nil {
      modes.selectedSegment = mode.rawValue
      modes.isEnabled = !busy
    }
    let canVerify = answer != nil && coolingDown && codeInput != nil
      && AccountLogin.validUserPassword(newPassword.stringValue)
      && newPassword.stringValue.utf8.elementsEqual(repeated.stringValue.utf8)
    switch mode {
    case .login:
      submitButton.title = labels["submit"]!
      submitButton.isEnabled = !account.stringValue.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
        && !password.stringValue.isEmpty
    case .registration:
      submitButton.title = labels["register"]!
      submitButton.isEnabled = canVerify
    case .recovery:
      submitButton.title = email!["confirm"]!
      submitButton.isEnabled = canVerify
    }
    if let email, mode != .login {
      let label = email[mode == .recovery ? "recoveryCode" : "registrationCode"]!
      code.placeholderString = label
      code.setAccessibilityLabel(label)
      updateSendTitle()
      sendButton.isEnabled = canRequestMail && !checkingApproval
    }
    mailbox.isEnabled = requestEmail != nil && !busy
    let canEnterPassword = (mode == .recovery && requestEmail != nil) || answer != nil
    newPassword.isEnabled = canEnterPassword
    repeated.isEnabled = canEnterPassword
    code.nextKeyView = newPassword
    newPassword.nextKeyView = repeated
    repeated.nextKeyView = submitButton
    code.isEnabled = answer != nil
    for input in [codeEditor, newPasswordEditor, repeatedEditor] { input.eye.isEnabled = input.field.isEnabled }
    cancelButton.isEnabled = !submitting
    scheduleApproval()
    resize()
  }

  private func scheduleApproval() {
    guard checkingApproval, canRequestMail else {
      approvalTimer?.invalidate()
      approvalTimer = nil
      return
    }
    guard approvalTimer == nil else { return }
    approvalTimer = Timer.scheduledTimer(withTimeInterval: approvalDelay, repeats: false) { [weak self] _ in
      guard let self else { return }
      self.approvalTimer = nil
      guard self.panel.isVisible, !self.panel.isMiniaturized, !NSApp.isHidden else { self.scheduleApproval(); return }
      guard self.checkingApproval, self.canRequestMail, let address = self.mailboxAddress else { return }
      self.progressMailbox = address
      self.queryingApproval = true
      self.busy = true
      self.render()
      self.requestEmail?(false, address, true, false)
    }
  }

  private func updateSendTitle() {
    guard let email else { return }
    let remaining = remainingSeconds
    if remaining > 0 {
      let time = String(format: "%llu:%02llu", remaining / 60, remaining % 60)
      sendButton.title = email["codeExpires"]!.replacingOccurrences(of: "{time}", with: time)
    } else {
      let key = checkingApproval ? "waitingApproval" : requestingApproval ? "sendApplication" : "send"
      sendButton.title = email[key]!
    }
  }

  private func showNotice(_ message: String, error: Bool = false, field: NSTextField? = nil) {
    if error {
      showAccountError(on: panel, title: labels["title"]!, message: message,
                       dismiss: labels["cancel"]!, focus: field)
      render()
      return
    }
    let changed = notice.stringValue != message
    notice.stringValue = message
    if changed && !message.isEmpty {
      noticeHeight.constant = notice.intrinsicContentSize.height + 16
    }
    noticeBox.isHidden = message.isEmpty
    if let field { panel.makeFirstResponder(field) }
    if changed && !message.isEmpty {
      NSAccessibility.post(element: panel, notification: .announcementRequested,
                           userInfo: [.announcement: message, .priority: NSAccessibilityPriorityLevel.high.rawValue])
    }
    render()
  }

  func awaitCode(_ prompt: AccountSession.RegistrationCodePrompt, deadline: DispatchTime, reply: CodeAnswer) {
    if mode == .registration, let address = progressMailbox { registration = (address, "approved") }
    answer = reply
    submitting = false
    cooldown = deadline
    if cooldownTimer == nil {
      cooldownTimer = Timer.scheduledTimer(withTimeInterval: 1, repeats: true) { [weak self] timer in
        guard let self else { timer.invalidate(); return }
        if self.coolingDown {
          self.updateSendTitle()
        } else {
          timer.invalidate()
          self.cooldownTimer = nil
          self.answer?.complete(nil)
          self.answer = nil
          self.render()
        }
      }
    }
    let key: String
    switch prompt {
    case .retry: key = "verificationRetry"
    case .sent: key = mode == .recovery ? "recoveryDelivery" : "registrationSent"
    case .deliveryUnknown: key = mode == .recovery ? "recoveryDelivery" : "deliveryUnknown"
    }
    showNotice(email![key]!, error: prompt == .retry)
    panel.makeFirstResponder(code)
  }

  func emailFailed(_ message: String) {
    if queryingApproval {
      queryingApproval = false
      busy = false
      approvalDelay = min(approvalDelay * 2, 60)
      showNotice(email!["approvalRetry"]!)
      return
    }
    answer?.complete(nil)
    answer = nil
    busy = false
    submitting = false
    code.stringValue = ""
    newPassword.stringValue = ""
    repeated.stringValue = ""
    showNotice(message, error: true)
  }

  func emailStatus(_ state: String) {
    if queryingApproval && !["pending-approval", "approved", "rejected", "not-submitted"].contains(state) {
      emailFailed(email!["approvalRetry"]!)
      return
    }
    approvalDelay = queryingApproval && state == "pending-approval" ? min(30, approvalDelay * 2) : 8
    queryingApproval = false
    let key: String
    switch state {
    case "pending-approval", "approved", "rejected":
      if let address = progressMailbox { registration = (address, state) }
      key = state
    case "not-submitted":
      registration = nil
      key = state
    case "mail-not-configured":
      mailConfigured = false
      fallthrough
    case "email-unavailable":
      emailFailed(email![state]!)
      return
    case "mailbox-in-use":
      if let address = progressMailbox { registration = (address, state) }
      stopCooldown()
      emailFailed(email![state]!)
      return
    case "verification-ended":
      emailFailed(email![mode == .recovery ? "recoveryEnded" : "registrationEnded"]!)
      return
    default:
      emailFailed(email![mode == .recovery ? "recoveryFailed" : "registrationFailed"]!)
      return
    }
    busy = false
    submitting = false
    showNotice(state == "approved" ? registrationNotice : email![key]!)
  }

  func emailFinished(mailbox: String, notice: String) {
    if mode == .registration { registration = nil }
    answer?.complete(nil)
    answer = nil
    busy = false
    submitting = false
    stopCooldown()
    account.stringValue = mailbox
    switchMode(.login)
    showNotice(notice)
    panel.makeFirstResponder(password)
  }

  private func stopCooldown() {
    cooldown = nil
    cooldownTimer?.invalidate()
    cooldownTimer = nil
  }

  private func switchMode(_ selected: Mode) {
    panel.makeFirstResponder(nil)
    [password, code, newPassword, repeated].forEach { $0.stringValue = "" }
    [passwordEditor, codeEditor, newPasswordEditor, repeatedEditor].forEach { $0.mask() }
    mode = selected
    if selected != .login && requestEmail == nil {
      showNotice(email!["email-route-unavailable"]!)
      panel.makeFirstResponder(nil)
      return
    }
    if selected == .registration {
      showNotice(registrationNotice)
    } else {
      showNotice(selected == .recovery && !mailConfigured ? email!["mail-not-configured"]! : "")
    }
    panel.makeFirstResponder(selected == .login ? account : mailbox)
  }

  @objc private func modeChanged(_ control: NSSegmentedControl) {
    guard !busy, let selected = Mode(rawValue: control.selectedSegment), selected != mode else { return }
    switchMode(selected)
  }

  @objc private func sendCode() { startMail() }

  private func chosenPassword() -> String? {
    let chosen = newPassword.stringValue
    guard AccountLogin.validUserPassword(chosen) else {
      showNotice(email!["invalidPassword"]!, error: true, field: newPassword)
      return nil
    }
    guard chosen.utf8.elementsEqual(repeated.stringValue.utf8) else {
      showNotice(email!["passwordMismatch"]!, error: true, field: repeated)
      return nil
    }
    return chosen
  }

  private func startMail() {
    guard let requestEmail, canRequestMail, !checkingApproval, panel.makeFirstResponder(nil) else { return }
    guard let address = mailboxAddress else { showNotice(email!["invalid"]!, error: true, field: mailbox); return }
    progressMailbox = address
    cooldown = nil
    busy = true
    showNotice("")
    requestEmail(mode == .recovery, address, false, requestingApproval)
  }

  @objc private func submit() {
    guard submitButton.isEnabled, panel.makeFirstResponder(nil) else { return }
    if mode == .login {
      let name = account.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
      guard AccountLogin.validLoginName(name) else {
        showNotice(labels["invalidAccount"]!, error: true, field: account); return
      }
      guard AccountLogin.validUserPassword(password.stringValue) else {
        showNotice(labels["invalidPassword"]!, error: true, field: password); return
      }
      select?(.OK)
      return
    }
    guard let answer, let entered = codeInput else { return }
    guard let chosen = chosenPassword() else { return }
    self.answer = nil
    submitting = true
    code.stringValue = ""
    render()
    answer.complete((entered, chosen))
  }

  @objc private func cancel() { if !submitting { select?(.cancel) } }

  func clear() {
    approvalTimer?.invalidate()
    approvalTimer = nil
    stopCooldown()
    answer?.complete(nil)
    answer = nil
    requestEmail = nil
    [account, password, mailbox, code, newPassword, repeated].forEach { $0.stringValue = "" }
  }

  static func header(title heading: String, origin address: String, width: CGFloat) -> NSStackView {
    func label(_ text: String, font: NSFont, color: NSColor = .labelColor) -> NSTextField {
      let view = NSTextField(wrappingLabelWithString: text)
      view.font = font
      view.textColor = color
      view.preferredMaxLayoutWidth = width
      return view
    }
    let header = NSStackView()
    header.orientation = .vertical
    header.alignment = .centerX
    header.spacing = 6
    let logo = NSImageView(image: NSApplication.shared.applicationIconImage)
    logo.imageScaling = .scaleProportionallyUpOrDown
    logo.setAccessibilityElement(false)
    NSLayoutConstraint.activate([
      logo.widthAnchor.constraint(equalToConstant: 56),
      logo.heightAnchor.constraint(equalToConstant: 56),
    ])
    header.addArrangedSubview(logo)
    header.setCustomSpacing(10, after: logo)
    let title = label(heading, font: .systemFont(ofSize: 26, weight: .semibold))
    title.alignment = .center
    header.addArrangedSubview(title)
    let origin = label(address, font: .systemFont(ofSize: 12), color: .secondaryLabelColor)
    origin.alignment = .center
    origin.maximumNumberOfLines = 2
    header.addArrangedSubview(origin)
    header.widthAnchor.constraint(equalToConstant: width).isActive = true
    return header
  }

  static func outlinedField(_ field: NSTextField, caption: String, width: CGFloat? = nil, secret: SecretEditor? = nil) -> NSBox {
    let outline = NSBox()
    outline.boxType = .custom
    outline.cornerRadius = 8
    outline.borderColor = .separatorColor
    outline.borderWidth = 1
    outline.fillColor = .controlBackgroundColor
    outline.contentViewMargins = .zero
    let inset = NSView()
    outline.contentView = inset
    let end: NSLayoutXAxisAnchor
    if let eye = secret?.eye {
      eye.translatesAutoresizingMaskIntoConstraints = false
      inset.addSubview(eye)
      NSLayoutConstraint.activate([
        eye.trailingAnchor.constraint(equalTo: inset.trailingAnchor, constant: -4),
        eye.widthAnchor.constraint(equalToConstant: 36),
        eye.heightAnchor.constraint(equalTo: inset.heightAnchor),
        eye.centerYAnchor.constraint(equalTo: inset.centerYAnchor),
      ])
      end = eye.leadingAnchor
    } else { end = inset.trailingAnchor }
    outline.heightAnchor.constraint(equalToConstant: 38).isActive = true
    for field in [field, secret?.plain].compactMap({ $0 }) {
      field.font = .systemFont(ofSize: 15)
      field.placeholderString = caption
      field.isEditable = true
      field.isSelectable = true
      field.isBezeled = false
      field.focusRingType = .none
      field.drawsBackground = false
      field.cell?.usesSingleLineMode = true
      field.cell?.isScrollable = true
      field.setAccessibilityLabel(caption)
      field.translatesAutoresizingMaskIntoConstraints = false
      inset.addSubview(field)
      NSLayoutConstraint.activate([
        field.leadingAnchor.constraint(equalTo: inset.leadingAnchor, constant: 13),
        field.trailingAnchor.constraint(equalTo: end, constant: secret == nil ? -13 : -2),
        field.centerYAnchor.constraint(equalTo: inset.centerYAnchor),
      ])
    }
    if let width { outline.widthAnchor.constraint(equalToConstant: width).isActive = true }
    return outline
  }

  private func updateFieldFocus() {
    for (field, outline) in fields where !field.isHidden {
      let focused = field.currentEditor() != nil
      outline.borderColor = focused ? .controlAccentColor : .separatorColor
      outline.borderWidth = focused ? 2 : 1
    }
  }

  func controlTextDidBeginEditing(_ notification: Notification) { updateFieldFocus() }
  func controlTextDidEndEditing(_ notification: Notification) {
    DispatchQueue.main.async { [weak self] in self?.updateFieldFocus() }
  }

  private var registrationNotice: String {
    if let state = registrationState, let status = email?[state] {
      if state == "approved" && !mailConfigured {
        return status + "\n" + email!["mail-not-configured"]!
      }
      return status
    }
    return mailConfigured || requestingApproval ? "" : email?["mail-not-configured"] ?? ""
  }

  func controlTextDidChange(_ notification: Notification) {
    if notification.object as? NSTextField === mailbox && mode == .registration {
      showNotice(registrationNotice)
    } else {
      render()
    }
  }

  private func resize() {
    let height = content.fittingSize.height
    let margins = content.edgeInsets
    let size = NSSize(width: width + margins.left + margins.right, height: height)
    let current = panel.frame
    var frame = panel.frameRect(forContentRect: NSRect(origin: .zero, size: size))
    frame.origin = NSPoint(x: current.minX, y: current.maxY - frame.height)
    if let screen = panel.screen, panel.isVisible {
      frame.origin.y = max(frame.minY, screen.visibleFrame.minY)
    }
    if frame.size != current.size { panel.setFrame(frame, display: true, animate: false) }
  }
}

private func showAccountError(on parent: NSWindow, title: String, message: String,
                              dismiss: String, focus: NSTextField?) {
  let alert = NSAlert()
  alert.alertStyle = .warning
  alert.messageText = title
  alert.informativeText = message
  alert.addButton(withTitle: dismiss)
  alert.window.sharingType = parent.sharingType
  alert.beginSheetModal(for: parent) { [weak parent, weak focus] _ in
    if let focus { parent?.makeFirstResponder(focus) }
  }
}

/// The signed-in password replacement stays on its authenticated path.
private final class PasswordForm: NSObject {
  let alert = NSAlert()
  private lazy var accountEditor = SecretEditor(labels)
  var account: NSTextField { accountEditor.field }
  private lazy var passwordEditor = SecretEditor(labels)
  private var password: NSTextField { passwordEditor.field }
  private lazy var repeatedEditor = SecretEditor(labels)
  private var repeated: NSTextField { repeatedEditor.field }
  private let message = NSTextField(wrappingLabelWithString: "")
  private let labels: [String: String]
  var onSubmit: ((String, String) -> Void)?
  var replacement: String?

  init(labels: [String: String]) {
    self.labels = labels
    super.init()
    alert.messageText = labels["title"]!
    let content = NSStackView()
    content.orientation = .vertical
    content.alignment = .leading
    content.spacing = 12
    let width: CGFloat = 365
    for (editor, key) in [(accountEditor, "currentPassword"), (passwordEditor, "newPassword"), (repeatedEditor, "repeatPassword")] {
      editor.watch(alert.window)
      content.addArrangedSubview(SignInSheet.outlinedField(editor.secure, caption: labels[key]!, width: width, secret: editor))
    }
    message.font = .systemFont(ofSize: 12)
    message.textColor = .secondaryLabelColor
    message.preferredMaxLayoutWidth = width
    message.widthAnchor.constraint(equalToConstant: width).isActive = true
    message.heightAnchor.constraint(equalToConstant: 34).isActive = true
    message.stringValue = labels["invalidPassword"]!
    content.addArrangedSubview(message)
    content.frame.size = content.fittingSize
    alert.accessoryView = content
    let submit = alert.addButton(withTitle: labels["submit"]!)
    submit.target = self
    submit.action = #selector(confirm)
    alert.addButton(withTitle: labels["cancel"]!)
    alert.window.initialFirstResponder = account
  }

  func clear() {
    onSubmit = nil
    replacement = nil
    [account, password, repeated].forEach { $0.stringValue = "" }
  }

  @objc private func confirm() {
    guard alert.window.makeFirstResponder(nil) else { return }
    let proposed = password.stringValue
    for field in [account, password] where !AccountLogin.validUserPassword(field.stringValue) {
      showAccountError(on: alert.window, title: labels["title"]!,
                       message: labels["invalidPassword"]!, dismiss: labels["cancel"]!, focus: field)
      return
    }
    guard proposed.utf8.elementsEqual(repeated.stringValue.utf8) else {
      showAccountError(on: alert.window, title: labels["title"]!,
                       message: labels["passwordMismatch"]!, dismiss: labels["cancel"]!, focus: repeated)
      return
    }
    onSubmit?(account.stringValue, proposed)
  }
}
