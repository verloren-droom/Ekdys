import 'package:flutter/services.dart';

enum ScreenPrivacyCoverage { window, scene }

/// Tracks the last setting acknowledged by the native window owner.
final class ScreenPrivacy {
  ScreenPrivacy._(this.coverage);

  static const _channel = MethodChannel('app.ekdys/client');
  final ScreenPrivacyCoverage coverage;
  bool? _active;
  bool? get active => _active;

  static Future<ScreenPrivacy?> restore(bool enabled) async {
    final Object? mode;
    try {
      mode = await _channel.invokeMethod<Object>('screenPrivacyCoverage');
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
    final coverage = switch (mode) {
      'window' => ScreenPrivacyCoverage.window,
      'scene' => ScreenPrivacyCoverage.scene,
      _ => null,
    };
    if (coverage == null) return null;
    final privacy = ScreenPrivacy._(coverage);
    try {
      await privacy.apply(enabled);
    } on MissingPluginException {
      // A saved preference can be retried from settings.
    } on PlatformException {
      // The client can start while the actual setting is unknown.
    }
    return privacy;
  }

  Future<void> apply(bool enabled) async {
    await _channel.invokeMethod<void>('setScreenPrivacy', enabled);
    _active = enabled;
  }
}
