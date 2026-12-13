import Flutter
import UIKit

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private(set) var devices: DeviceAccess?
  private var keyboard: KeyboardPresence?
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
    devices = DeviceAccess(messenger: messenger)
    keyboard?.close()
    keyboard = KeyboardPresence(messenger: messenger, active: UIApplication.didBecomeActiveNotification)
    serverProfiles = ServerProfileChannel(messenger: messenger)
    accounts?.close()
    accounts = AccountLogin(messenger: messenger)
    FlutterMethodChannel(name: "app.ekdys/client", binaryMessenger: messenger)
      .setMethodCallHandler { [weak self] call, result in
        if call.method == "screenPrivacyCoverage" {
          result(self == nil ? nil : "scene")
          return
        }
        guard call.method == "setScreenPrivacy" else {
          result(FlutterMethodNotImplemented)
          return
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

  deinit { keyboard?.close() }
}
