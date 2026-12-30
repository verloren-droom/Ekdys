import Cocoa
import Darwin
import FlutterMacOS
import ImageIO
import UniformTypeIdentifiers

class MainFlutterWindow: NSWindow, NSWindowDelegate, NSDraggingDestination {
  private let reviewedDocuments = ReviewedDocumentAccess()
  private var devices: DeviceAccess?
  private var keyboard: KeyboardPresence?
  private(set) var tray: DesktopTray?
  let pluginRuntime = PluginRuntime()
  private lazy var account = AccountLogin(window: self) {
    (NSApp.delegate as? AppDelegate)?.endTrayAnnouncements()
  }
  private var detaching = false
  private var reopenRequested = false
  private let sidebarButton = SidebarButton()
  private var sidebarChannel: FlutterMethodChannel?
  private var sidebarAccessory: NSTitlebarAccessoryViewController?
  private var clientChannel: FlutterMethodChannel?
  private var screenPrivacyEnabled = false
  private enum DropKind: String {
    case plugin, theme, serverProfile, attachment

    func accepts(_ url: URL) -> Bool {
      switch self {
      case .plugin:
        let name = url.lastPathComponent.lowercased()
        return url.hasDirectoryPath || url.lastPathComponent == "plugin.json" ||
          name.hasSuffix(".tar.gz") || name.hasSuffix(".tgz")
      case .theme:
        return !url.hasDirectoryPath &&
          ["json", "zip"].contains(url.pathExtension.lowercased())
      case .serverProfile:
        return !url.hasDirectoryPath && url.pathExtension.lowercased() == "json"
      case .attachment:
        return !url.hasDirectoryPath && ["png", "jpg", "jpeg", "txt", "csv", "json", "pdf", "m4a", "mp4"].contains(url.pathExtension.lowercased())
      }
    }
  }

  private struct DropRegion: Equatable {
    let kind: DropKind
    let frame: CGRect
    let view: Int
  }

  private var dropChannel: FlutterMethodChannel?
  private let attachmentSources = AttachmentSources()
  private var pluginInputs = PluginInputs()
  private final class PluginPicker {
    let id: Int64
    weak var panel: NSOpenPanel?

    init(id: Int64) { self.id = id }
  }
  private var pluginPicker: PluginPicker?
  private var dropRegions: [Int: DropRegion] = [:]
  private var highlightedDrops: Set<Int> = []
  private var readingDrop = false

  private var workspaceChannel: FlutterMethodChannel?
  private var workspaceWindows: [Int: NSWindow] = [:]
  private var supportsWorkspaceWindow = false
  var canRestoreFromTray: Bool { tray?.isAvailable == true }
  private var canHideInTray: Bool {
    canRestoreFromTray && attachedSheet == nil && account.canDetach && !readingDrop
  }
  private var canPresentWorkspace: Bool { isVisible && !detaching && attachedSheet == nil }

  func windowShouldClose(_ sender: NSWindow) -> Bool {
    if EkdysMain.pluginPreview { return true }
    if workspaceWindows.values.contains(where: { $0 === sender }) { return true }
    guard canRestoreFromTray else {
      devices?.cancel()
      Array(workspaceWindows.values).forEach { $0.close() }
      account.closeWindow()
      return true
    }
    devices?.cancelForeground()
    detachToTray()
    return false
  }

  func suspendHidden() {
    if !isVisible { detachToTray() }
  }

  override func awakeFromNib() {
    if EkdysMain.pluginPreview {
      contentViewController = FlutterViewController()
      super.awakeFromNib()
      delegate = self
      contentMinSize = NSSize(width: 320, height: 230)
      setContentSize(NSSize(width: 680, height: 580))
      center()
      return
    }
    titleVisibility = .hidden
    tray = DesktopTray(window: self)
    startInterface()
    super.awakeFromNib()
    delegate = self
    updateMinimumContentSize()
  }

