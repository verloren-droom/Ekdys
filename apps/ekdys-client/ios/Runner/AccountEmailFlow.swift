import UIKit

/// Owns the email pages and one cancellable registration exchange.
final class AccountEmailFlow {
  private enum Page: Int { case login, register, recover }

  private weak var form: AccountForm?
  private let labels: [String: String]
  private let email: [String: String]
  private let registration: AccountRegistration
  private let exchange: DispatchQueue
  private let profile: String
  private let digest: String
  private let deployment: String
  private let approvalRequired: Bool
  private var mailConfigured: Bool
  private let showLogin: (String) -> Void
  private let savePending: (String?) -> Void
  private var account: String
  private var mailbox: String
  private var status: (mailbox: String, reply: AccountExchange.RegistrationStatus)?
  private var page = Page.login
  private var transport: AccountTransport?
  private var answer: AccountRegistration.CodeAnswer?
  private var expiration: Timer?
  private var approvalPoll: Timer?
  private var approvalDelay = AccountRegistration.approvalPollInterval
  private var expired = false
  var busy: Bool { transport != nil }

  init(form: AccountForm, labels: [String: String], email: [String: String],
       registration: AccountRegistration, exchange: DispatchQueue,
       profile: String, digest: String, deployment: String,
       mailConfigured: Bool, approvalRequired: Bool, initialAccount: String, pending: String?,
       savePending: @escaping (String?) -> Void, showLogin: @escaping (String) -> Void) {
    self.form = form
    self.labels = labels
    self.email = email
    self.registration = registration
    self.exchange = exchange
    self.profile = profile
    self.digest = digest
    self.deployment = deployment
    self.mailConfigured = mailConfigured
    self.approvalRequired = approvalRequired
    self.savePending = savePending
    self.showLogin = showLogin
    account = initialAccount
    mailbox = pending ?? AccountExchange.registrationMailbox(initialAccount) ?? ""
    status = pending.map { ($0, .pendingApproval) }
    form.addModes([labels["submit"]!, labels["register"]!, labels["forgotPassword"]!]) { [weak self] index in
      guard let self, self.transport == nil, let page = Page(rawValue: index) else { return }
      self.approvalPoll?.invalidate()
      self.page = page
      if page == .login { self.showLogin(self.account) }
      else { self.showMailbox() }
    }
  }

  func cancel() {
    expiration?.invalidate()
    expiration = nil
    approvalPoll?.invalidate()
    approvalPoll = nil
    answer?.complete(nil)
    answer = nil
    transport?.cancel()
    transport = nil
  }

  private var recovery: Bool { page == .recover }

  private func action(for address: String) -> AccountRegistration.Action {
    if recovery { return .recover }
    let reply = status?.mailbox == address ? status?.reply : nil
    if reply == .pendingApproval { return .approvalStatus }
    if approvalRequired && reply != .approved { return .apply }
    return .register
  }

  private func title(for address: String) -> String {
    let key = switch action(for: address) {
    case .apply: "sendApplication"
    case .approvalStatus: "waitingApproval"
    default: "send"
    }
    return email[key]!
  }

  private func showMailbox(notice: String? = nil, error: Bool = false) {
    guard let form else { return }
    form.showPage([.init(label: email["mailbox"]!, initial: mailbox, keyboard: .emailAddress)],
                  title: title(for: mailbox), onEdit: { [weak self, weak form] values in
      guard let self else { return }
      self.mailbox = AccountExchange.registrationMailbox(values[0]) ?? values[0]
      form?.setPrimaryTitle(self.title(for: self.mailbox))
      self.scheduleApprovalPoll()
    }) { [weak self, weak form] values in
      guard let self, let form else { return }
      guard let address = AccountExchange.registrationMailbox(values[0]) else {
        form.showNotice(self.email["invalid"], error: true, field: 0)
        return
      }
      self.request(address, action: self.action(for: address))
    }
    form.setWorking(false)
    form.showNotice(notice, error: error)
    scheduleApprovalPoll()
  }

  private func scheduleApprovalPoll() {
    approvalPoll?.invalidate()
    guard page == .register, action(for: mailbox) == .approvalStatus else { return }
    approvalPoll = Timer.scheduledTimer(withTimeInterval: approvalDelay, repeats: false) { [weak self] _ in
      guard let self, self.transport == nil else { return }
      if self.form?.viewIfLoaded?.window?.windowScene?.activationState == .foregroundActive {
        self.request(self.mailbox, action: .approvalStatus)
      } else {
        self.scheduleApprovalPoll()
      }
    }
  }

