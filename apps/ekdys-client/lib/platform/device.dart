import 'dart:async';

import 'package:flutter/services.dart';

import 'host_channel.dart';

/// Handles the native device channel. The bridge owns authorization, request
/// deadlines and the distinction between failed and unconfirmed operations.
abstract final class DevicePlatform {
  static const _channel = MethodChannel('app.ekdys/device');
  static const _controlTimeout = Duration(seconds: 2);

  static Future<bool> available(String capability) async =>
      await _channel
          .probe<bool>('available', capability)
          .timeout(_controlTimeout, onTimeout: () => null) ==
      true;

  /// A null reply means there was no verifiable acknowledgement. Only the
  /// caller knows whether the operation could already have taken effect.
  static Future<Map<String, dynamic>?> request(
    String request,
    String capability,
    int timeoutMs, {
    required bool authorize,
    required bool passive,
    String? text,
    List<String>? notification,
  }) async {
    try {
      final result = await _channel.invokeMethod<Object>(
        authorize ? 'authorize' : 'perform',
        {
          'request': request,
          'capability': capability,
          'timeoutMs': timeoutMs,
          if (passive) 'passive': true,
          'text': ?text,
          'notification': ?notification,
        },
      );
      if (result is! Map || result.keys.any((key) => key is! String)) {
        return null;
      }
      return result.cast<String, dynamic>();
    } on MissingPluginException {
      return {'status': 'unavailable'};
    } on PlatformException {
      return null;
    }
  }

  static Future<bool> cancel(String request) async {
    try {
      await _channel
          .invokeMethod<void>('cancel', request)
          .timeout(_controlTimeout);
    } on PlatformException {
      return false;
    } on TimeoutException {
      return false;
    } on MissingPluginException {
      // A missing adapter cannot have started a native request.
    }
    return true;
  }
}
