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
  });

  static const _channel = MethodChannel('app.ekdys/desktop');
  static final _callbacks = HostCallbacks<DesktopPlatform>(_channel);
  final Future<void> Function(String) onAction;
  final Future<Object> Function()? prepareForTray;
  final VoidCallback? suspensionCancelled;
  final Future<void> Function(String, (String, String)?)? onRestoreAction;
  final VoidCallback? onHidden;
  bool _bound = false;
  bool _available = false;
  Future<void>? _configuration;
  Map<String, Object?>? _pendingMenu;
  Future<void>? _closing;

  TargetPlatform get platform => defaultTargetPlatform;
  bool get current => _closing == null && _callbacks.owns(this);
  bool get available => current && _available;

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
        try {
          _available =
              await _channel.invokeMethod<Object>('configure', menu) == true;
        } on MissingPluginException {
          _available = false;
        } on PlatformException {
          _available = false;
        }
      }
    } finally {
      _configuration = null;
    }
  }

  Future<Object?> _handle(MethodCall call) async {
    if (!current) return null;
    switch (call) {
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

  Future<void> show() => _channel.invokeMethod<void>('show');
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