  private func request(_ address: String, action: AccountRegistration.Action) {
    guard transport == nil, let form else { return }
    approvalPoll?.invalidate()
    if !recovery && address == status?.mailbox && status?.reply == .rejected {
      form.showNotice(email["rejected"], error: true)
      return
    }
    if (action == .recover || action == .register) && !mailConfigured {
      form.showNotice(email["mail-not-configured"], error: true)
      return
    }
    mailbox = address
    expired = false
    let recovery = action == .recover
    let failed = email[recovery ? "recoveryFailed" : "registrationFailed"]
    let active: AccountTransport
    do { active = try AccountTransport(binding: digest, operation: .registration) }
    catch { form.showNotice(failed, error: true); return }
    transport = active
    form.showNotice(nil)
    form.setWorking(true)
    exchange.async {
      var submitted = false
      let receipt = try? self.registration.exchange(
        active.exchange, profile: self.profile, digest: self.digest, deployment: self.deployment,
        mailbox: address, action: action, code: { prompt, deadline in
          let awaiting = AccountRegistration.CodeAnswer()
          DispatchQueue.main.async {
            guard self.transport === active else { awaiting.complete(nil); return }
            self.showCode(prompt, deadline: deadline, reply: awaiting)
          }
          return awaiting.wait(until: deadline)
        }, submitted: { submitted = true })
      if receipt == nil { active.cancel() }
      let closed = active.wait() == nil
      DispatchQueue.main.async {
        guard self.transport === active else { return }
        self.cancel()
        if action == .approvalStatus {
          self.approvalDelay = min(self.approvalDelay * 2, AccountRegistration.maximumApprovalPollInterval)
        }
        switch (closed, receipt) {
        case (true, .completed):
          if !recovery { self.savePending(nil); self.status = nil }
          self.page = .login
          self.account = address
          form.selectMode(Page.login.rawValue)
          self.showLogin(address)
          form.showNotice(self.email[recovery ? "recovered" : "created"])
        case (true, .status(let status)):
          self.apply(status, recovery: recovery, address: address)
        default:
          if action == .approvalStatus {
            self.showMailbox(notice: self.email["approvalRetry"], error: true)
            return
          }
          let key = self.expired ? (recovery ? "recoveryEnded" : "registrationEnded")
            : submitted ? (recovery ? "recoveryUnknown" : "registrationUnknown")
            : (recovery ? "recoveryFailed" : "registrationFailed")
          self.showMailbox(notice: self.email[key], error: true)
        }
      }
    }
  }

  private func apply(_ reply: AccountExchange.RegistrationStatus, recovery: Bool, address: String) {
    switch reply {
    case .pendingApproval, .approved, .rejected, .notSubmitted:
      status = (address, reply)
      if reply != .pendingApproval { approvalDelay = AccountRegistration.approvalPollInterval }
      savePending(reply == .pendingApproval ? address : nil)
      showMailbox(notice: email[reply.rawValue])
    case .verificationEnded:
      showMailbox(notice: email[recovery ? "recoveryEnded" : "registrationEnded"], error: true)
    case .mailNotConfigured, .emailUnavailable, .mailboxInUse:
      if reply == .mailNotConfigured { mailConfigured = false }
      showMailbox(notice: email[reply.rawValue], error: true)
    }
  }

  private func showCode(_ prompt: AccountExchange.RegistrationCodePrompt, deadline: DispatchTime,
                        reply: AccountRegistration.CodeAnswer) {
    let now = DispatchTime.now()
    guard let form, deadline > now else { reply.complete(nil); return }
    if !recovery { status = (mailbox, .approved) }
    answer = reply
    expiration?.invalidate()
    let delay = Double(deadline.uptimeNanoseconds - now.uptimeNanoseconds) / 1_000_000_000
    expiration = Timer.scheduledTimer(withTimeInterval: delay, repeats: false) { [weak self] _ in
      guard let self, self.answer === reply else { return }
      self.expired = true
      self.answer = nil
      reply.complete(nil)
      self.form?.setWorking(true)
    }
    let codeLabel = email[recovery ? "recoveryCode" : "registrationCode"]!
    let fields: [AccountForm.Field] = [
      .init(label: codeLabel, secret: true, keyboard: recovery ? .asciiCapable : .numberPad),
      .init(label: email["newPassword"]!, secret: true),
      .init(label: email["repeatPassword"]!, secret: true),
    ]
    form.showPage(fields, title: recovery ? email["confirm"]! : labels["register"]!) { [weak self, weak form] values in
      guard let self, let form, self.answer === reply else { return }
      guard let code = AccountRegistration.verificationCode(values[0], recovery: self.recovery) else {
        form.showNotice(self.email["invalid"], error: true, field: 0)
        return
      }
      guard AccountExchange.validUserPassword(values[1]) else {
        form.showNotice(self.email["invalidPassword"], error: true, field: 1)
        return
      }
      guard values[1].utf8.elementsEqual(values[2].utf8) else {
        form.showNotice(self.email["passwordMismatch"], error: true, field: 2)
        return
      }
      self.answer = nil
      self.expiration?.invalidate()
      form.clearFields()
      form.setWorking(true, canCancel: false)
      reply.complete((code, values[1]))
    }
    form.setWorking(false, lockMode: true)
    let key = switch prompt {
    case .retry: "verificationRetry"
    case .sent: recovery ? "recoveryDelivery" : "registrationSent"
    case .deliveryUnknown: recovery ? "recoveryDelivery" : "deliveryUnknown"
    }
    form.showNotice(email[key], error: prompt == .retry)
  }
}
