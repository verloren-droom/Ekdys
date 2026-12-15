import UserNotifications
#if os(macOS)
import FlutterMacOS
#else
import Flutter
#endif

let pluginNotificationIdentifier = "app.ekdys.plugin-notification"

/// Each category owns one request, including the asynchronous permission check.
final class ClientNotifications {
  static let announcement = "app.ekdys.server-announcement"
  private static let identifiers = [
    "announcement": announcement,
    "registration": "app.ekdys.registration-applications",
    "avatarReview": "app.ekdys.avatar-review",
  ]
  private var latest = [String: UUID]()

  static func owns(_ identifier: String) -> Bool {
    identifier == pluginNotificationIdentifier || identifiers.values.contains(identifier)
  }

  func detach() {
    latest.removeAll()
  }

  func clear(_ identifier: String) {
    latest.removeValue(forKey: identifier)
    let center = UNUserNotificationCenter.current()
    center.removePendingNotificationRequests(withIdentifiers: [identifier])
    center.removeDeliveredNotifications(withIdentifiers: [identifier])
  }

  func post(_ id: String, labels: [String], delegate: UNUserNotificationCenterDelegate,
            completion: @escaping (Bool) -> Void) {
    let ticket = UUID()
    latest[id] = ticket
    delegate.allowsNotifications(false) { [weak self, weak delegate] allowed in
      guard let self, let delegate, allowed, self.latest[id] == ticket else {
        completion(false)
        return
      }
      delegate.postNotification(id, labels) { posted in
        // A clear can race the system add. Never withdraw a later request of the same kind.
        if posted && self.latest[id] == nil { self.clear(id) }
        completion(posted && self.latest[id] == ticket)
      }
    }
  }

  func handle(_ call: FlutterMethodCall, delegate: UNUserNotificationCenterDelegate,
              result: @escaping FlutterResult) -> Bool {
    switch call.method {
    case "notificationPermission":
      guard let request = call.arguments as? Bool else { result(false); return true }
      delegate.allowsNotifications(request) { result($0) }
    case "canPostClientNotification":
      guard let kind = call.arguments as? String, Self.identifiers[kind] != nil else {
        result(false)
        return true
      }
      delegate.allowsNotifications(false) { result($0) }
    case "showClientNotification":
      guard let values = call.arguments as? [String], values.count == 3,
            let id = Self.identifiers[values[0]],
            values.dropFirst().allSatisfy({ !$0.isEmpty && $0.utf8.count <= 512 }) else {
        result(false)
        return true
      }
      post(id, labels: Array(values.dropFirst()), delegate: delegate) { result($0) }
    case "clearClientNotification":
      if let kind = call.arguments as? String, let id = Self.identifiers[kind] { clear(id) }
      result(nil)
    default:
      return false
    }
    return true
  }
}

extension UNUserNotificationCenterDelegate {
  func allowsNotifications(_ request: Bool, _ reply: @escaping (Bool) -> Void) {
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

  func postNotification(_ identifier: String, _ labels: [String], _ reply: @escaping (Bool) -> Void) {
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
    else if let labels { postNotification(pluginNotificationIdentifier, labels) { reply($0 ? "ok" : "failed") } }
    else { reply("failed") }
  }
}
