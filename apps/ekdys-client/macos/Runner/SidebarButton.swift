import Cocoa

/// The main window owns the accessory. Flutter owns the sidebar and its preferences.
final class SidebarButton: NSButton {
  var send: ((String) -> Void)?

  init() {
    super.init(frame: NSRect(x: 0, y: 0, width: 36, height: 28))
    isBordered = false
    imagePosition = .imageOnly
    contentTintColor = .secondaryLabelColor
    target = self
    action = #selector(toggle)
    addTrackingArea(NSTrackingArea(
      rect: .zero,
      options: [.activeInKeyWindow, .inVisibleRect, .mouseEnteredAndExited],
      owner: self, userInfo: nil))
  }

  required init?(coder: NSCoder) { nil }

  @objc private func toggle() { send?("toggle") }
  override func mouseEntered(with event: NSEvent) { send?("enter") }
  override func mouseExited(with event: NSEvent) { send?("exit") }

  func update(label: String, hidden: Bool, enabled: Bool) {
    toolTip = label
    setAccessibilityLabel(label)
    isEnabled = enabled
    image = hidden ? Self.closed : Self.open
  }

  private static let open = icon(hidden: false)
  private static let closed = icon(hidden: true)

  private static func icon(hidden: Bool) -> NSImage {
    let image = NSImage(size: NSSize(width: 16, height: 14), flipped: false) { _ in
      NSColor.black.setStroke()
      let path = NSBezierPath(roundedRect: NSRect(x: 1, y: 1, width: 14, height: 12),
                              xRadius: 2.5, yRadius: 2.5)
      path.lineWidth = 1.25
      path.lineCapStyle = .round
      path.move(to: NSPoint(x: hidden ? 4 : 5.5, y: hidden ? 4 : 1))
      path.line(to: NSPoint(x: hidden ? 4 : 5.5, y: hidden ? 10 : 13))
      path.stroke()
      return true
    }
    image.isTemplate = true
    return image
  }
}
