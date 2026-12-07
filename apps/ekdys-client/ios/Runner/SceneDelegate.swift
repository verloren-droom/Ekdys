import Flutter
import UIKit

class SceneDelegate: FlutterSceneDelegate {
  private var active = false
  private var privacyCover: UIView?
  private var playedLaunchAnimation = false

  override func scene(
    _ scene: UIScene,
    willConnectTo session: UISceneSession,
    options connectionOptions: UIScene.ConnectionOptions
  ) {
    super.scene(scene, willConnectTo: session, options: connectionOptions)
    if #available(iOS 17.0, *) {
      window?.registerForTraitChanges([UITraitSceneCaptureState.self]) {
        [weak self] (_: UIWindow, _: UITraitCollection) in
        self?.refreshPrivacyCover()
      }
    } else {
      NotificationCenter.default.addObserver(
        self, selector: #selector(captureChanged(_:)),
        name: UIScreen.capturedDidChangeNotification, object: nil)
    }
    refreshPrivacyCover()
  }

  override func sceneDidBecomeActive(_ scene: UIScene) {
    super.sceneDidBecomeActive(scene)
    active = true
    animateLaunchLogo()
    refreshPrivacyCover()
  }

  private func animateLaunchLogo() {
    guard !playedLaunchAnimation else { return }
    playedLaunchAnimation = true
    // Flutter removes the same storyboard view when its first frame is ready.
    guard !UIAccessibility.isReduceMotionEnabled,
          let controller = window?.rootViewController as? FlutterViewController,
          !controller.isDisplayingFlutterUI,
          let splash = controller.splashScreenView,
          let mark = splash.viewWithTag(13),
          let backStone = mark.viewWithTag(10) else { return }

    let duration: CFTimeInterval = 0.62
    animateLaunchCrack(in: mark, logoFrame: backStone.frame, duration: duration)
    animateLaunchImpact(in: mark, logoFrame: backStone.frame, duration: duration)

    // Tags match LaunchScreen.storyboard. Pivots and travel use the logo's 128 × 128 viewport.
    let parts: [(tag: Int, pivot: CGPoint, travel: CGVector, degrees: CGFloat)] = [
      (10, CGPoint(x: 30, y: 67), CGVector(dx: -9, dy: -5), -22),
      (11, CGPoint(x: 56, y: 66), CGVector(dx: 6, dy: -10), 20),
      (12, CGPoint(x: 85, y: 77), CGVector(dx: -5, dy: -1), 23),
    ]
    let identity = NSValue(caTransform3D: CATransform3DIdentity)
    for part in parts {
      guard let layerView = mark.viewWithTag(part.tag) else { continue }
      let scale = layerView.bounds.width / 128
      let x = (part.pivot.x - 64) * scale
      let y = (part.pivot.y - 64) * scale
      let open = CGAffineTransform(
        translationX: x + part.travel.dx * scale,
        y: y + part.travel.dy * scale
      )
        .rotated(by: part.degrees * .pi / 180)
        .translatedBy(x: -x, y: -y)
      let opened = NSValue(caTransform3D: CATransform3DMakeAffineTransform(open))
      let animation = CAKeyframeAnimation(keyPath: "transform")
      animation.values = [identity, identity, opened, opened, identity]
      animation.keyTimes = [0, 0.21, 0.42, 0.55, 1]
      animation.timingFunctions = [
        CAMediaTimingFunction(name: .linear),
        CAMediaTimingFunction(controlPoints: 0.215, 0.61, 0.355, 1),
        CAMediaTimingFunction(name: .linear),
        CAMediaTimingFunction(controlPoints: 0.4, 0, 0.2, 1),
      ]
      animation.duration = duration
      layerView.layer.add(animation, forKey: "launchLogo")
    }
  }

  private func animateLaunchImpact(in mark: UIView, logoFrame: CGRect, duration: CFTimeInterval) {
    let rebound = CAKeyframeAnimation(keyPath: "transform.scale")
    rebound.values = [1, 0.94, 1.075, 0.99, 1]
    rebound.keyTimes = [0, 0.21, 0.43, 0.78, 1]
    rebound.timingFunctions = [
      CAMediaTimingFunction(name: .easeIn),
      CAMediaTimingFunction(name: .easeOut),
      CAMediaTimingFunction(name: .easeInEaseOut),
      CAMediaTimingFunction(name: .easeOut),
    ]
    rebound.duration = duration
    mark.layer.add(rebound, forKey: "launchRebound")

    let scale = logoFrame.width / 128
    let center = CGPoint(x: logoFrame.midX, y: logoFrame.midY)
    let radius = sqrt(5000.0) * scale
    let arcs = CGMutablePath()
    for angle in [-3 * CGFloat.pi / 4, CGFloat.pi / 4] {
      arcs.move(to: CGPoint(x: center.x + radius * cos(angle), y: center.y + radius * sin(angle)))
      arcs.addArc(center: center, radius: radius, startAngle: angle, endAngle: angle + .pi / 2, clockwise: false)
    }
    let ring = CAShapeLayer()
    ring.frame = mark.bounds
    ring.path = arcs
    ring.lineWidth = 2.6 * scale
    ring.lineCap = .round
    ring.fillColor = nil
    ring.strokeColor = UIColor(red: 0.208, green: 0.612, blue: 0.529, alpha: 1).cgColor
    ring.opacity = 0
    mark.layer.addSublayer(ring)

    let expand = CAKeyframeAnimation(keyPath: "transform.scale")
    expand.values = [0.67, 0.67, 1, 1]
    expand.keyTimes = [0, 0.25, 0.74, 1]
    let fade = CAKeyframeAnimation(keyPath: "opacity")
    fade.values = [0, 0, 0.9, 0, 0]
    fade.keyTimes = [0, 0.25, 0.43, 0.74, 1]
    for animation in [expand, fade] {
      animation.duration = duration
      ring.add(animation, forKey: animation.keyPath)
    }
  }

  private func animateLaunchCrack(in badge: UIView, logoFrame: CGRect, duration: CFTimeInterval) {
    let crack = CGMutablePath()
    crack.move(to: CGPoint(x: 35, y: 70))
    crack.addLine(to: CGPoint(x: 53, y: 52))
    crack.addQuadCurve(to: CGPoint(x: 53.5, y: 48.5), control: CGPoint(x: 54.5, y: 50.5))
    crack.addLine(to: CGPoint(x: 51.8, y: 42))
    crack.addQuadCurve(to: CGPoint(x: 53.8, y: 36.3), control: CGPoint(x: 51, y: 39))
    crack.addLine(to: CGPoint(x: 63, y: 27))
    crack.addQuadCurve(to: CGPoint(x: 63.8, y: 23.3), control: CGPoint(x: 64.5, y: 25.6))
    crack.addLine(to: CGPoint(x: 62, y: 16.8))

    let scale = logoFrame.width / 128
    let stroke = CAShapeLayer()
    stroke.frame = logoFrame
    let path = CGMutablePath()
    path.addPath(crack, transform: CGAffineTransform(scaleX: scale, y: scale))
    stroke.path = path
    stroke.lineWidth = 2.8 * scale
    stroke.lineCap = .round
    stroke.fillColor = nil
    stroke.strokeColor = UIColor(red: 0.216, green: 0.580, blue: 0.478, alpha: 1).cgColor
    stroke.opacity = 0
    badge.layer.addSublayer(stroke)

    let trace = CAKeyframeAnimation(keyPath: "strokeEnd")
    trace.values = [0, 1, 1]
    trace.keyTimes = [0, 0.24, 1]
    let fade = CAKeyframeAnimation(keyPath: "opacity")
    fade.values = [0, 1, 1, 0, 0]
    fade.keyTimes = [0, 0.07, 0.24, 0.46, 1]
    for animation in [trace, fade] {
      animation.duration = duration
      stroke.add(animation, forKey: animation.keyPath)
    }
  }

  override func sceneWillResignActive(_ scene: UIScene) {
    active = false
    refreshPrivacyCover()
    super.sceneWillResignActive(scene)
  }

  @objc private func captureChanged(_ notification: Notification) {
    refreshPrivacyCover()
  }

  func refreshPrivacyCover() {
    guard let window else { return }
    let enabled = (UIApplication.shared.delegate as? AppDelegate)?.screenPrivacyEnabled == true
    let captured: Bool
    if #available(iOS 17.0, *) {
      captured = window.traitCollection.sceneCaptureState == .active
    } else {
      captured = window.windowScene?.screen.isCaptured == true
    }

    guard enabled && (!active || captured) else {
      privacyCover?.removeFromSuperview()
      privacyCover = nil
      return
    }
    if let privacyCover {
      window.bringSubviewToFront(privacyCover)
      return
    }
    window.endEditing(true)
    let cover = UIView(frame: window.bounds)
    cover.autoresizingMask = [.flexibleWidth, .flexibleHeight]
    cover.backgroundColor = .black
    cover.accessibilityViewIsModal = true
    window.addSubview(cover)
    privacyCover = cover
  }
}
