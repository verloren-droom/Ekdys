import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import 'host_channel.dart';

/// Owns the native tray from the first menu until replacement or shutdown.
final class DesktopPlatform {
  DesktopPlatform({
    required this.onAction,
    this.prepareForTray,
    this.suspensionCancelled,
    this.onRestoreAction,
    this.onHidden,
    this.onAvailabilityChanged,
  });

  static const _channel = MethodChannel('app.ekdys/desktop');
  static final _callbacks = HostCallbacks<DesktopPlatform>(_channel);
  final Future<void> Function(String) onAction;
  final Future<Object> Function()? prepareForTray;
  final VoidCallback? suspensionCancelled;
  final Future<void> Function(String, (String, String)?)? onRestoreAction;
  final VoidCallback? onHidden;
  final VoidCallback? onAvailabilityChanged;
  bool _bound = false;
  bool _available = false;
  int _connectionRevision = 0;
  Future<void>? _configuration;
  Map<String, Object?>? _pendingMenu;
  Future<void>? _closing;

  TargetPlatform get platform => defaultTargetPlatform;
  bool get current => _closing == null && _callbacks.owns(this);
  bool get available => current && _available;

  void _setAvailable(bool next) {
    if (!current || next == _available) return;
    _available = next;
    onAvailabilityChanged?.call();
  }

  void configure(Map<String, Object?> menu) {
    if (_closing != null) return;
    if (!_bound) {
      _bound = true;
      _callbacks.bind(this, _handle);
    }
    if (!current) return;
    _pendingMenu = menu;
    _configuration ??= _configure();
  }

  Future<void> _configure() async {
    try {
      while (current && _pendingMenu != null) {
        final menu = _pendingMenu;
        _pendingMenu = null;
        final revision = _connectionRevision;
        final result = await _channel.probe<bool>('configure', menu);
        // A panel can disconnect while the last menu reply is in flight.
        if (revision == _connectionRevision) _setAvailable(result == true);
      }
    } finally {
      _configuration = null;
    }
  }

  Future<Object?> _handle(MethodCall call) async {
    if (!current) return null;
    switch (call) {
      case MethodCall(
        method: 'trayAvailabilityChanged',
        arguments: final bool connected,
      ):
        ++_connectionRevision;
        _setAvailable(connected);
        return null;
      case MethodCall(method: 'action', arguments: final String action):
        await onAction(action);
        return null;
      case MethodCall(method: 'prepareForTray', arguments: null):
        final result = await prepareForTray?.call();
        return current ? result ?? false : false;
      case MethodCall(method: 'traySuspensionCancelled', arguments: null):
        suspensionCancelled?.call();
        return null;
      case MethodCall(method: 'trayWindowHidden', arguments: null):
        onHidden?.call();
        return null;
      case MethodCall(
        method: 'restoreAction',
        arguments: [final String action, final owner],
      ):
        if (const {
          'plugins',
          'settings',
          'signIn',
          'signOut',
          'switchAccount',
        }.contains(action)) {
          final account = switch (owner) {
            [final String user, final String digest] => (user, digest),
            _ => null,
          };
          await onRestoreAction?.call(action, account);
        }
        return null;
    }
    throw MissingPluginException();
  }

  Future<bool> show() async {
    final revision = _connectionRevision;
    await _channel.invokeMethod<void>('show');
    return available && revision == _connectionRevision;
  }

  Future<void> quit() => _channel.invokeMethod<void>('quit');

  Future<void> close() => _closing ??= _close();

  Future<void> suspendHidden() async {
    if (!available) return;
    try {
      await _channel.invokeMethod<void>('suspendHidden');
    } on PlatformException {
      // The window can reopen before the native handoff starts.
    } on MissingPluginException {
      // The native tray can be disposed during exit.
    }
  }

  Future<void> _close() async {
    _pendingMenu = null;
    await _configuration;
    if (!_callbacks.release(this)) return;
    try {
      await _channel.invokeMethod<void>('dispose');
    } on MissingPluginException {
      // Widget tests and platforms without a tray have no native owner.
    } on PlatformException {
      // Native window teardown also removes the tray synchronously.
    }
    _available = false;
  }
}
