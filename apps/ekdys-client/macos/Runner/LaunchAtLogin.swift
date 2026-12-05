import CoreFoundation
import FlutterMacOS
import ServiceManagement

enum LaunchAtLogin {
  private static let queue = DispatchQueue(label: "com.benfach.ekdys.client.launch-at-login")

  static func handles(_ method: String) -> Bool {
    method == "getLaunchAtLogin" || method == "setLaunchAtLogin"
  }

  static func handle(_ call: FlutterMethodCall, result: @escaping FlutterResult) {
    let enabled: Bool?
    if call.method == "setLaunchAtLogin" {
      guard let value = call.arguments as? NSNumber,
            CFGetTypeID(value) == CFBooleanGetTypeID() else {
        result(FlutterError(code: "launch_at_login_invalid", message: nil, details: nil))
        return
      }
      enabled = value.boolValue
    } else {
      guard call.arguments == nil else {
        result(FlutterError(code: "launch_at_login_invalid", message: nil, details: nil))
        return
      }
      enabled = nil
    }

    guard #available(macOS 13.0, *) else {
      result("unsupported")
      return
    }
    let app = Bundle.main.bundleURL.resolvingSymlinksInPath()
    let path = app.path
    let temporary = FileManager.default.temporaryDirectory.resolvingSymlinksInPath().path
    guard app.pathExtension == "app", !app.pathComponents.contains("AppTranslocation"),
          !path.hasPrefix(temporary + "/"), !path.hasPrefix("/private/tmp/") else {
      result("temporaryLocation")
      return
    }
    queue.async {
      let service = SMAppService.mainApp
      let response: Any
      do {
        switch (enabled, service.status) {
        case (true?, .notRegistered), (true?, .notFound):
          try service.register()
        case (false?, .enabled), (false?, .requiresApproval):
          try service.unregister()
        default:
          break
        }
        response = statusName(service.status)
      } catch {
        let current = service.status
        if (enabled == true && (current == .enabled || current == .requiresApproval)) ||
           (enabled == false && current == .notRegistered) {
          response = statusName(current)
        } else {
          response = FlutterError(code: "launch_at_login_failed", message: nil, details: nil)
        }
      }
      DispatchQueue.main.async { result(response) }
    }
  }

  @available(macOS 13.0, *)
  private static func statusName(_ status: SMAppService.Status) -> String {
    switch status {
    case .notRegistered: return "disabled"
    case .enabled: return "enabled"
    case .requiresApproval: return "approvalRequired"
    case .notFound: return "notFound"
    @unknown default: return "unavailable"
    }
  }
}
