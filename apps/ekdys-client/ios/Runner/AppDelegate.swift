import Flutter
import UIKit
import GameController

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate, FlutterStreamHandler {
  private(set) var devices: DeviceAccess?
  private var keyboardObservers: [NSObjectProtocol] = []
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
    FlutterEventChannel(name: "app.ekdys/keyboard", binaryMessenger: messenger)
      .setStreamHandler(self)
    FlutterMethodChannel(name: "app.ekdys/client", binaryMessenger: messenger)
      .setMethodCallHandler { [weak self] call, result in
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

  func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    stopKeyboardObservation()
    if #available(iOS 14.0, *) {
      let update = { events(GCKeyboard.coalesced != nil) }
      for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect, UIApplication.didBecomeActiveNotification] {
        keyboardObservers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in update() })
      }
      update()
    } else {
      events(false)
    }
    return nil
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    stopKeyboardObservation()
    return nil
  }

  private func stopKeyboardObservation() {
    for observer in keyboardObservers { NotificationCenter.default.removeObserver(observer) }
    keyboardObservers.removeAll()
  }

  deinit {
    stopKeyboardObservation()
  }
}
