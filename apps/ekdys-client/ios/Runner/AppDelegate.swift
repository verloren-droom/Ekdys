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
        if call.method == "screenPrivacyCoverage" {
          result(self == nil ? nil : "scene")
          return
        }
        guard call.method == "setScreenPrivacy" else {
          guard let exports else { result(FlutterMethodNotImplemented); return }
          return exports.handle(call, result: result)
        }
        guard let self, let enabled = call.arguments as? Bool else {
          result(FlutterError(code: "screen_privacy_invalid", message: nil, details: nil))
          return
        }
        self.screenPrivacyEnabled = enabled
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
          (scene.delegate as? SceneDelegate)?.refreshPrivacyCover()
        }
        result(nil)
      }
  }

  deinit {
    keyboard?.close()
    exports?.close()
  }
}
