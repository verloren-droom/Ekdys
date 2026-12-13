import 'dart:io';

import 'package:flutter/services.dart';

enum AccountCapability {
  ordinarySignIn,
  accountEmail,
  signIn,
  keepSessionWhenHidden,
  traySync,
  keychainUpgrade,
}

/// Resolves the installed native adapter once at application startup.
abstract final class AccountPlatform {
  static const channel = MethodChannel('app.ekdys/account');
  static String get devicePlatform => Platform.operatingSystem;

  static Future<Set<AccountCapability>> capabilities() async {
    try {
      final values = await channel.invokeListMethod<String>('capabilities');
      if (values == null ||
          !values.any(
            (value) =>
                value == AccountCapability.signIn.name ||
                value == AccountCapability.ordinarySignIn.name,
          )) {
        return const {};
      }
      return Set.unmodifiable(
        AccountCapability.values.where((value) => values.contains(value.name)),
      );
    } on MissingPluginException {
      return const {};
    } on PlatformException {
      return const {};
    } on TypeError {
      return const {};
    }
  }
}
