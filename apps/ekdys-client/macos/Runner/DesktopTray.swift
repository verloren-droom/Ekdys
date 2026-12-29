import Cocoa
import FlutterMacOS

final class DesktopTray: NSObject {
  private static let actions = ["plugins", "settings", "account", "quit"]
  private static let shortcutKeys = Set(["plugins", "settings", "accountAction", "workspace"])

  private struct Shortcut {
    let key: String
    let modifiers: NSEvent.ModifierFlags

    init?(_ fields: [Any]) {
      guard fields.count == 3, let name = fields[0] as? String,
            let flags = fields[1] as? Int, (0...15).contains(flags),
            let label = fields[2] as? String, !label.isEmpty, label.utf8.count <= 64 else { return nil }
      if name.count == 1, "ABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789,./\\[]-=`".contains(name) {
        key = name.lowercased()
      } else if name.hasPrefix("F"), let number = Int(name.dropFirst()),
                (1...12).contains(number), name == "F\(number)",
                let scalar = UnicodeScalar(NSF1FunctionKey + number - 1) {
        key = String(scalar)
      } else {
        return nil
      }
      var native: NSEvent.ModifierFlags = []
      if flags & 1 != 0 { native.insert(.control) }
      if flags & 2 != 0 { native.insert(.option) }
      if flags & 4 != 0 { native.insert(.shift) }
      if flags & 8 != 0 { native.insert(.command) }
      modifiers = native
    }
  }

  private weak var window: NSWindow?
  private var channel: FlutterMethodChannel?
  private var pendingAction: String?
  private var accountOwner: [String]?
  private var configured = false
  private var reopening = false
  private var suspending = false
  private var item: NSStatusItem?
  private(set) var menu: NSMenu?
  var isAvailable: Bool { item?.button != nil && item?.isVisible == true }
  var hasInterface: Bool { configured }

  init(window: NSWindow) {
    self.window = window
    super.init()
  }