  func windowDidChangeScreen(_ notification: Notification) {
    if !EkdysMain.pluginPreview { updateMinimumContentSize() }
  }

  private func updateMinimumContentSize() {
    let minimum = NSSize(width: 800, height: 520)
    guard let screen = screen ?? NSScreen.main else {
      contentMinSize = minimum
      return
    }
    let available = contentRect(forFrameRect: screen.visibleFrame).size
    contentMinSize = NSSize(width: min(minimum.width, max(1, available.width)),
                            height: min(minimum.height, max(1, available.height)))
  }

  func showFromTray() {
    if detaching {
      reopenRequested = true
      return
    }
    if contentViewController == nil {
      (NSApp.delegate as? AppDelegate)?.stopTrayAnnouncements()
      startInterface()
    }
    for window in workspaceWindows.values where !window.isVisible && !window.isMiniaturized {
      window.orderFront(nil)
    }
    deminiaturize(nil)
    makeKeyAndOrderFront(nil)
    NSApp.activate(ignoringOtherApps: true)
  }

  var interfaceReady: Bool { tray?.hasInterface == true }

  func syncInterfaceActivation() {
    guard NSApp.isActive, isVisible,
          let controller = contentViewController as? FlutterViewController else { return }
    let lifecycle = controller.engine as FlutterAppLifecycleDelegate
    lifecycle.handleWillBecomeActive?(Notification(name: NSApplication.willBecomeActiveNotification, object: NSApp))
  }

  private func keepInterface(hide: Bool = false) {
    detaching = false
    let reopen = reopenRequested
    reopenRequested = false
    if hide {
      workspaceWindows.values.forEach { $0.orderOut(nil) }
      orderOut(nil)
    }
    tray?.resumeInterface(cancelled: !hide)
    if reopen { showFromTray() }
  }

