import UIKit

/// Presents the macOS account form layout with UIKit-owned input fields.
final class AccountForm: UIViewController {
  struct Field {
    let label: String
    var secret = false
    var initial = ""
  }

  private let labels: [String: String]
  private let fields: [Field]
  private let scroll = UIScrollView()
  private let form = UIStackView()
  private let notice = UILabel()
  private var inputs: [UITextField] = []
  private var visibility: [UIButton] = []
  private var submit: (([String]) -> Void)?
  var onCancel: (() -> Void)?

  init(labels: [String: String], fields: [Field], darkAppearance: Bool?,
       submit: @escaping ([String]) -> Void) {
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
    fields.forEach(addField)
    notice.numberOfLines = 0
    notice.font = .preferredFont(forTextStyle: .subheadline)
    notice.adjustsFontForContentSizeCategory = true
    notice.textColor = .systemRed
    notice.isHidden = true
    form.addArrangedSubview(notice)

    var primary = UIButton.Configuration.filled()
    primary.title = labels["submit"]
    primary.cornerStyle = .medium
    addButton(primary, action: #selector(submitForm))
    var secondary = UIButton.Configuration.plain()
    secondary.title = labels["cancel"]
    addButton(secondary, action: #selector(cancel))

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

  private func addButton(_ configuration: UIButton.Configuration, action: Selector) {
    let button = UIButton(configuration: configuration)
    button.heightAnchor.constraint(greaterThanOrEqualToConstant: 44).isActive = true
    button.addTarget(self, action: action, for: .touchUpInside)
    form.addArrangedSubview(button)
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
    input.autocapitalizationType = .none
    input.autocorrectionType = .no
    input.spellCheckingType = .no
    input.returnKeyType = index == fields.count - 1 ? .go : .next
    input.addTarget(self, action: #selector(advance(_:)), for: .editingDidEndOnExit)
    input.addTarget(self, action: #selector(scrollToInput(_:)), for: .editingDidBegin)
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
    } else {
      input.textContentType = .username
      input.keyboardType = .asciiCapable
    }
    inputs.append(input)
    form.addArrangedSubview(input)
  }

  func showError(_ key: String, field: Int) {
    notice.text = labels[key]
    notice.isHidden = false
    inputs[field].becomeFirstResponder()
    UIAccessibility.post(notification: .announcement, argument: notice.text)
  }

  func close() {
    submit = nil
    onCancel = nil
    mask()
    inputs.forEach { $0.text = nil }
    view.endEditing(true)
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
    submit?(inputs.map { $0.text ?? "" })
  }

  @objc private func cancel() { onCancel?() }
}
