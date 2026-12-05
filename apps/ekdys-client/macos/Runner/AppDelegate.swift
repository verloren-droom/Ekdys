import Cocoa
import FlutterMacOS
import UserNotifications

// Claim the desktop session before AppKit loads the nib or starts Flutter.
/// A stale lock file is harmless: the kernel releases flock on process exit.
@main
enum EkdysMain {
  static func main() {
    do {
      let support = try FileManager.default.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                                 appropriateFor: nil, create: true)
      guard let identifier = Bundle.main.bundleIdentifier else { throw POSIXError(.EINVAL) }
      let folder = support.appendingPathComponent(identifier, isDirectory: true)
      try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true,
                                              attributes: [.posixPermissions: 0o700])
      let fd = open(folder.appendingPathComponent("desktop.lock").path,
                    O_CREAT | O_RDWR | O_NOFOLLOW | O_CLOEXEC, 0o600)
      guard fd >= 0 else { throw POSIXError(.EACCES) }
      defer { close(fd) }
      guard flock(fd, LOCK_EX | LOCK_NB) == 0 else {
        if errno == EWOULDBLOCK {
          DistributedNotificationCenter.default().postNotificationName(
            AppDelegate.reopenNotification, object: nil, userInfo: nil, deliverImmediately: true)
          return
        }
        throw POSIXError(.EIO)
      }
      let center = DistributedNotificationCenter.default()
      let observer = center.addObserver(forName: AppDelegate.reopenNotification, object: nil,
                                        queue: .main) { _ in
        (NSApp?.delegate as? AppDelegate)?.reopenMainWindow()
      }
      defer { center.removeObserver(observer) }
      _ = NSApplicationMain(CommandLine.argc, CommandLine.unsafeArgv)
    } catch {
      NSLog("Ekdys could not acquire its desktop session")
      exit(EXIT_FAILURE)
    }
  }
}

class AppDelegate: FlutterAppDelegate, UNUserNotificationCenterDelegate {
  static let reopenNotification = Notification.Name("\(Bundle.main.bundleIdentifier ?? ProcessInfo.processInfo.processName).reopen")
  fileprivate func reopenMainWindow() {
    DispatchQueue.main.async {
      NSApp.windows.compactMap { $0 as? MainFlutterWindow }.first?.showFromTray()
      NSApp.activate(ignoringOtherApps: true)
    }
  }

  private let clientNotifications = [
    "announcement": "app.ekdys.server-announcement",
    "registration": "app.ekdys.registration-applications",
    "avatarReview": "app.ekdys.avatar-review",
  ]
  private let pluginNotification = "app.ekdys.plugin-notification"
  private var trayTimer: Timer?
  private var trayGeneration = 0
  private var interfaceGeneration = 0
  private var finishing = false
  private weak var notifiedSession: AccountSession?
  private var notifiedOffer: String?

  func interfaceWillDetach() {
    interfaceGeneration += 1
  }

  func stopTrayAnnouncements() {
    trayGeneration += 1
    trayTimer?.invalidate()
    trayTimer = nil
  }

  func endTrayAnnouncements() {
    stopTrayAnnouncements()
    notifiedSession = nil
    notifiedOffer = nil
    guard let identifier = clientNotifications["announcement"] else { return }
    let center = UNUserNotificationCenter.current()
    center.removePendingNotificationRequests(withIdentifiers: [identifier])
    center.removeDeliveredNotifications(withIdentifiers: [identifier])
  }

  func startTrayAnnouncements(_ account: AccountLogin, labels: [String]) {
    stopTrayAnnouncements()
    pollTrayAnnouncements(account, labels: labels, generation: trayGeneration)
  }

  func wasTrayAnnouncementNotified(_ offer: String, session: AccountSession?) -> Bool {
    session != nil && session === notifiedSession && offer == notifiedOffer
  }

  private func pollTrayAnnouncements(_ account: AccountLogin, labels: [String], generation: Int) {
    guard let session = account.announcementSession else { return }
    allowsNotifications(false) { [weak self, weak account, weak session] allowed in
      guard let self, let account, let session, allowed, generation == self.trayGeneration,
            account.announcementSession === session else { return }
      account.pollTrayAnnouncement { [weak self, weak account, weak session] offer in
        guard let self, let account, let session, generation == self.trayGeneration,
              account.announcementSession === session else { return }
        if let offer {
          guard !self.wasTrayAnnouncementNotified(offer, session: session),
                let identifier = self.clientNotifications["announcement"] else { return }
          self.notifiedOffer = offer
          self.notifiedSession = session
          self.postNotification(identifier, labels) { [weak self] posted in
            guard let self, !posted, self.notifiedSession === session,
                  self.notifiedOffer == offer else { return }
            self.notifiedSession = nil
            self.notifiedOffer = nil
          }
          return
        }
        let timer = Timer(timeInterval: 60, repeats: false) { [weak self, weak account] _ in
          guard let self, let account, generation == self.trayGeneration else { return }
          self.trayTimer = nil
          self.pollTrayAnnouncements(account, labels: labels, generation: generation)
        }
        timer.tolerance = 5
        self.trayTimer = timer
        RunLoop.main.add(timer, forMode: .common)
      }
    }
  }

