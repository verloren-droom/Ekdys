import 'package:flutter/services.dart';

/// Public server profiles backed by the installed in-process adapter.
abstract final class ServerProfilePlatform {
  static const _channel = MethodChannel('app.ekdys/server-profile');

  static Future<bool> available() async {
    try {
      return await _channel.invokeMethod<bool>('available') ?? false;
    } on MissingPluginException {
      return false;
    } on PlatformException {
      return false;
    }
  }

  static Future<String?> inspect(
    Uint8List profile,
    String? expectedOrigin,
    bool discoverServices,
  ) => _channel.invokeMethod<String>('inspect', {
    'profile': profile,
    'expectedOrigin': ?expectedOrigin,
    'discoverServices': discoverServices,
  });

  static Future<void> cancel() async {
    try {
      await _channel.invokeMethod<void>('cancel');
    } on MissingPluginException {
      // An engine that has already closed cannot return a profile.
    } on PlatformException {
      // The bridge still discards the result and waits for the request to end.
    }
  }
}
