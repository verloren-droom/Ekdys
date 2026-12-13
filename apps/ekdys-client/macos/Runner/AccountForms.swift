import Cocoa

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

final class SignInSheet: NSObject, NSTextFieldDelegate {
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
      } else if AccountExchange.validMailbox(initialAccount) {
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
    guard AccountExchange.validMailbox(entered), let separator = entered.lastIndex(of: "@") else { return nil }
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
      && AccountExchange.validUserPassword(newPassword.stringValue)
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

  func awaitCode(_ prompt: AccountExchange.RegistrationCodePrompt, deadline: DispatchTime, reply: CodeAnswer) {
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
    guard AccountExchange.validUserPassword(chosen) else {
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
      guard AccountExchange.validLoginName(name) else {
        showNotice(labels["invalidAccount"]!, error: true, field: account); return
      }
      guard AccountExchange.validUserPassword(password.stringValue) else {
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

  fileprivate static func outlinedField(_ field: NSTextField, caption: String, width: CGFloat? = nil, secret: SecretEditor? = nil) -> NSBox {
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
final class PasswordForm: NSObject {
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
    for field in [account, password] where !AccountExchange.validUserPassword(field.stringValue) {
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
