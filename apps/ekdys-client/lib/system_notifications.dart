import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';

enum ClientNotification { announcement, registration, avatarReview }

/// System delivery for client-owned events. Plugins use the device bridge.
final class SystemNotifications {
  static const _channel = MethodChannel('app.ekdys/client');
  static bool get supported => Platform.isMacOS || Platform.isAndroid;

  bool _requested = false;
  Future<bool>? _permissionRequest;

  void requestAtStartup() {
    if (Platform.isMacOS && !_requested) unawaited(requestPermission());
  }

  Future<bool> requestPermission() async {
    if (!supported) return false;
    if (_permissionRequest case final pending?) return pending;
    if (_requested) return _permission(false);
    _requested = true;
    final pending = _permission(true);
    _permissionRequest = pending;
    try {
      return await pending;
    } finally {
      _permissionRequest = null;
    }
  }

  Future<bool> _permission(bool request) async =>
      await _invoke<bool>('notificationPermission', request) == true;

  Future<bool> canPost(ClientNotification kind) async =>
      supported &&
      await _invoke<bool>('canPostClientNotification', kind.name) == true;

  Future<bool> show(ClientNotification kind, String title, String text) async =>
      supported &&
      await _invoke<bool>('showClientNotification', [kind.name, title, text]) ==
          true;

  Future<void> clear(ClientNotification kind) async {
    if (supported) await _invoke<void>('clearClientNotification', kind.name);
  }

  Future<bool> wasTrayAnnouncementNotified(String offer) async =>
      Platform.isMacOS &&
      await _invoke<bool>('wasTrayAnnouncementNotified', offer) == true;

  Future<T?> _invoke<T>(String method, Object arguments) async {
    try {
      return await _channel.invokeMethod<T>(method, arguments);
    } on PlatformException {
      return null;
    } on MissingPluginException {
      return null;
    }
  }
}