  private func ownsNotification(_ identifier: String) -> Bool {
    identifier == pluginNotification || clientNotifications.values.contains(identifier)
  }

  private func allowsNotifications(_ request: Bool, _ reply: @escaping (Bool) -> Void) {
    let center = UNUserNotificationCenter.current()
    center.delegate = self
    func allowed(_ settings: UNNotificationSettings) -> Bool {
      settings.authorizationStatus == .authorized &&
        (settings.alertSetting == .enabled || settings.notificationCenterSetting == .enabled)
    }
    center.getNotificationSettings { settings in
      if request && settings.authorizationStatus == .notDetermined {
        center.requestAuthorization(options: [.alert]) { granted, _ in
          center.getNotificationSettings { updated in
            DispatchQueue.main.async { reply(granted && allowed(updated)) }
          }
        }
      } else {
        DispatchQueue.main.async { reply(allowed(settings)) }
      }
    }
  }

  private func postNotification(_ identifier: String, _ labels: [String], _ reply: @escaping (Bool) -> Void) {
    let center = UNUserNotificationCenter.current()
    center.delegate = self
    let content = UNMutableNotificationContent()
    content.title = labels[0]
    content.body = labels[1]
    center.add(UNNotificationRequest(identifier: identifier, content: content, trigger: nil)) { error in
      DispatchQueue.main.async { reply(error == nil) }
    }
  }

  func deliverPluginNotification(_ authorize: Bool, _ passive: Bool, _ labels: [String]?, _ reply: @escaping (String) -> Void) {
    if authorize { allowsNotifications(!passive) { reply($0 ? "authorized" : "denied") } }
    else if let labels { postNotification(pluginNotification, labels) { reply($0 ? "ok" : "failed") } }
    else { reply("failed") }
  }

  func handleClientNotification(_ call: FlutterMethodCall, result: @escaping FlutterResult) -> Bool {
    switch call.method {
    case "notificationPermission":
      guard let request = call.arguments as? Bool else { result(false); return true }
      allowsNotifications(request) { result($0) }
    case "canPostClientNotification":
      guard let kind = call.arguments as? String, clientNotifications[kind] != nil else {
        result(false)
        return true
      }
      allowsNotifications(false) { result($0) }
    case "showClientNotification":
      guard let values = call.arguments as? [String], values.count == 3,
            let identifier = clientNotifications[values[0]],
            values.dropFirst().allSatisfy({ !$0.isEmpty && $0.utf8.count <= 512 }) else {
        result(false)
        return true
      }
      let generation = interfaceGeneration
      allowsNotifications(false) { [weak self] allowed in
        guard let self, allowed, generation == self.interfaceGeneration else {
          result(false)
          return
        }
        self.postNotification(identifier, Array(values.dropFirst())) { result($0) }
      }
    case "clearClientNotification":
      guard let kind = call.arguments as? String, let identifier = clientNotifications[kind] else {
        result(nil)
        return true
      }
      let center = UNUserNotificationCenter.current()
      center.removePendingNotificationRequests(withIdentifiers: [identifier])
      center.removeDeliveredNotifications(withIdentifiers: [identifier])
      result(nil)
    default:
      return false
    }
    return true
  }

  func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                              withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
    completionHandler(ownsNotification(notification.request.identifier) ? [.banner, .list] : [])
  }

  func userNotificationCenter(_ center: UNUserNotificationCenter, didReceive response: UNNotificationResponse,
                              withCompletionHandler completionHandler: @escaping () -> Void) {
    guard ownsNotification(response.notification.request.identifier),
          response.actionIdentifier == UNNotificationDefaultActionIdentifier else {
      completionHandler()
      return
    }
    DispatchQueue.main.async { [weak self] in
      (self?.mainFlutterWindow as? MainFlutterWindow)?.showFromTray()
      completionHandler()
    }
  }

  override func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
    return (mainFlutterWindow as? MainFlutterWindow)?.canRestoreFromTray != true
  }

  override func applicationShouldTerminate(_ sender: NSApplication) -> NSApplication.TerminateReply {
    if finishing { return .terminateLater }
    guard let window = mainFlutterWindow as? MainFlutterWindow else {
      return super.applicationShouldTerminate(sender)
    }
    if window.contentViewController != nil {
      let decision = super.applicationShouldTerminate(sender)
      guard decision == .terminateNow else { return decision }
    }
    finishing = true
    endTrayAnnouncements()
    window.finishTray { sender.reply(toApplicationShouldTerminate: true) }
    return .terminateLater
  }

  override func applicationSupportsSecureRestorableState(_ app: NSApplication) -> Bool {
    return true
  }

  override func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
    if !flag { (mainFlutterWindow as? MainFlutterWindow)?.showFromTray() }
    return true
  }
}
