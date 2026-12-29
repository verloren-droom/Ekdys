import AVFoundation
import CoreBluetooth
import CoreLocation
#if os(macOS)
import FlutterMacOS
#else
import Flutter
#endif

/// Managers and timers exist only while one device request is outstanding.
final class DeviceAccess: NSObject, CBCentralManagerDelegate, CLLocationManagerDelegate {
  typealias NotificationAction = (Bool, Bool, [String]?, @escaping (String) -> Void) -> Void
  private static let notificationOperation = "client.notification.show"

  private final class Request {
    let id: String
    let reply: FlutterResult
    let deadline: TimeInterval
    var waitingForFocus = false
    var authorizing = false
    var passive = false
    var wroteClipboard = false
    var notificationStarted = false
    var expiry: Timer?
    var scanEnd: Timer?
    var capture: DeviceCapture?
    #if os(iOS) && !targetEnvironment(simulator)
    var nfc: DeviceTagReader?
    #endif
    var mediaType: AVMediaType?
    var bluetooth: CBCentralManager?
    var location: CLLocationManager?
    init(_ id: String, _ limit: Int, _ reply: @escaping FlutterResult) {
      self.id = id
      self.reply = reply
      self.deadline = ProcessInfo.processInfo.systemUptime + Double(limit) / 1000
    }
  }

  private var current: Request?
  private let channel: FlutterMethodChannel
  private let notifications: NotificationCenter
  private let notificationAction: NotificationAction

