import 'dart:async';

import 'package:flutter/services.dart';

const notificationOperation = 'client.notification.show';

bool mayCommitDeviceOperation(String capability) =>
    capability == 'client.clipboard.write' ||
    capability == notificationOperation;

const deviceOperations = {
  'client.clipboard.read',
  'client.clipboard.write',
  'client.camera.capture',
  'client.microphone.record',
  'client.bluetooth.scan',
  'client.nfc.read',
  'client.haptics.pulse',
  'client.location.approximate',
  notificationOperation,
};

class DeviceAccess {
  static const _channel = MethodChannel('app.ekdys/device');

  Future<bool> available(String capability) async {
    try {
      return await _channel
              .invokeMethod<bool>('available', capability)
              .timeout(const Duration(seconds: 2), onTimeout: () => false) ==
          true;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }

  Future<Map<String, dynamic>> perform(
    String request,
    String capability,
    int timeoutMs, {
    bool authorize = false,
    bool passive = false,
    String? text,
    List<String>? notification,
  }) async {
    try {
      final result = await _channel
          .invokeMapMethod<String, dynamic>(
            authorize ? 'authorize' : 'perform',
            {
              'request': request,
              'capability': capability,
              'timeoutMs': timeoutMs,
              if (passive) 'passive': true,
              'text': ?text,
              'notification': ?notification,
            },
          )
          .timeout(
            Duration(milliseconds: timeoutMs),
            onTimeout: () async {
              await cancel(request);
              return {
                'status': !authorize && mayCommitDeviceOperation(capability)
                    ? 'unknown'
                    : 'timeout',
              };
            },
          );
      return result ?? {'status': 'failed'};
    } on MissingPluginException {
      return {'status': 'unavailable'};
    } on PlatformException {
      return {
        'status': !authorize && mayCommitDeviceOperation(capability)
            ? 'unknown'
            : 'failed',
      };
    }
  }

  Future<bool> cancel(String request) async {
    try {
      await _channel
          .invokeMethod<void>('cancel', request)
          .timeout(const Duration(seconds: 2));
    } on PlatformException {
      return false;
    } on TimeoutException {
      return false;
    } on MissingPluginException {
      // No native request could have started on this platform.
    }
    return true;
  }
}