  func attach(_ messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "app.ekdys/desktop", binaryMessenger: messenger)
    self.channel = channel
    channel.setMethodCallHandler { [weak self, weak channel] call, result in
      guard let self, let channel, self.channel === channel else { result(nil); return }
      self.handle(call, result: result)
    }
  }

  func prepareToSuspend(_ result: @escaping FlutterResult) {
    guard let channel, configured else { result(nil); return }
    suspending = true
    channel.invokeMethod("prepareForTray", arguments: nil, result: result)
  }

  func resumeInterface(cancelled: Bool) {
    suspending = false
    let action = pendingAction
    pendingAction = nil
    let update = cancelled ? "traySuspensionCancelled" : "trayWindowHidden"
    channel?.invokeMethod(update, arguments: nil)
    if let action { channel?.invokeMethod("action", arguments: action) }
  }

  func detach(accountOwner: [String]?) {
    channel?.setMethodCallHandler(nil)
    channel = nil
    configured = false
    reopening = true
    suspending = false
    self.accountOwner = accountOwner
    if pendingAction == "quit" {
      pendingAction = nil
      DispatchQueue.main.async { NSApp.terminate(nil) }
    }
  }

  private func handle(_ call: FlutterMethodCall, result: FlutterResult) {
    switch call.method {
    case "configure":
      let labelKeys = Self.actions + ["pluginEntries", "accountAction", "switchAccount"]
      guard let arguments = call.arguments as? [String: Any],
            Set(arguments.keys) == Set(labelKeys + ["entries", "accountActionId", "switchAccountId", "shortcuts"]),
            let shortcuts = arguments["shortcuts"] as? [String: [Any]],
            Set(shortcuts.keys).isSubset(of: Self.shortcutKeys),
            let accountActionId = arguments["accountActionId"] as? String, !accountActionId.isEmpty,
            let switchAccountId = arguments["switchAccountId"] as? String,
            let entries = arguments["entries"] as? [[String: String]], entries.count <= 20,
            labelKeys.allSatisfy({
              guard let label = arguments[$0] as? String else { return false }
              return !label.isEmpty && label.utf8.count <= 512
            }),
            entries.allSatisfy({ entry in
              guard Set(entry.keys) == Set(["id", "label"]), let id = entry["id"],
                    let label = entry["label"] else { return false }
              return id.range(of: "^entry:[0-9]{1,16}$", options: .regularExpression) != nil &&
                !label.isEmpty && label.utf8.count <= 128
            }), Set(entries.compactMap({ $0["id"] })).count == entries.count else {
        result(FlutterError(code: "invalid_tray_menu", message: nil, details: nil))
        return
      }
      var keys: [String: Shortcut] = [:]
      for (action, fields) in shortcuts {
        guard let shortcut = Shortcut(fields) else {
          result(FlutterError(code: "invalid_tray_menu", message: nil, details: nil))
          return
        }
        keys[action] = shortcut
      }
      let labels = Dictionary(uniqueKeysWithValues: labelKeys.map { ($0, arguments[$0] as! String) })
      installMenu(labels, keys: keys, entries: entries,
                  accountActionId: accountActionId, switchAccountId: switchAccountId)
      configured = isAvailable
      result(isAvailable)
      if configured && reopening {
        reopening = false
        (window as? MainFlutterWindow)?.syncInterfaceActivation()
        let action = pendingAction
        let owner: Any = accountOwner.map { $0 as Any } ?? NSNull()
        pendingAction = nil
        accountOwner = nil
        if let action {
          // A new engine uses the parked account identity, not the old
          // engine's menu generation, to validate the restored action.
          let command = String(action.prefix { $0 != ":" })
          channel?.invokeMethod("restoreAction", arguments: [command, owner])
        }
      }
    case "show" where call.arguments == nil:
      (window as? MainFlutterWindow)?.showFromTray()
      result(nil)
    case "suspendHidden" where call.arguments == nil:
      result(nil)
      (window as? MainFlutterWindow)?.suspendHidden()
    case "quit" where call.arguments == nil:
      result(nil)
      DispatchQueue.main.async { NSApp.terminate(nil) }
    case "dispose" where call.arguments == nil:
      removeItem()
      configured = false
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func installMenu(_ labels: [String: String], keys: [String: Shortcut],
                           entries: [[String: String]], accountActionId: String, switchAccountId: String) {
    func menuItem(_ title: String, action: String, shortcut: String) -> NSMenuItem {
      let key = keys[shortcut]
      let entry = NSMenuItem(title: title, action: #selector(selectItem(_:)), keyEquivalent: key?.key ?? "")
      entry.keyEquivalentModifierMask = key?.modifiers ?? []
      entry.allowsAutomaticKeyEquivalentLocalization = false
      entry.allowsAutomaticKeyEquivalentMirroring = false
      entry.target = self
      entry.representedObject = action
      return entry
    }
    if item == nil {
      item = NSStatusBar.system.statusItem(withLength: NSStatusItem.squareLength)
      let image = NSImage(named: "TrayIcon")
      image?.size = NSSize(width: 18, height: 18)
      image?.isTemplate = true
      if let button = item?.button {
        button.image = image
        button.toolTip = "Ekdys"
        button.target = self
        button.action = #selector(selectIcon(_:))
        button.sendAction(on: [.leftMouseUp, .rightMouseUp])
      }
    }
    let menu = NSMenu()
    if !entries.isEmpty {
      let group = NSMenuItem(title: labels["pluginEntries"]!, action: nil, keyEquivalent: "")
      let submenu = NSMenu()
      for entry in entries {
        submenu.addItem(menuItem(entry["label"]!, action: entry["id"]!, shortcut: entries.count == 1 ? "workspace" : ""))
      }
      group.submenu = submenu
      menu.addItem(group)
      menu.addItem(.separator())
    }
    for action in Self.actions {
      if action == "quit" { menu.addItem(.separator()) }
      if action == "account" {
        let group = NSMenuItem(title: labels[action]!, action: nil, keyEquivalent: "")
        let submenu = NSMenu()
        if !switchAccountId.isEmpty {
          submenu.addItem(menuItem(labels["switchAccount"]!, action: switchAccountId, shortcut: ""))
        }
        submenu.addItem(menuItem(labels["accountAction"]!, action: accountActionId, shortcut: "accountAction"))
        group.submenu = submenu
        menu.addItem(group)
        continue
      }
      menu.addItem(menuItem(labels[action]!, action: action, shortcut: action))
    }
    self.menu = menu
  }

  @objc private func selectIcon(_ button: NSStatusBarButton) {
    if let event = NSApp.currentEvent,
       event.type == .rightMouseUp ||
         (event.type == .leftMouseUp && event.modifierFlags.contains(.control)) {
      button.highlight(true)
      defer { button.highlight(false) }
      let bounds = button.bounds
      menu?.popUp(positioning: nil,
                  at: NSPoint(x: bounds.minX, y: button.isFlipped ? bounds.maxY : bounds.minY),
                  in: button)
    } else {
      (window as? MainFlutterWindow)?.showFromTray()
    }
  }

  @objc private func selectItem(_ sender: NSMenuItem) {
    // Menu tracking can outlive a configuration change on the Flutter channel.
    guard let menu, let parent = sender.menu, parent === menu || parent.supermenu === menu,
          let action = sender.representedObject as? String else { return }
    if suspending {
      pendingAction = action
      if action != "quit" { (window as? MainFlutterWindow)?.showFromTray() }
    } else if let channel, configured {
      channel.invokeMethod("action", arguments: action)
    } else if action == "quit" {
      NSApp.terminate(nil)
    } else {
      pendingAction = action
      (window as? MainFlutterWindow)?.showFromTray()
    }
  }

  private func removeItem() {
    if let item { NSStatusBar.system.removeStatusItem(item) }
    item = nil
    menu = nil
  }

  deinit {
    channel?.setMethodCallHandler(nil)
    removeItem()
  }
}
