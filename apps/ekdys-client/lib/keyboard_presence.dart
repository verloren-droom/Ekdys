import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// The native input service reports the initial state and subsequent device changes.
class KeyboardPresence extends ValueNotifier<bool> {
  KeyboardPresence() : super(false) {
    _subscription = const EventChannel('app.ekdys/keyboard')
        .receiveBroadcastStream()
        .listen(
          (event) => _update(event == true),
          onError: (Object _) => _update(false),
          onDone: () => _update(false),
        );
  }

  late final StreamSubscription<dynamic> _subscription;
  bool _disposed = false;

  void _update(bool connected) {
    if (!_disposed) value = connected;
  }

  @override
  void dispose() {
    _disposed = true;
    unawaited(_subscription.cancel());
    super.dispose();
  }
}
