import 'dart:io';

import 'package:flutter/services.dart';

abstract final class ScreenPrivacy {
  static bool get supported =>
      Platform.isMacOS ||
      Platform.isAndroid ||
      Platform.isWindows ||
      Platform.isIOS;

  static Future<void> apply(bool enabled) =>
      const MethodChannel('app.ekdys/client')
          .invokeMethod<void>('setScreenPrivacy', enabled);
}
