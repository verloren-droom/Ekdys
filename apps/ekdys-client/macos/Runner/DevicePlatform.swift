import AppKit
import CoreLocation

enum DevicePlatform {
  static var foreground: Bool { NSApp.isActive && NSApp.keyWindow?.isVisible == true }
  static let didHide = NSApplication.didHideNotification
  static let resigned = NSApplication.didResignActiveNotification
  static let activated = [NSApplication.didBecomeActiveNotification, NSWindow.didBecomeKeyNotification]

  static func available(_ operation: String) -> Bool {
    switch operation {
    case "client.camera.capture", "client.microphone.record", "client.haptics.pulse",
         "client.location.approximate", "client.bluetooth.scan", "client.clipboard.read", "client.clipboard.write":
      return true
    default: return false
    }
  }

  static func locationAllowed(_ manager: CLLocationManager) -> Bool { manager.authorizationStatus == .authorized }

  static func pulse() {
    NSHapticFeedbackManager.defaultPerformer.perform(.alignment, performanceTime: .now)
  }

  static func clipboard(_ operation: String, text: String?) -> (String, [String: Any]) {
    let write = operation == "client.clipboard.write"
    var command: [String: Any] = ["clipboardVersion": 1, "operation": write ? "write" : "read"]
    if write { command["text"] = text } else { command["maxBytes"] = 512 }
    do {
      let input = try JSONSerialization.data(withJSONObject: command)
      let data = try ClipboardAdapter().perform(input)
      let value = try ClipboardJSON.object(data)
      return ("ok", write ? [:] : ["text": value["text"] ?? NSNull()])
    } catch { return (write ? "unknown" : "unavailable", [:]) }
  }
}
