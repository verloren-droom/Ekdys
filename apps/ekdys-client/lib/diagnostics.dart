import 'package:flutter/foundation.dart';

/// Report the original Dart stack with a stable code. Platform exceptions can
/// contain local paths, account data or raw payloads and must stay private.
void reportFailure(String code, StackTrace stack) {
  FlutterError.reportError(
    FlutterErrorDetails(exception: StateError(code), stack: stack),
  );
}
