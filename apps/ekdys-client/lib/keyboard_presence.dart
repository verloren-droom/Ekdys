import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// One app-owned snapshot of mobile hardware keyboard presence, with no polling.
class KeyboardPresence extends ValueNotifier<bool> {
  KeyboardPresence() : super(!_mobile) {
    if (_mobile) {
      _subscription = const EventChannel('app.ekdys/keyboard')
          .receiveBroadcastStream()
          .listen(
            (event) => _update(event == true),
            onError: (Object _) => _update(false),
            onDone: () => _update(false),
          );
    }
  }

  static bool get _mobile =>
      defaultTargetPlatform == TargetPlatform.android ||
      defaultTargetPlatform == TargetPlatform.iOS;
  StreamSubscription<dynamic>? _subscription;
  bool _disposed = false;

  void _update(bool connected) {
    if (!_disposed) value = connected;
  }

  @override
  void dispose() {
    _disposed = true;
    unawaited(_subscription?.cancel());
    super.dispose();
  }
}