  private func detachToTray() {
    guard !detaching, canHideInTray,
          let controller = contentViewController as? FlutterViewController else { return }
    detaching = true
    tray?.prepareToSuspend { [weak self, weak controller] response in
      guard let self else { return }
      // A tray click can arrive while Flutter parks the CLI or the account drains.
      // Let the live engine reclaim the pipe instead of recreating the interface.
      guard !self.reopenRequested, self.canHideInTray else {
        self.keepInterface()
        return
      }
      guard let values = response as? [String: Any],
            let labels = values["announcement"] as? [String], labels.count == 2,
            labels.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 512 }) else {
        self.keepInterface(hide: response as? String == "hide")
        return
      }
      let owner = (values["account"] as? [String]).flatMap { owner in
        owner.count == 2 && owner[0].utf8.count <= 64 && owner[1].utf8.count == 64 ? owner : nil
      }
      self.account.prepareToDetach { [weak self, weak controller] in
        guard let self, let controller else { return }
        guard !self.reopenRequested, self.canHideInTray, self.pluginRuntime.canDetach else {
          self.keepInterface()
          return
        }
        self.detaching = false
        let app = NSApp.delegate as? AppDelegate
        app?.clientNotifications.detach()
        self.orderOut(nil)
        Array(self.workspaceWindows.values).forEach { $0.close() }
        self.setHighlightedDrops([])
        self.dropRegions.removeAll()
        self.unregisterDraggedTypes()
        self.account.detach()
        self.tray?.detach(accountOwner: owner)
        self.devices?.close()
        self.devices = nil
        self.keyboard?.close()
        self.keyboard = nil
        self.reviewedDocuments.close()
        self.attachmentSources.close()
        self.cancelPluginPicker()
        self.pluginInputs.close()
        self.pluginInputs = PluginInputs()
        self.pluginRuntime.detach()
        self.workspaceChannel?.setMethodCallHandler(nil)
        self.workspaceChannel = nil
        self.dropChannel?.setMethodCallHandler(nil)
        self.dropChannel = nil
        self.sidebarChannel?.setMethodCallHandler(nil)
        self.sidebarChannel = nil
        self.sidebarButton.send = nil
        self.sidebarAccessory?.removeFromParent()
        self.sidebarAccessory = nil
        self.clientChannel?.setMethodCallHandler(nil)
        self.clientChannel = nil
        self.supportsWorkspaceWindow = false
        let engine = controller.engine
        self.contentViewController = nil
        engine.viewController = nil
        app?.removeApplicationLifecycleDelegate(engine)
        engine.shutDownEngine()
        app?.startTrayAnnouncements(self.account, labels: labels)
      }
    }
  }

  private func attachSidebar(_ messenger: FlutterBinaryMessenger) {
    let channel = FlutterMethodChannel(name: "app.ekdys/sidebar", binaryMessenger: messenger)
    sidebarChannel = channel
    sidebarButton.send = { [weak channel] action in
      channel?.invokeMethod(action, arguments: nil)
    }
    channel.setMethodCallHandler { [weak self] call, result in
      guard let self, call.method == "update" else {
        result(FlutterMethodNotImplemented)
        return
      }
      if let value = call.arguments as? [String: Any],
         let label = value["label"] as? String,
         let hidden = value["hidden"] as? Bool,
         let enabled = value["enabled"] as? Bool {
        self.sidebarButton.update(label: label, hidden: hidden, enabled: enabled)
        if self.sidebarAccessory == nil {
          let accessory = NSTitlebarAccessoryViewController()
          accessory.layoutAttribute = .left
          accessory.view = self.sidebarButton
          self.addTitlebarAccessoryViewController(accessory)
          self.sidebarAccessory = accessory
        }
      } else {
        self.sidebarAccessory?.removeFromParent()
        self.sidebarAccessory = nil
      }
      result(nil)
    }
  }

  private func startInterface() {
    let flutterViewController = FlutterViewController()
    let engine = flutterViewController.engine
    let enableMultiView = NSSelectorFromString("enableMultiView")
    if engine.responds(to: enableMultiView) {
      // The pinned engine requires this before attaching controllers. Restore
      // the main controller as the implicit view for existing native plugins.
      engine.viewController = nil
      let enable = unsafeBitCast(
        engine.method(for: enableMultiView),
        to: (@convention(c) (FlutterEngine, Selector) -> Void).self
      )
      enable(engine, enableMultiView)
      engine.viewController = flutterViewController
      supportsWorkspaceWindow = true
    }
    let windowFrame = self.frame
    self.contentViewController = flutterViewController
    self.setFrame(windowFrame, display: isVisible)

    RegisterGeneratedPlugins(registry: flutterViewController)
    let messenger = flutterViewController.engine.binaryMessenger
    flutterViewController.registrar(forPlugin: "LocalMediaPlayback")
      .register(LocalMediaPlayback(messenger: messenger), withId: "app.ekdys/media")
    keyboard = KeyboardPresence(messenger: messenger, active: NSApplication.didBecomeActiveNotification)
    attachSidebar(messenger)
    tray?.attach(messenger)
    pluginRuntime.attach(messenger)
    account.attach(messenger)
    devices = DeviceAccess(messenger: messenger) { authorize, passive, labels, reply in
      guard let app = NSApp.delegate as? AppDelegate else { reply("unavailable"); return }
      app.deliverPluginNotification(authorize, passive, labels, reply)
    }
    let workspace = FlutterMethodChannel(name: "app.ekdys/workspace-window", binaryMessenger: messenger)
    workspaceChannel = workspace
    workspace.setMethodCallHandler { [weak self] call, result in
      guard let self else { result(nil); return }
      self.handleWorkspace(call, result: result)
    }
    let drops = FlutterMethodChannel(name: "app.ekdys/file-drop", binaryMessenger: messenger)
    dropChannel = drops
    registerForDraggedTypes([.fileURL])
    drops.setMethodCallHandler { [weak self] call, result in
      if call.method == "payload" { result("files"); return }
      guard call.method == "region" else { result(FlutterMethodNotImplemented); return }
      self?.setDropRegion(call.arguments)
      result(nil)
    }
    let channel = FlutterMethodChannel(name: "app.ekdys/client", binaryMessenger: messenger)
    clientChannel = channel
    channel.setMethodCallHandler { [weak self, weak channel] call, reply in
      guard let channel, self?.clientChannel === channel else { return }
      let result: FlutterResult = { [weak self, weak channel] response in
        guard let self, let channel, self.clientChannel === channel else { return }
        reply(response)
      }
      if LaunchAtLogin.handles(call.method) {
        LaunchAtLogin.handle(call, result: result)
        return
      }
      if call.method == "wasTrayAnnouncementNotified" {
        let app = NSApp.delegate as? AppDelegate
        let notified = (call.arguments as? String).map { id in
          app?.wasTrayAnnouncementNotified(id, session: self?.account.announcementSession) == true
        } ?? false
        result(notified)
        return
      }
      if let app = NSApp.delegate as? AppDelegate,
         app.clientNotifications.handle(call, delegate: app, result: result) { return }
      if call.method == "screenPrivacyCoverage" {
        result(self == nil ? nil : "window")
        return
      }
      if call.method == "setScreenPrivacy" {
        guard let self, let enabled = call.arguments as? Bool else {
          result(FlutterError(code: "screen_privacy_invalid", message: nil, details: nil))
          return
        }
        self.screenPrivacyEnabled = enabled
        self.sharingType = enabled ? .none : .readOnly
        self.workspaceWindows.values.forEach { $0.sharingType = self.sharingType }
        self.account.screenPrivacyEnabled = enabled
        result(nil)
        return
      }
      if call.method == "reviewedDocumentMode" {
        result(self == nil ? nil : "inPlace")
        return
      }
      if ["chooseReviewedDocument", "saveReviewedDocument", "releaseReviewedDocument"].contains(call.method) {
        guard let self else { result(nil); return }
        self.reviewedDocuments.handle(call, result: result) { selected in
          let window = self.workspaceWindows.values.first(where: { $0.isKeyWindow }) ?? self
          guard window.attachedSheet == nil else { return false }
          let panel = NSOpenPanel()
          panel.allowsMultipleSelection = false
          panel.canChooseDirectories = false
          panel.resolvesAliases = false
          if self.screenPrivacyEnabled { panel.sharingType = .none }
          panel.beginSheetModal(for: window) { selected($0 == .OK ? panel.url : nil) }
          return true
        }
        return
      }
      if self?.attachmentSources.handle(call, result: result) == true { return }
      if self?.pluginInputs.handle(call, result: result) == true { return }
      if call.method == "attachmentClipboardLimit" {
        result(self == nil ? nil : AttachmentPayload.maximumBytes)
        return
      }
      if call.method == "pasteLocalAttachment" {
        guard call.arguments == nil, let self else { result(nil); return }
        self.pasteAttachment(result: result)
        return
      }
      if call.method == "copyLocalAttachment" {
        result(self?.copyAttachment(call.arguments) ?? false)
        return
      }
      if call.method == "pluginDirectorySelection" {
        result("scoped")
        return
      }
      if call.method == "cancelLocalPluginSelection" {
        if let id = call.arguments as? Int64, self?.pluginPicker?.id == id {
          self?.cancelPluginPicker()
        }
        result(nil)
        return
      }
      guard call.method == "selectLocalPlugin" else {
        result(FlutterMethodNotImplemented)
        return
      }
      guard let window = self else { result(nil); return }
      guard let fields = call.arguments as? [String: Int64], fields.count == 2,
            let id = fields["selection"], id > 0, let timeout = fields["timeoutMs"], timeout > 0 else {
        result(FlutterError(code: "document_picker_invalid", message: nil, details: nil))
        return
      }
      guard window.pluginPicker == nil, window.attachedSheet == nil else {
        result(FlutterError(code: "document_picker_busy", message: nil, details: nil))
        return
      }
      let request = PluginPicker(id: id)
      window.pluginPicker = request
      let panel = NSOpenPanel()
      request.panel = panel
      if window.screenPrivacyEnabled { panel.sharingType = .none }
      panel.canChooseFiles = true
      panel.canChooseDirectories = true
      panel.allowsMultipleSelection = false
      panel.allowedContentTypes = ["gz", "tgz", "json"].compactMap { UTType(filenameExtension: $0) }
      panel.beginSheetModal(for: window) { [weak window] response in
        guard let window, window.pluginPicker === request else { result(nil); return }
        request.panel = nil
        guard response == .OK, let url = panel.url else {
          window.pluginPicker = nil
          result(nil)
          return
        }
        window.readPluginSelection(url, picker: request) { [weak window] files, cancelled in
          if window?.pluginPicker === request { window?.pluginPicker = nil }
          if let files {
            result(["name": url.lastPathComponent,
                    "files": files])
          } else if cancelled {
            result(nil)
          } else {
            result(FlutterError(code: "package_unreadable", message: nil, details: nil))
          }
        }
      }
    }

  }

  func finishTray(completion: @escaping () -> Void) {
    let group = DispatchGroup()
    group.enter()
    account.closeWindow { group.leave() }
    group.enter()
    pluginRuntime.finish { group.leave() }
    group.notify(queue: .main, execute: completion)
  }

  func windowWillClose(_ notification: Notification) {
    guard let closed = notification.object as? NSWindow,
          let id = workspaceWindows.first(where: { $0.value === closed })?.key else { return }
    workspaceWindows.removeValue(forKey: id)
    closed.contentViewController = nil
    if isVisible { makeKeyAndOrderFront(nil) }
    workspaceChannel?.invokeMethod("closed", arguments: id)
  }

  private func handleWorkspace(_ call: FlutterMethodCall, result: FlutterResult) {
    switch call.method {
    case "supported":
      result(supportsWorkspaceWindow)
    case "focusMain":
      showFromTray()
      result(nil)
    case "open":
      guard supportsWorkspaceWindow, canPresentWorkspace,
            let title = call.arguments as? String, !title.isEmpty, !title.utf8.contains(0),
            let main = contentViewController as? FlutterViewController else {
        result(nil)
        return
      }
      let controller = FlutterViewController(engine: main.engine, nibName: nil, bundle: nil)
      guard controller.attached() else { result(nil); return }
      let window = NSWindow(
        contentRect: NSRect(x: 0, y: 0, width: 680, height: 480),
        styleMask: [.titled, .closable, .miniaturizable, .resizable],
        backing: .buffered,
        defer: false
      )
      window.isReleasedWhenClosed = false
      window.sharingType = screenPrivacyEnabled ? .none : .readOnly
      window.contentMinSize = NSSize(width: 320, height: 230)
      window.title = title
      window.delegate = self
      window.contentViewController = controller
      let origin = workspaceWindows.values.first(where: { $0.isKeyWindow })?.frame ?? frame
      window.cascadeTopLeft(from: NSPoint(x: origin.minX + 24, y: origin.maxY - 24))
      if let screen {
        window.setFrame(window.constrainFrameRect(window.frame, to: screen), display: false)
      }
      let id = Int(controller.viewIdentifier)
      workspaceWindows[id] = window
      window.makeKeyAndOrderFront(nil)
      result(id)
    case "focus", "close":
      if let id = call.arguments as? Int, let window = workspaceWindows[id] {
        if call.method == "close" { window.close() }
        else if canPresentWorkspace { window.makeKeyAndOrderFront(nil) }
      }
      result(nil)
    default:
      result(FlutterMethodNotImplemented)
    }
  }

  private func dropFrame(_ values: [Any]) -> CGRect? {
    guard let points = values as? [Double], points.count == 4,
          points.allSatisfy({ $0.isFinite && $0 >= 0 && $0 <= 32768 }),
          points[2] > 0, points[3] > 0 else { return nil }
    return CGRect(x: points[0], y: points[1], width: points[2], height: points[3])
  }

  private func setDropRegion(_ arguments: Any?) {
    guard let values = arguments as? [Any], let id = values.first as? Int, id > 0 else { return }
    if values.count == 1 {
      dropRegions.removeValue(forKey: id)
      setHighlightedDrops(highlightedDrops.subtracting([id]))
      return
    }
    guard values.count == 7, let name = values[1] as? String, let view = values[2] as? Int,
          let kind = DropKind(rawValue: name),
          let frame = dropFrame(Array(values.dropFirst(3))) else { return }
    dropRegions[id] = DropRegion(kind: kind, frame: frame, view: view)
  }

  private func setHighlightedDrops(_ ids: Set<Int>) {
    guard highlightedDrops != ids else { return }
    highlightedDrops = ids
    dropChannel?.invokeMethod("highlights", arguments: ids.sorted())
  }

  private func draggedFile(_ info: NSDraggingInfo) -> URL? {
    guard !readingDrop, attachedSheet == nil, isVisible,
          info.draggingSourceOperationMask.contains(.copy),
          info.draggingPasteboard.pasteboardItems?.count == 1,
          let urls = info.draggingPasteboard.readObjects(
            forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]
          ) as? [URL], urls.count == 1 else { return nil }
    return urls.first
  }

  private func dropTarget(_ info: NSDraggingInfo, matching url: URL) -> (Int, DropRegion)? {
    guard let contentView, let controller = contentViewController as? FlutterViewController else { return nil }
    let location = contentView.convert(info.draggingLocation, from: nil)
    let y = contentView.isFlipped ? location.y : contentView.bounds.maxY - location.y
    let point = CGPoint(x: location.x, y: y)
    let hit = dropRegions.lazy.filter {
      $0.value.view == Int(controller.viewIdentifier) &&
        $0.value.frame.contains(point) && $0.value.kind.accepts(url)
    }.max { $0.key < $1.key }
    return hit.map { ($0.key, $0.value) }
  }

  func draggingEntered(_ sender: NSDraggingInfo) -> NSDragOperation { draggingUpdated(sender) }

  func draggingUpdated(_ sender: NSDraggingInfo) -> NSDragOperation {
    guard let url = draggedFile(sender) else {
      setHighlightedDrops([])
      return []
    }
    let target = dropTarget(sender, matching: url)
    setHighlightedDrops(target.map { Set([$0.0]) } ?? [])
    return target == nil ? [] : .copy
  }

  func draggingExited(_ sender: NSDraggingInfo?) { setHighlightedDrops([]) }

  func draggingEnded(_ sender: NSDraggingInfo) { setHighlightedDrops([]) }

  func performDragOperation(_ sender: NSDraggingInfo) -> Bool {
    setHighlightedDrops([])
    guard let url = draggedFile(sender), let (id, region) = dropTarget(sender, matching: url)
    else { return false }
    readingDrop = true
    if region.kind == .attachment {
      attachmentSources.select([url]) { [weak self] files in
        guard let self else { return }
        self.readingDrop = false
        guard let file = files.first, let token = file["source"] as? Int64 else { return }
        let sources = self.attachmentSources
        guard self.dropRegions[id] == region, self.isVisible, self.attachedSheet == nil,
              let channel = self.dropChannel else { sources.release([token]); return }
        channel.invokeMethod("drop", arguments: ["id": id, "files": file]) { _ in
          sources.release([token])
        }
      }
      return true
    }
    if region.kind == .plugin {
      let inputs = pluginInputs
      readPluginSelection(url) { [weak self] files, cancelled in
        self?.readingDrop = false
        let token = files?["pluginInput"] as? Int64
        guard let self, !cancelled, self.dropRegions[id] == region, self.isVisible,
              let channel = self.dropChannel else {
          if let token { inputs.release(token) }
          return
        }
        var response: [String: Any] = ["id": id]
        if let files {
          response["files"] = files
          response["name"] = url.lastPathComponent
        }
        channel.invokeMethod("drop", arguments: response) { _ in
          if let token { inputs.release(token) }
        }
      }
      return true
    }
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      let files = Self.readDroppedImport(url, kind: region.kind)
      DispatchQueue.main.async {
        guard let self else { return }
        self.readingDrop = false
        guard self.dropRegions[id] == region, self.isVisible, self.attachedSheet == nil else { return }
        var response: [String: Any] = ["id": id]
        if let files {
          response["files"] = files.mapValues { FlutterStandardTypedData(bytes: $0) }
          response["name"] = url.lastPathComponent
        }
        self.dropChannel?.invokeMethod("drop", arguments: response)
      }
    }
    return true
  }

  private static let imageLimit = 2 * 1024 * 1024
  private static let attachmentClipboardType = NSPasteboard.PasteboardType(AttachmentPayload.dataType)
  private static let attachmentNameClipboardType = NSPasteboard.PasteboardType(AttachmentPayload.nameType)

  private var attachmentClipboardWindow: NSWindow? {
    guard NSApp.isActive, let window = NSApp.keyWindow,
          window === self || workspaceWindows.values.contains(where: { $0 === window }),
          window.attachedSheet == nil else { return nil }
    return window
  }

  private func copyAttachment(_ arguments: Any?) -> Bool {
    guard attachmentClipboardWindow != nil, let payload = AttachmentPayload(arguments) else { return false }
    let item = NSPasteboardItem()
    guard item.setData(payload.bytes, forType: Self.attachmentClipboardType) else { return false }
    if let name = payload.name {
      guard item.setString(name, forType: Self.attachmentNameClipboardType) else { return false }
    }
    let board = NSPasteboard.general
    board.clearContents()
    return board.writeObjects([item])
  }

  private func pasteAttachment(result: @escaping FlutterResult) {
    guard let window = attachmentClipboardWindow else { result(nil); return }
    let board = NSPasteboard.general
    guard let items = board.pasteboardItems, items.count == 1, let item = items.first else { result(nil); return }
    if item.types.contains(Self.attachmentClipboardType) {
      let name = item.string(forType: Self.attachmentNameClipboardType)
      guard let bytes = item.data(forType: Self.attachmentClipboardType),
            let payload = AttachmentPayload(bytes: bytes, name: name) else {
        result(FlutterError(code: "local_attachment_invalid", message: nil, details: nil))
        return
      }
      result(payload.value)
      return
    }
    if let urls = board.readObjects(
      forClasses: [NSURL.self], options: [.urlReadingFileURLsOnly: true]
    ) as? [URL], urls.count == 1, let url = urls.first, DropKind.attachment.accepts(url) {
      attachmentSources.select([url]) { files in
        guard NSApp.keyWindow === window else {
          self.attachmentSources.release(files.compactMap { $0["source"] as? Int64 })
          result(nil)
          return
        }
        result(files.first)
      }
      return
    }
    let jpeg = NSPasteboard.PasteboardType(UTType.jpeg.identifier)
    guard let type = board.availableType(from: [.png, jpeg, .tiff]), let bytes = board.data(forType: type)
    else { result(nil); return }
    guard !bytes.isEmpty, bytes.count <= Self.imageLimit else {
      result(FlutterError(code: "local_image_size", message: nil, details: nil))
      return
    }
    if type != .tiff {
      result(["bytes": FlutterStandardTypedData(bytes: bytes)])
      return
    }
    DispatchQueue.global(qos: .userInitiated).async {
      let png = Self.clipboardPng(bytes)
      DispatchQueue.main.async {
        guard NSApp.keyWindow === window else { result(nil); return }
        if let png { result(["bytes": FlutterStandardTypedData(bytes: png)]) }
        else { result(FlutterError(code: "local_image_invalid", message: nil, details: nil)) }
      }
    }
  }

  private static func clipboardPng(_ data: Data) -> Data? {
    guard let source = CGImageSourceCreateWithData(data as CFData, [kCGImageSourceShouldCache: false] as CFDictionary),
          CGImageSourceGetCount(source) == 1,
          let properties = CGImageSourceCopyPropertiesAtIndex(source, 0, nil) as? [CFString: Any],
          let width = properties[kCGImagePropertyPixelWidth] as? Int,
          let height = properties[kCGImagePropertyPixelHeight] as? Int,
          (1...4096).contains(width), (1...4096).contains(height), width * height <= 4 * 1024 * 1024,
          let image = CGImageSourceCreateThumbnailAtIndex(source, 0, [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceThumbnailMaxPixelSize: 512,
          ] as CFDictionary) else { return nil }
    let png = NSMutableData()
    guard let encoder = CGImageDestinationCreateWithData(png, UTType.png.identifier as CFString, 1, nil)
    else { return nil }
    CGImageDestinationAddImage(encoder, image, nil)
    guard CGImageDestinationFinalize(encoder), png.length <= imageLimit else { return nil }
    return png as Data
  }

  private static func readDroppedImport(_ url: URL, kind: DropKind) -> [String: Data]? {
    switch kind {
    case .plugin, .attachment:
      return nil
    case .theme:
      if url.pathExtension.lowercased() == "json" {
        return ScopedInput(url)?.contents(limit: 16 * 1024).map { ["file": $0] }
      }
      return ScopedInput(url)?.contents(limit: 4 * 1024 * 1024).map { ["file": $0] }
    case .serverProfile:
      return ScopedInput(url)?.contents(limit: 128 * 1024).map { ["file": $0] }
    }
  }

  private func cancelPluginPicker() {
    let panel = pluginPicker?.panel
    pluginPicker = nil
    panel?.cancel(nil)
  }

  private func readPluginSelection(
    _ url: URL, picker: PluginPicker? = nil, _ complete: @escaping ([String: Any]?, Bool) -> Void
  ) {
    guard DropKind.plugin.accepts(url) else { complete(nil, false); return }
    let isManifest = !url.hasDirectoryPath && url.lastPathComponent == "plugin.json"
    let directory = isManifest ? url.deletingLastPathComponent() : url
    let inputs = pluginInputs
    inputs.select(directory, directory: isManifest || url.hasDirectoryPath) { [weak self] files, denied in
      guard let self, self.pluginInputs === inputs, picker == nil || self.pluginPicker === picker else {
        if let id = files?["pluginInput"] as? Int64 { inputs.release(id) }
        complete(nil, true)
        return
      }
      guard isManifest, denied, self.attachedSheet == nil else { complete(files, false); return }
      // A single file grant may not cover its sibling script and packs.
      let panel = NSOpenPanel()
      panel.directoryURL = directory
      panel.canChooseFiles = false
      panel.canChooseDirectories = true
      if self.screenPrivacyEnabled { panel.sharingType = .none }
      picker?.panel = panel
      panel.beginSheetModal(for: self) { [weak self] response in
        picker?.panel = nil
        guard let self, self.pluginInputs === inputs, picker == nil || self.pluginPicker === picker,
              response == .OK, let chosen = panel.url else { complete(nil, true); return }
        guard chosen.standardizedFileURL.path == directory.standardizedFileURL.path
        else { complete(nil, false); return }
        self.readPluginSelection(chosen, picker: picker, complete)
      }
    }
  }
}
