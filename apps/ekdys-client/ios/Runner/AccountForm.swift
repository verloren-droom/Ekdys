import UIKit

/// Presents the macOS account form layout with UIKit-owned input fields.
final class AccountForm: UIViewController {
  struct Field {
    let label: String
    var secret = false
    var initial = ""
    var keyboard: UIKeyboardType = .default
    var contentType: UITextContentType? = nil
  }

  private let labels: [String: String]
  private var fields: [Field]
  private let scroll = UIScrollView()
  private let form = UIStackView()
  private let notice = UILabel()
  private let editors = UIStackView()
  private let primary = UIButton(configuration: .filled())
  private let cancelButton = UIButton(configuration: .plain())
  private var modes: UISegmentedControl?
  private var onMode: ((Int) -> Void)?
  private var onEdit: (([String]) -> Void)?
  private var inputs: [UITextField] = []
  private var visibility: [UIButton] = []
  private var submit: (([String]) -> Void)?
  var onCancel: (() -> Void)?

  init(labels: [String: String], fields: [Field] = [], darkAppearance: Bool?,
       submit: (([String]) -> Void)? = nil) {
    self.labels = labels
    self.fields = fields
    self.submit = submit
    super.init(nibName: nil, bundle: nil)
    if let darkAppearance { overrideUserInterfaceStyle = darkAppearance ? .dark : .light }
    modalPresentationStyle = .formSheet
    isModalInPresentation = true
    preferredContentSize = CGSize(width: 422, height: 435)
  }

  required init?(coder: NSCoder) { nil }

