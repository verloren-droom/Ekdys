import Flutter
import UIKit

class SceneDelegate: FlutterSceneDelegate {
  private var active = false
  private var privacyCover: UIView?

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
    refreshPrivacyCover()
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
