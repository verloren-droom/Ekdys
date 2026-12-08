import GameController
#if os(macOS)
import FlutterMacOS
#else
import Flutter
#endif

/// One subscription per Flutter engine. Observe device availability without capturing keys.
final class KeyboardPresence: NSObject, FlutterStreamHandler {
  private let channel: FlutterEventChannel
  private let active: Notification.Name
  private var observers: [NSObjectProtocol] = []

  init(messenger: FlutterBinaryMessenger, active: Notification.Name) {
    self.active = active
    channel = FlutterEventChannel(name: "app.ekdys/keyboard", binaryMessenger: messenger)
    super.init()
    channel.setStreamHandler(self)
  }

  func onListen(withArguments arguments: Any?, eventSink events: @escaping FlutterEventSink) -> FlutterError? {
    stop()
    for name in [Notification.Name.GCKeyboardDidConnect, .GCKeyboardDidDisconnect, active] {
      observers.append(NotificationCenter.default.addObserver(forName: name, object: nil, queue: .main) { _ in
        events(GCKeyboard.coalesced != nil)
      })
    }
    events(GCKeyboard.coalesced != nil)
    return nil
  }

  func onCancel(withArguments arguments: Any?) -> FlutterError? {
    stop()
    return nil
  }

  private func stop() {
    for observer in observers { NotificationCenter.default.removeObserver(observer) }
    observers.removeAll()
  }

  func close() {
    stop()
    channel.setStreamHandler(nil)
  }
}
