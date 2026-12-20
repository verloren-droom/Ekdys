import 'package:flutter/services.dart';

enum LaunchAtLoginStatus {
  disabled,
  enabled,
  approvalRequired,
  conflict,
  unsupported,
  unavailable,
  notFound,
  temporaryLocation;

  bool get active => this == enabled || this == approvalRequired;
  bool get editable => active || this == disabled || this == notFound;
}

/// The host owns the login item. A failed write is followed by a read only.
final class LaunchAtLogin {
  const LaunchAtLogin();
  static const _channel = MethodChannel('app.ekdys/client');

  Future<LaunchAtLoginStatus?> _request(String method, [bool? enabled]) async {
    try {
      final value = await _channel.invokeMethod<Object>(method, enabled);
      return LaunchAtLoginStatus.values
          .where((s) => s.name == value)
          .firstOrNull;
    } on MissingPluginException {
      return LaunchAtLoginStatus.unsupported;
    } on PlatformException {
      return null;
    }
  }

  Future<LaunchAtLoginStatus> read() async =>
      await _request('getLaunchAtLogin') ?? LaunchAtLoginStatus.unavailable;

  Future<({LaunchAtLoginStatus status, bool failed})> setEnabled(
    bool enabled,
  ) async {
    final result = await _request('setLaunchAtLogin', enabled);
    final status = result ?? await read();
    final confirmed = enabled
        ? status.active
        : status == LaunchAtLoginStatus.disabled;
    return (status: status, failed: result == null || !confirmed);
  }
}
