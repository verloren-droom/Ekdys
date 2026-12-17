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
          (url.lastPathComponent == "theme.json" || url.pathExtension.lowercased() == "zip")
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
  private var dropRegions: [Int: DropRegion] = [:]
  private var highlightedDrops: Set<Int> = []
  private var readingDrop = false

  private var workspaceChannel: FlutterMethodChannel?
  private var workspaceWindows: [Int: NSWindow] = [:]
  private var supportsWorkspaceWindow = false
  var canRestoreFromTray: Bool { tray?.isAvailable == true }

  func windowShouldClose(_ sender: NSWindow) -> Bool {
    if EkdysMain.pluginPreview { return true }
    if workspaceWindows.values.contains(where: { $0 === sender }) { return true }
    devices?.cancel()
    guard canRestoreFromTray else {
      Array(workspaceWindows.values).forEach { $0.close() }
      account.closeWindow()
      return true
    }
    if !detaching && attachedSheet == nil && account.canDetach && !readingDrop {
      detachToTray()
    }
    return false
  }

  func suspendHidden() {
    if !isVisible && canRestoreFromTray && !detaching && attachedSheet == nil
        && account.canDetach && !readingDrop {
      detachToTray()
    }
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

  private func detachToTray() {
    guard let controller = contentViewController as? FlutterViewController else { return }
    detaching = true
    tray?.prepareToSuspend { [weak self, weak controller] response in
      guard let self else { return }
      guard let values = response as? [String: Any],
            let labels = values["announcement"] as? [String], labels.count == 2,
            labels.allSatisfy({ !$0.isEmpty && $0.utf8.count <= 512 }) else {
        self.detaching = false
        let reopen = self.reopenRequested
        self.reopenRequested = false
        let hide = response as? String == "hide" && !reopen && self.attachedSheet == nil
        if hide {
          self.workspaceWindows.values.forEach { $0.orderOut(nil) }
          self.orderOut(nil)
        }
        self.tray?.resumeInterface(cancelled: !hide)
        return
      }
      let owner = (values["account"] as? [String]).flatMap { owner in
        owner.count == 2 && owner[0].utf8.count <= 64 && owner[1].utf8.count == 64 ? owner : nil
      }
      self.account.prepareToDetach { [weak self, weak controller] in
        guard let self, let controller else { return }
        self.detaching = false
        let reopen = self.reopenRequested
        self.reopenRequested = false
        guard self.pluginRuntime.canDetach,
              self.account.canDetach, self.attachedSheet == nil,
              !self.readingDrop else {
          self.tray?.resumeInterface(cancelled: true)
          return
        }
        let app = NSApp.delegate as? AppDelegate
        app?.clientNotifications.detach()
        self.orderOut(nil)
        Array(self.workspaceWindows.values).forEach { $0.close() }
        self.setHighlightedDrops([])
        self.dropRegions.removeAll()
        self.unregisterDraggedTypes()
        self.account.detach()
        self.tray?.detach(accountOwner: owner)
        self.devices?.cancel()
        self.devices = nil
        self.keyboard?.close()
        self.keyboard = nil
        self.reviewedDocuments.close()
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
        if reopen { self.showFromTray() }
        else {
          app?.startTrayAnnouncements(self.account, labels: labels)
        }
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
      guard call.method == "selectLocalPlugin", call.arguments == nil else {
        result(FlutterMethodNotImplemented)
        return
      }
      guard let window = self else { result(nil); return }
      let panel = NSOpenPanel()
      if window.screenPrivacyEnabled { panel.sharingType = .none }
      panel.canChooseFiles = true
      panel.canChooseDirectories = true
      panel.allowsMultipleSelection = false
      panel.allowedContentTypes = ["gz", "tgz", "json"].compactMap { UTType(filenameExtension: $0) }
      panel.beginSheetModal(for: window) { response in
        guard response == .OK, let url = panel.url else { result(nil); return }
        window.readPluginSelection(url) { files, cancelled in
          if let files {
            result(["name": url.lastPathComponent,
                    "files": files.mapValues { FlutterStandardTypedData(bytes: $0) }])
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
      guard supportsWorkspaceWindow, isVisible, attachedSheet == nil,
            let title = call.arguments as? String, !title.isEmpty, title.utf8.count <= 512,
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
        if call.method == "focus" { window.makeKeyAndOrderFront(nil) }
        else { window.close() }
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
      readPluginSelection(url) { [weak self] files, cancelled in
        guard let self else { return }
        self.readingDrop = false
        guard !cancelled, self.dropRegions[id] == region, self.isVisible else { return }
        var response: [String: Any] = ["id": id]
        if let files {
          response["files"] = files.mapValues { FlutterStandardTypedData(bytes: $0) }
          response["name"] = url.lastPathComponent
        }
        self.dropChannel?.invokeMethod("drop", arguments: response)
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
    let name = url.lastPathComponent
    switch kind {
    case .plugin, .attachment:
      return nil
    case .theme:
      if name == "theme.json" {
        return readFile(url, limit: 16 * 1024).map { ["file": $0] }
      }
      return readFile(url, limit: 4 * 1024 * 1024).map { ["file": $0] }
    case .serverProfile:
      return readFile(url, limit: 128 * 1024).map { ["file": $0] }
    }
  }

  private func readPluginSelection(_ url: URL, _ complete: @escaping ([String: Data]?, Bool) -> Void) {
    DispatchQueue.global(qos: .userInitiated).async { [weak self] in
      let isManifest = !url.hasDirectoryPath && url.lastPathComponent == "plugin.json"
      let directory = isManifest ? url.deletingLastPathComponent() : url
      var permissionDenied = false
      let files: [String: Data]?
      if isManifest || url.hasDirectoryPath {
        files = Self.readSelectedPackage(directory, permissionDenied: &permissionDenied)
      } else if DropKind.plugin.accepts(url) {
        files = Self.readFile(url, limit: 10 * 1024 * 1024).map { ["archive": $0] }
      } else {
        files = nil
      }
      let needsDirectory = isManifest && permissionDenied
      DispatchQueue.main.async {
        guard let self else { complete(nil, true); return }
        guard needsDirectory,
              self.attachedSheet == nil else { complete(files, false); return }
        // Selecting a single file may grant only that file under App Sandbox.
        let panel = NSOpenPanel()
        panel.directoryURL = directory
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        if self.screenPrivacyEnabled { panel.sharingType = .none }
        panel.beginSheetModal(for: self) { response in
          guard response == .OK, let chosen = panel.url else { complete(nil, true); return }
          guard chosen.standardizedFileURL.path == directory.standardizedFileURL.path
          else { complete(nil, false); return }
          self.readPluginSelection(chosen, complete)
        }
      }
    }
  }

  // Only bridge the OS-granted read. The CLI parses and admits both byte strings.
  private static func readSelectedPackage(_ url: URL, permissionDenied: inout Bool) -> [String: Data]? {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    let directory = url.withUnsafeFileSystemRepresentation { path in
      path.map { open($0, O_RDONLY | O_DIRECTORY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK) } ?? -1
    }
    guard directory >= 0 else {
      permissionDenied = errno == EACCES || errno == EPERM
      return nil
    }
    defer { Darwin.close(directory) }
    guard let manifest = readRegular(directory, "plugin.json", limit: 16_384, permissionDenied: &permissionDenied),
          let fields = (try? JSONSerialization.jsonObject(with: manifest)) as? [String: Any],
          let main = fields["main"] as? String, main == "plugin.js" || main == "plugin.lua",
          let source = readRegular(directory, main, limit: 1024 * 1024, permissionDenied: &permissionDenied)
    else { return nil }
    var package = ["manifest": manifest, "source": source]
    var info = stat()
    if fstatat(directory, "resources.bin", &info, AT_SYMLINK_NOFOLLOW) == 0 {
      guard let resources = readRegular(directory, "resources.bin", limit: 8 * 1024 * 1024,
                                        permissionDenied: &permissionDenied)
      else { return nil }
      package["resources"] = resources
    } else if errno != ENOENT {
      permissionDenied = errno == EACCES || errno == EPERM
      return nil
    }
    return package
  }

  private static func readRegular(
    _ directory: Int32, _ name: String, limit: Int, permissionDenied: inout Bool
  ) -> Data? {
    var info = stat()
    guard fstatat(directory, name, &info, AT_SYMLINK_NOFOLLOW) == 0 else {
      permissionDenied = errno == EACCES || errno == EPERM
      return nil
    }
    guard info.st_mode & S_IFMT == S_IFREG, info.st_size > 0, info.st_size <= limit else { return nil }
    let fd = openat(directory, name, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC)
    guard fd >= 0 else {
      permissionDenied = errno == EACCES || errno == EPERM
      return nil
    }
    return readRegular(fd, limit: limit)
  }

  private static func readFile(_ url: URL, limit: Int) -> Data? {
    let scoped = url.startAccessingSecurityScopedResource()
    defer { if scoped { url.stopAccessingSecurityScopedResource() } }
    let fd = url.withUnsafeFileSystemRepresentation { path in
      path.map { open($0, O_RDONLY | O_NOFOLLOW | O_CLOEXEC | O_NONBLOCK) } ?? -1
    }
    return readRegular(fd, limit: limit)
  }

  private static func readRegular(_ fd: Int32, limit: Int) -> Data? {
    guard fd >= 0 else { return nil }
    let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    var info = stat()
    guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
          info.st_size > 0, info.st_size <= limit else { return nil }
    guard let data = try? file.read(upToCount: Int(info.st_size) + 1),
          data.count == info.st_size else { return nil }
    return data
  }
}
