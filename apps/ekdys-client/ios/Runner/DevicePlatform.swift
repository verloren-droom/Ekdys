import AVFoundation
import CoreHaptics
import CoreLocation
import UIKit
import UniformTypeIdentifiers

enum DevicePlatform {
  private static var activeWindow: UIWindow? {
    for case let scene as UIWindowScene in UIApplication.shared.connectedScenes
      where scene.activationState == .foregroundActive {
      if let window = scene.keyWindow, !window.isHidden { return window }
    }
    return nil
  }

  static var foreground: Bool { activeWindow != nil }

  static var presenter: UIViewController? {
    let root = activeWindow?.rootViewController
    return root?.presentedViewController == nil ? root : nil
  }
  static let didHide = UIScene.didEnterBackgroundNotification
  static let resigned = UIScene.willDeactivateNotification
  static let activated = [UIScene.didActivateNotification, UIWindow.didBecomeKeyNotification]

  static func available(_ operation: String) -> Bool {
    switch operation {
    case "client.location.approximate", "client.clipboard.read", "client.clipboard.write": return true
    #if !targetEnvironment(simulator)
    case "client.haptics.pulse": return CHHapticEngine.capabilitiesForHardware().supportsHaptics
    case "client.nfc.read": return DeviceTagReader.available
    case "client.camera.capture": return AVCaptureDevice.default(for: .video) != nil
    case "client.microphone.record": return AVCaptureDevice.default(for: .audio) != nil
    case "client.bluetooth.scan": return true // Powered state is reported by CoreBluetooth after consent.
    #endif
    default: return false
    }
  }

  static func locationAllowed(_ manager: CLLocationManager) -> Bool {
    let status = manager.authorizationStatus
    return status == .authorizedWhenInUse || status == .authorizedAlways
  }

  static func pulse() { UIImpactFeedbackGenerator(style: .light).impactOccurred() }

  static func clipboard(_ operation: String, text: String?, board: UIPasteboard = .general) -> (String, [String: Any]) {
    let format = UTType.utf8PlainText.identifier
    if operation == "client.clipboard.write" {
      guard let text, text.utf8.count <= 512 else { return ("failed", [:]) }
      board.setItems([[format: Data(text.utf8)]], options: [.localOnly: true])
      return ("ok", [:])
    }
    guard board.numberOfItems > 0 else { return ("ok", ["text": NSNull()]) }
    guard board.numberOfItems == 1, board.types.contains(format),
          let bytes = board.data(forPasteboardType: format), bytes.count <= 512,
          let value = String(data: bytes, encoding: .utf8) else { return ("unavailable", [:]) }
    return ("ok", ["text": value])
  }
}
