import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

/// All windows share the native subscription and its current value. The last
/// subscriber releases it so a later engine lifecycle asks for a fresh reading.
final class KeyboardPresence extends ValueNotifier<bool> {
  KeyboardPresence() : super(_connected) {
    _clients++;
    final events = _events ??= const EventChannel('app.ekdys/keyboard')
        .receiveBroadcastStream();
    _subscription = events.listen(
      (event) => _update(event == true),
      onError: (Object _) => _update(false),
      onDone: () => _update(false),
    );
  }

  static Stream<dynamic>? _events;
  static bool _connected = false;
  static int _clients = 0;
  late final StreamSubscription<dynamic> _subscription;

  void _update(bool connected) {
    _connected = connected;
    value = connected;
  }

  @override
  void dispose() {
    unawaited(_subscription.cancel());
    if (--_clients == 0) {
      _events = null;
      _connected = false;
    }
    super.dispose();
  }
}
