import Flutter
import UIKit
import UserNotifications

private final class PluginNotifications: NSObject, UNUserNotificationCenterDelegate {
  func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                              withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
    completionHandler(notification.request.identifier == pluginNotificationIdentifier ? [.banner, .list] : [])
  }
}

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private let notifications = PluginNotifications()
  private(set) var devices: DeviceAccess?
  private var keyboard: KeyboardPresence?
  private var exports: AttachmentExport?
  private(set) var serverProfiles: ServerProfileChannel?
  private(set) var accounts: AccountLogin?
  private(set) var screenPrivacyEnabled = false
  override func application(
    _ application: UIApplication,
    didFinishLaunchingWithOptions launchOptions: [UIApplication.LaunchOptionsKey: Any]?
  ) -> Bool {
    return super.application(application, didFinishLaunchingWithOptions: launchOptions)
  }

  func didInitializeImplicitFlutterEngine(_ engineBridge: FlutterImplicitEngineBridge) {
    GeneratedPluginRegistrant.register(with: engineBridge.pluginRegistry)
    let messenger = engineBridge.applicationRegistrar.messenger()
    engineBridge.pluginRegistry.registrar(forPlugin: "LocalMediaPlayback")?
      .register(LocalMediaPlayback(messenger: messenger), withId: "app.ekdys/media")
    devices = DeviceAccess(messenger: messenger, notificationAction: notifications.deliverPluginNotification)
    keyboard?.close()
    keyboard = KeyboardPresence(messenger: messenger, active: UIApplication.didBecomeActiveNotification)
    serverProfiles = ServerProfileChannel(messenger: messenger)
    accounts?.close()
    accounts = AccountLogin(messenger: messenger)
    exports?.close()
    let exports = AttachmentExport()
    self.exports = exports
    FlutterMethodChannel(name: "app.ekdys/client", binaryMessenger: messenger)
      .setMethodCallHandler { [weak self, weak exports] call, result in
        switch call.method {
        case "attachmentClipboardLimit":
          result(AttachmentPayload.maximumBytes)
        case "copyLocalAttachment":
          guard DevicePlatform.presenter != nil, let payload = AttachmentPayload(call.arguments)
          else { result(false); return }
          payload.copy(to: .general)
          result(true)
        case "pasteLocalAttachment":
          guard call.arguments == nil, DevicePlatform.presenter != nil else { result(nil); return }
          let payload = AttachmentPayload.paste(from: .general)
          result(DevicePlatform.presenter == nil ? nil : payload)
        case "screenPrivacyCoverage":
          result(self == nil ? nil : "scene")
        case "setScreenPrivacy":
          guard let self, let enabled = call.arguments as? Bool else {
            result(FlutterError(code: "screen_privacy_invalid", message: nil, details: nil))
            return
          }
          self.screenPrivacyEnabled = enabled
          for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            (scene.delegate as? SceneDelegate)?.refreshPrivacyCover()
          }
          result(nil)
        default:
          guard let exports else { result(FlutterMethodNotImplemented); return }
          exports.handle(call, result: result)
        }
      }
  }

  deinit {
    keyboard?.close()
    exports?.close()
  }
}
