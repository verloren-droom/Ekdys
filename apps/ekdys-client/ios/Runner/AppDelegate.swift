import Flutter
import UIKit
import UniformTypeIdentifiers
import UserNotifications

private final class NotificationDelegate: NSObject, UNUserNotificationCenterDelegate {
  func userNotificationCenter(_ center: UNUserNotificationCenter, willPresent notification: UNNotification,
                              withCompletionHandler completionHandler: @escaping (UNNotificationPresentationOptions) -> Void) {
    completionHandler(ClientNotifications.owns(notification.request.identifier) ? [.banner, .list] : [])
  }
}

@main
@objc class AppDelegate: FlutterAppDelegate, FlutterImplicitEngineDelegate {
  private let notifications = NotificationDelegate()
  private let clientNotifications = ClientNotifications()
  private(set) var devices: DeviceAccess?
  private var keyboard: KeyboardPresence?
  private var clientChannel: FlutterMethodChannel?
  private var exports: AttachmentExport?
  private let sources = AttachmentSources()
  private let documentPicker = DocumentPicker()
  private let reviewedDocuments = ReviewedDocumentAccess()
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
    devices?.close()
    devices = DeviceAccess(messenger: messenger, notificationAction: notifications.deliverPluginNotification)
    keyboard?.close()
    keyboard = KeyboardPresence(messenger: messenger, active: UIApplication.didBecomeActiveNotification)
    serverProfiles = ServerProfileChannel(messenger: messenger)
    accounts?.close()
    accounts = AccountLogin(messenger: messenger)
    detachClient()
    exports = AttachmentExport(picker: documentPicker)
    let channel = FlutterMethodChannel(name: "app.ekdys/client", binaryMessenger: messenger)
    clientChannel = channel
    channel.setMethodCallHandler { [weak self, weak channel] call, reply in
      guard let self, let channel, self.clientChannel === channel, let exports = self.exports else { return }
      let result: FlutterResult = { [weak self, weak channel] response in
        guard let self, let channel, self.clientChannel === channel else { return }
        reply(response)
      }
      let sources = self.sources
      if self.clientNotifications.handle(call, delegate: self.notifications, result: result) { return }
      if sources.handle(call, result: result) { return }
      switch call.method {
      case "selectAttachmentFiles":
        guard let args = call.arguments as? [String: Any], let types = args["types"] as? [String],
              let count = args["maxCount"] as? Int else { result(FlutterMethodNotImplemented); return }
        let formats = types.compactMap { UTType(mimeType: $0) }
        let started = self.documentPicker.choose(formats, multiple: count > 1) { urls in
          guard urls.count <= count else {
            result(FlutterError(code: "attachment_count_exceeded", message: nil, details: nil))
            return
          }
          sources.select(urls) { result($0) }
        }
        if !started { result(FlutterError(code: "document_picker_busy", message: nil, details: nil)) }
      case "reviewedDocumentMode":
        result("inPlace")
      case "chooseReviewedDocument", "saveReviewedDocument", "releaseReviewedDocument":
        self.reviewedDocuments.handle(call, result: result) { selected in
          self.documentPicker.choose(.data, selected: selected)
        }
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
        result("scene")
      case "setScreenPrivacy":
        guard let enabled = call.arguments as? Bool else {
          result(FlutterError(code: "screen_privacy_invalid", message: nil, details: nil))
          return
        }
        self.screenPrivacyEnabled = enabled
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
          (scene.delegate as? SceneDelegate)?.refreshPrivacyCover()
        }
        result(nil)
      default:
        exports.handle(call, result: result)
      }
    }
  }

  private func detachClient() {
    clientChannel?.setMethodCallHandler(nil)
    clientChannel = nil
    exports?.close()
    exports = nil
    documentPicker.close()
    reviewedDocuments.close()
    sources.close()
    clientNotifications.detach()
  }

  deinit {
    keyboard?.close()
    detachClient()
  }
}
