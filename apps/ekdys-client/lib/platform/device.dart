import 'dart:async';

import 'package:flutter/services.dart';

/// Handles the native device channel. The bridge owns authorization, request
/// deadlines and the distinction between failed and unconfirmed operations.
abstract final class DevicePlatform {
  static const _channel = MethodChannel('app.ekdys/device');
  static const _controlTimeout = Duration(seconds: 2);

  static Future<bool> available(String capability) async {
    try {
      return await _channel
              .invokeMethod<bool>('available', capability)
              .timeout(_controlTimeout, onTimeout: () => false) ==
          true;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }

  static Future<Map<String, dynamic>?> request(
    String request,
    String capability,
    int timeoutMs, {
    required bool authorize,
    required bool passive,
    String? text,
    List<String>? notification,
  }) => _channel.invokeMapMethod<String, dynamic>(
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
