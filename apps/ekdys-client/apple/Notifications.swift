import UserNotifications

let pluginNotificationIdentifier = "app.ekdys.plugin-notification"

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
