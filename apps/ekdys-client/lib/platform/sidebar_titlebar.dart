import 'dart:async';

import 'package:flutter/services.dart';

enum SidebarAction { enter, exit, toggle }

typedef _Button = ({String label, bool hidden, bool enabled});

/// Only the main window owns the title bar. Host support is confirmed by
/// the first update, and the Flutter toolbar remains available on failure.
final class SidebarTitlebar {
  SidebarTitlebar(this.onAction, this.onAvailability);

  static const _channel = MethodChannel('app.ekdys/sidebar');
  static SidebarTitlebar? _owner;
  final void Function(SidebarAction action) onAction;
  final void Function(bool available) onAvailability;
  _Button? _requested;
  bool? _available;
  bool _sending = false;
  bool _closed = false;

  void update({
    required bool wide,
    required String label,
    required bool hidden,
    required bool enabled,
  }) {
    if (_closed || _available == false) return;
    final next = wide ? (label: label, hidden: hidden, enabled: enabled) : null;
    if (_requested == next) return;
    if (_owner != this) {
      _owner?._closed = true;
      _owner = this;
      _channel.setMethodCallHandler(_handle);
    }
    _requested = next;
    if (!_sending) unawaited(_send());
  }

  Future<void> _handle(MethodCall call) async {
    if (_owner != this || _requested == null) return;
    // The host can lose its button while a drag or dialog disables input.
    if (call.method == 'unavailable') {
      _fallback();
      return;
    }
    if (_requested?.enabled != true) return;
    switch (call.method) {
      case 'toggle':
        onAction(SidebarAction.toggle);
      case 'enter':
        onAction(SidebarAction.enter);
      case 'exit':
        onAction(SidebarAction.exit);
      default:
        throw MissingPluginException();
    }
  }

  Future<void> _send() async {
    _sending = true;
    try {
      while (_owner == this) {
        final button = _requested;
        try {
          await _channel.invokeMethod<void>(
            'update',
            button == null
                ? null
                : {
                    'label': button.label,
                    'hidden': button.hidden,
                    'enabled': button.enabled,
                  },
          );
        } on MissingPluginException {
          _fallback();
          return;
        } on PlatformException {
          _fallback();
          return;
        }
        if (_owner != this) return;
        if (_available != true && _requested != null) {
          _available = true;
          onAvailability(true);
        }
        if (button == _requested) return;
      }
    } finally {
      _sending = false;
    }
  }

  void _fallback() {
    if (_owner != this) return;
    _release(clearButton: _available == true);
    _available = false;
    onAvailability(false);
  }

  void dispose() => _release(clearButton: true);

  void _release({required bool clearButton}) {
    _closed = true;
    if (_owner != this) return;
    _owner = null;
    _channel.setMethodCallHandler(null);
    if (_requested != null && clearButton) {
      _channel.invokeMethod<void>('update').ignore();
    }
    _requested = null;
  }
}