  init(messenger: FlutterBinaryMessenger, notifications: NotificationCenter = .default,
       notificationAction: @escaping NotificationAction) {
    self.notifications = notifications
    self.notificationAction = notificationAction
    channel = FlutterMethodChannel(name: "app.ekdys/device", binaryMessenger: messenger)
    super.init()
    channel.setMethodCallHandler { [weak self] call, reply in
      guard let self else { reply(["status": "unavailable"]); return }
      self.handle(call, reply: reply)
    }
    notifications.addObserver(self, selector: #selector(cancelForeground), name: DevicePlatform.didHide, object: nil)
    notifications.addObserver(self, selector: #selector(resignedActive), name: DevicePlatform.resigned, object: nil)
    for name in DevicePlatform.activated {
      notifications.addObserver(self, selector: #selector(focusRestored), name: name, object: nil)
    }
  }

  private func available(_ capability: String) -> Bool {
    capability == Self.notificationOperation || DevicePlatform.available(capability)
  }

  func handle(_ call: FlutterMethodCall, reply: @escaping FlutterResult) {
    if call.method == "available" {
      reply(available(call.arguments as? String ?? ""))
      return
    }
    if call.method == "cancel" {
      if let id = call.arguments as? String, id == self.current?.id { self.cancel() }
      reply(nil)
      return
    }
    guard ["perform","authorize"].contains(call.method), let args = call.arguments as? [String: Any],
          let id = args["request"] as? String, let operation = args["capability"] as? String,
          let limit = args["timeoutMs"] as? Int, (1...45000).contains(limit),
          self.current == nil, available(operation)
    else { reply(["status": "unavailable"]); return }
    let passive = args["passive"] as? Bool == true
    guard passive ? operation == Self.notificationOperation : DevicePlatform.foreground
    else { reply(["status": "unavailable"]); return }
    let request = Request(id, limit, reply)
    request.authorizing = call.method == "authorize"
    request.passive = passive
    self.current = request
    request.expiry = Timer.scheduledTimer(withTimeInterval: Double(limit) / 1000, repeats: false) {
      [weak self, weak request] _ in
      if let request { self?.finish(request, "timeout") }
    }
    switch operation {
    case "client.camera.capture", "client.microphone.record":
      let type: AVMediaType = operation == "client.camera.capture" ? .video : .audio
      request.mediaType = type
      func capture(_ allowed: Bool) {
        guard self.current === request else { return }
        guard allowed else { self.finish(request, "denied"); return }
        if request.authorizing { self.finish(request, "authorized"); return }
        guard DevicePlatform.foreground && ProcessInfo.processInfo.systemUptime < request.deadline else {
          self.finish(request, "cancelled"); return
        }
        let capture = DeviceCapture(type: type) { [weak self, weak request] status, data in
          if let request { self?.finish(request, status, data) }
        }
        request.capture = capture
        capture.start()
      }
      if request.authorizing && AVCaptureDevice.authorizationStatus(for: type) == .notDetermined {
        AVCaptureDevice.requestAccess(for: type) { granted in DispatchQueue.main.async { capture(granted) } }
      } else { capture(AVCaptureDevice.authorizationStatus(for: type) == .authorized) }
    case "client.clipboard.read", "client.clipboard.write":
      if request.authorizing { self.finish(request, "authorized"); return }
      let (status, data) = DevicePlatform.clipboard(operation, text: args["text"] as? String)
      request.wroteClipboard = operation == "client.clipboard.write" && status == "ok"
      self.finish(request, status, data)
    #if os(iOS) && !targetEnvironment(simulator)
    case "client.nfc.read":
      if request.authorizing { self.finish(request, "authorized"); return }
      let reader = DeviceTagReader { [weak self, weak request] status, data in
        if let request { self?.finish(request, status, data) }
      }
      request.nfc = reader
      reader.start()
    #endif
    case "client.bluetooth.scan":
      if !request.authorizing && CBCentralManager.authorization != .allowedAlways { self.finish(request, "denied"); return }
      request.bluetooth = CBCentralManager(delegate: self, queue: .main,
        options: [CBCentralManagerOptionShowPowerAlertKey: false])
    case "client.location.approximate":
      let manager = CLLocationManager()
      request.location = manager
      manager.delegate = self
      manager.desiredAccuracy = kCLLocationAccuracyKilometer
      self.locate(manager, request)
    case Self.notificationOperation:
      let labels = args["notification"] as? [String]
      guard request.authorizing || labels.map({ values in
        values.count == 2 && values.allSatisfy { !$0.isEmpty && $0.utf8.count <= 512 }
      }) == true else {
        finish(request, "failed")
        return
      }
      request.notificationStarted = !request.authorizing
      notificationAction(request.authorizing, request.passive, labels) { [weak self, weak request] status in
        if let request { self?.finish(request, status) }
      }
    case "client.haptics.pulse":
      if request.authorizing { self.finish(request, "authorized"); return }
      DevicePlatform.pulse()
      self.finish(request, "ok")
    default:
      self.finish(request, "unavailable")
    }
  }

  @objc private func focusRestored() {
    if let request = current, request.waitingForFocus { finish(request, "authorized") }
  }

  @objc private func resignedActive() {
    if current?.authorizing == false { cancelForeground() }
  }

  @objc func cancelForeground() {
    if let request = current, !request.passive { finish(request, "cancelled") }
  }

  func close() {
    notifications.removeObserver(self)
    channel.setMethodCallHandler(nil)
    cancel()
  }

  func cancel() { if let request = current { finish(request, "cancelled") } }

  private func finish(_ request: Request, _ status: String, _ data: [String: Any] = [:]) {
    guard current === request else { return }
    let expired = ProcessInfo.processInfo.systemUptime >= request.deadline
    if status == "authorized" && !expired && !request.passive && !DevicePlatform.foreground {
      request.waitingForFocus = true
      return
    }
    current = nil
    request.expiry?.invalidate()
    request.scanEnd?.invalidate()
    if request.bluetooth?.isScanning == true { request.bluetooth?.stopScan() }
    request.bluetooth?.delegate = nil
    #if os(iOS) && !targetEnvironment(simulator)
    request.nfc?.stop()
    #endif
    request.capture?.stop()
    request.location?.stopUpdatingLocation()
    request.location?.delegate = nil
    var outcome = status == "authorized" && expired ? "timeout" : status
    if outcome == "ok" || outcome == "authorized" {
      if expired { outcome = "timeout" }
      else if !request.passive && !DevicePlatform.foreground { outcome = "cancelled" }
      else if let type = request.mediaType, AVCaptureDevice.authorizationStatus(for: type) != .authorized { outcome = "denied" }
      else if request.bluetooth != nil && CBCentralManager.authorization != .allowedAlways { outcome = "denied" }
      else if let manager = request.location, !DevicePlatform.locationAllowed(manager) { outcome = "denied" }
    }
    if (status == "ok" && outcome != "ok" && request.wroteClipboard) ||
        (request.notificationStarted && ["cancelled", "timeout"].contains(outcome)) {
      outcome = "unknown"
    }
    var result: [String: Any] = outcome == "ok" ? data : [:]
    result["status"] = outcome
    request.reply(result)
  }

  func centralManagerDidUpdateState(_ central: CBCentralManager) {
    guard let request = current, request.bluetooth === central else { return }
    switch central.state {
    case .poweredOn:
      if request.authorizing { finish(request, "authorized"); return }
      guard DevicePlatform.foreground else { finish(request, "cancelled"); return }
      guard request.scanEnd == nil else { return }
      central.scanForPeripherals(withServices: nil)
      request.scanEnd = Timer.scheduledTimer(withTimeInterval: 4, repeats: false) {
        [weak self, weak request] _ in
        if let request { self?.finish(request, "ok", ["nearby": false]) }
      }
    case .unknown: break
    case .unauthorized: finish(request, "denied")
    default: finish(request, "unavailable")
    }
  }

  func centralManager(_ central: CBCentralManager, didDiscover peripheral: CBPeripheral,
                      advertisementData: [String: Any], rssi RSSI: NSNumber) {
    if let request = current, request.bluetooth === central { finish(request, "ok", ["nearby": true]) }
  }

  private func locate(_ manager: CLLocationManager, _ request: Request) {
    if manager.authorizationStatus == .notDetermined && request.authorizing {
      manager.requestWhenInUseAuthorization()
    } else if DevicePlatform.locationAllowed(manager) {
      if request.authorizing { finish(request, "authorized") }
      else if DevicePlatform.foreground { manager.startUpdatingLocation() }
      else { finish(request, "cancelled") }
    } else {
      finish(request, "denied")
    }
  }

  func locationManagerDidChangeAuthorization(_ manager: CLLocationManager) {
    if let request = current, request.location === manager { locate(manager, request) }
  }

  func locationManager(_ manager: CLLocationManager, didUpdateLocations locations: [CLLocation]) {
    guard let request = current, request.location === manager, let location = locations.last,
          location.horizontalAccuracy >= 0, CLLocationCoordinate2DIsValid(location.coordinate),
          (-60...0).contains(location.timestamp.timeIntervalSinceNow) else { return }
    finish(request, "ok", ["latitudeTenths": Int((location.coordinate.latitude * 10).rounded()),
                           "longitudeTenths": Int((location.coordinate.longitude * 10).rounded())])
  }

  func locationManager(_ manager: CLLocationManager, didFailWithError error: Error) {
    guard let request = current, request.location === manager else { return }
    let code = (error as? CLError)?.code
    if code != .locationUnknown { finish(request, code == .denied ? "denied" : "failed") }
  }
}