  override func viewDidLoad() {
    super.viewDidLoad()
    view.backgroundColor = .systemBackground
    view.addSubview(scroll)
    scroll.translatesAutoresizingMaskIntoConstraints = false
    scroll.keyboardDismissMode = .interactive
    form.translatesAutoresizingMaskIntoConstraints = false
    form.axis = .vertical
    form.spacing = 12
    scroll.addSubview(form)
    let safe = view.safeAreaLayoutGuide
    let content = scroll.contentLayoutGuide
    let frame = scroll.frameLayoutGuide
    let preferredWidth = form.widthAnchor.constraint(equalToConstant: 365)
    preferredWidth.priority = .defaultHigh
    NSLayoutConstraint.activate([
      scroll.topAnchor.constraint(equalTo: safe.topAnchor),
      scroll.leadingAnchor.constraint(equalTo: safe.leadingAnchor),
      scroll.trailingAnchor.constraint(equalTo: safe.trailingAnchor),
      scroll.bottomAnchor.constraint(equalTo: view.keyboardLayoutGuide.topAnchor),
      form.topAnchor.constraint(equalTo: content.topAnchor, constant: 24),
      form.bottomAnchor.constraint(equalTo: content.bottomAnchor, constant: -20),
      form.centerXAnchor.constraint(equalTo: frame.centerXAnchor),
      form.leadingAnchor.constraint(greaterThanOrEqualTo: frame.leadingAnchor, constant: 24),
      form.trailingAnchor.constraint(lessThanOrEqualTo: frame.trailingAnchor, constant: -24),
      content.widthAnchor.constraint(equalTo: frame.widthAnchor),
      preferredWidth,
    ])

    let logo = UIImageView(image: UIImage(named: "Logo"))
    logo.contentMode = .scaleAspectFit
    logo.heightAnchor.constraint(equalToConstant: 56).isActive = true
    form.addArrangedSubview(logo)
    form.setCustomSpacing(10, after: logo)
    let heading = label(labels["title"], style: .title1)
    heading.accessibilityTraits.insert(.header)
    form.addArrangedSubview(heading)
    form.setCustomSpacing(18, after: heading)
    if let origin = labels["origin"] {
      let address = label(origin, style: .footnote)
      address.textColor = .secondaryLabel
      form.setCustomSpacing(6, after: heading)
      form.addArrangedSubview(address)
      form.setCustomSpacing(18, after: address)
    }
    editors.axis = .vertical
    editors.spacing = form.spacing
    form.addArrangedSubview(editors)
    fields.forEach(addField)
    notice.numberOfLines = 0
    notice.font = .preferredFont(forTextStyle: .subheadline)
    notice.adjustsFontForContentSizeCategory = true
    notice.textColor = .systemRed
    notice.isHidden = true
    form.addArrangedSubview(notice)

    primary.configuration?.title = labels["submit"]
    primary.configuration?.cornerStyle = .medium
    primary.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
    primary.addTarget(self, action: #selector(submitForm), for: .touchUpInside)
    form.addArrangedSubview(primary)
    cancelButton.configuration?.title = labels["cancel"]
    cancelButton.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
    cancelButton.addTarget(self, action: #selector(cancel), for: .touchUpInside)
    form.addArrangedSubview(cancelButton)

    NotificationCenter.default.addObserver(
      self, selector: #selector(sceneWillDeactivate(_:)), name: UIScene.willDeactivateNotification, object: nil
    )
  }

  private func label(_ value: String?, style: UIFont.TextStyle) -> UILabel {
    let label = UILabel()
    label.text = value
    label.font = .preferredFont(forTextStyle: style)
    label.adjustsFontForContentSizeCategory = true
    label.textAlignment = .center
    label.numberOfLines = 0
    return label
  }

  private func addField(_ field: Field) {
    let index = inputs.count
    let input = UITextField()
    input.tag = index
    input.font = .preferredFont(forTextStyle: .body)
    input.adjustsFontForContentSizeCategory = true
    input.borderStyle = .roundedRect
    input.placeholder = field.label
    input.accessibilityLabel = field.label
    input.text = field.initial
    input.isSecureTextEntry = field.secret
    input.keyboardType = field.keyboard
    input.textContentType = field.contentType
    input.autocapitalizationType = .none
    input.autocorrectionType = .no
    input.spellCheckingType = .no
    input.returnKeyType = index == fields.count - 1 ? .go : .next
    input.addTarget(self, action: #selector(advance(_:)), for: .editingDidEndOnExit)
    input.addTarget(self, action: #selector(scrollToInput(_:)), for: .editingDidBegin)
    input.addTarget(self, action: #selector(editFields), for: .editingChanged)
    input.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
    if field.secret {
      let toggle = UIButton(type: .system)
      toggle.tag = index
      toggle.frame = CGRect(x: 0, y: 0, width: 44, height: 44)
      toggle.addTarget(self, action: #selector(toggleSecret(_:)), for: .touchUpInside)
      input.rightView = toggle
      input.rightViewMode = .always
      visibility.append(toggle)
      setMasked(input, toggle: toggle, masked: true)
      input.addTarget(self, action: #selector(mask), for: .editingDidEnd)
    }
    inputs.append(input)
    editors.addArrangedSubview(input)
  }

  func showError(_ key: String, field: Int) {
    showNotice(labels[key], error: true, field: field)
  }

  func showNotice(_ text: String?, error: Bool = false, field: Int? = nil) {
    notice.text = text
    notice.textColor = error ? .systemRed : .secondaryLabel
    notice.isHidden = text?.isEmpty != false
    if let field, inputs.indices.contains(field) { inputs[field].becomeFirstResponder() }
    if let text, !text.isEmpty { UIAccessibility.post(notification: .announcement, argument: text) }
  }

  func addModes(_ names: [String], onMode: @escaping (Int) -> Void) {
    loadViewIfNeeded()
    guard let index = form.arrangedSubviews.firstIndex(of: editors) else { return }
    let control = UISegmentedControl(items: names)
    control.selectedSegmentIndex = 0
    control.addTarget(self, action: #selector(changeMode(_:)), for: .valueChanged)
    form.insertArrangedSubview(control, at: index)
    modes = control
    self.onMode = onMode
  }

  func showPage(_ fields: [Field], title: String, onEdit: (([String]) -> Void)? = nil,
                submit: @escaping ([String]) -> Void) {
    loadViewIfNeeded()
    clearFields()
    editors.arrangedSubviews.forEach { $0.removeFromSuperview() }
    inputs.removeAll(keepingCapacity: true)
    visibility.removeAll(keepingCapacity: true)
    self.fields = fields
    fields.forEach(addField)
    self.submit = submit
    self.onEdit = onEdit
    setPrimaryTitle(title)
    showNotice(nil)
  }

  func setPrimaryTitle(_ title: String) { primary.configuration?.title = title }

  func setWorking(_ working: Bool, lockMode: Bool = false, canCancel: Bool = true) {
    primary.isEnabled = !working
    modes?.isEnabled = !working && !lockMode
    cancelButton.isEnabled = canCancel
    inputs.forEach { $0.isEnabled = !working }
  }

  func selectMode(_ index: Int) { modes?.selectedSegmentIndex = index }

  @objc private func changeMode(_ control: UISegmentedControl) { onMode?(control.selectedSegmentIndex) }

  func clearFields() {
    mask()
    inputs.forEach { $0.text = nil }
    view.endEditing(true)
  }

  func close() {
    submit = nil
    onCancel = nil
    onMode = nil
    onEdit = nil
    clearFields()
    dismiss(animated: true)
  }

  @objc private func advance(_ input: UITextField) {
    let next = input.tag + 1
    if next < inputs.count { inputs[next].becomeFirstResponder() }
    else { submitForm() }
  }

  @objc private func scrollToInput(_ input: UITextField) {
    let frame = input.convert(input.bounds, to: scroll)
    scroll.scrollRectToVisible(frame.insetBy(dx: 0, dy: -12), animated: true)
  }

  private func setMasked(_ input: UITextField, toggle: UIButton, masked: Bool) {
    input.isSecureTextEntry = masked
    toggle.setImage(UIImage(systemName: masked ? "eye" : "eye.slash"), for: .normal)
    toggle.accessibilityLabel = labels[masked ? "showInput" : "hideInput"]
  }

  @objc private func sceneWillDeactivate(_ notification: Notification) {
    if let scene = view.window?.windowScene, notification.object as? UIScene === scene { mask() }
  }

  @objc private func toggleSecret(_ toggle: UIButton) {
    let input = inputs[toggle.tag]
    setMasked(input, toggle: toggle, masked: !input.isSecureTextEntry)
  }

  @objc private func mask() {
    for toggle in visibility {
      let input = inputs[toggle.tag]
      if !input.isSecureTextEntry { setMasked(input, toggle: toggle, masked: true) }
    }
  }

  @objc private func submitForm() {
    guard primary.isEnabled else { return }
    submit?(inputs.map { $0.text ?? "" })
  }

  @objc private func editFields() {
    guard let onEdit else { return }
    onEdit(inputs.map { $0.text ?? "" })
  }

  @objc private func cancel() { onCancel?() }
}
