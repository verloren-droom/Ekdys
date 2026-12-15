import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';

import '../bounded_json.dart';

enum AccountCapability {
  jsonPayloads,
  ordinarySignIn,
  accountEmail,
  administratorSignIn,
  accountWorkspace,
  keepSessionWhenHidden,
  traySync,
  sessionUpgrade,
}

/// Resolves the installed native adapter once at application startup.
abstract final class AccountPlatform {
  static const channel = MethodChannel('app.ekdys/account');
  static String get devicePlatform => Platform.operatingSystem;

  static Future<Set<AccountCapability>> capabilities() async {
    try {
      final values = await channel.invokeListMethod<String>('capabilities');
      if (values == null ||
          !values.contains(AccountCapability.ordinarySignIn.name)) {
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

/// Desktop Rust adapters return public JSON and a separate binary avatar.
/// Keep the account model independent of the runner's representation.
class AccountChannel {
  const AccountChannel(this.capabilities, this.owner);
  final Set<AccountCapability> capabilities;
  final int? Function() owner;

  // These keys are shared with installed preview builds.
  static const upgradeDeferredKey = 'account.macos-upgrade-deferred';
  static const upgradeCompleteKey = 'account.macos-upgrade-complete';

  Future<bool> canSetUpSession() async =>
      await AccountPlatform.channel.invokeMethod<bool>('canSetUpSession') ==
      true;

  Future<bool> verifySavedSession(int attempt) async =>
      await AccountPlatform.channel.invokeMethod<bool>(
        'verifySavedSession',
        attempt,
      ) ==
      true;

  void setMethodCallHandler(Future<void> Function(MethodCall)? handler) =>
      AccountPlatform.channel.setMethodCallHandler(handler);

  Future<T?> invokeMethod<T>(String method, [Object? argument]) async {
    const channel = AccountPlatform.channel;
    if (!capabilities.contains(AccountCapability.jsonPayloads)) {
      return channel.invokeMethod<T>(method, argument);
    }
    final route = argument is Map ? argument['management'] : null;
    final fields = switch (method) {
      'signIn' when route is Map => {
        for (final entry in (argument as Map).entries)
          if (entry.key != 'management') entry.key: entry.value,
        'managementProfile': route['profile'],
        'managementDigest': route['digest'],
        'managementSelectors': jsonEncode(route['selectors']),
      },
      'manageAdministrator' => {
        'attempt': owner(),
        'connectionSha256': (argument as Map)['connectionSha256'],
        'argument': jsonEncode(argument['action']),
      },
      'signOut' when argument is Map => {
        'attempt': owner(),
        'connectionSha256': argument['connectionSha256'],
      },
      'workspace' => {
        'attempt': (argument as Map)['attempt'],
        'argument': jsonEncode(argument['request']),
      },
      'announcement' => {'attempt': owner(), 'argument': jsonEncode(argument)},
      'setAvatar' => {'attempt': owner(), 'pixels': argument},
      'setNickname' ||
      'withdrawAvatar' => {'attempt': owner(), 'argument': argument},
      'profile' || 'signOut' || 'checkSession' => {'attempt': owner()},
      _ => argument,
    };
    final reply = await channel.invokeMethod<Object>(method, fields);
    if (reply == null || method == 'workspace') return reply as T?;
    if (method == 'changePassword' && reply == 'true') return true as T;
    if (method == 'announcement' && reply == 'null') return null;
    if (reply case [final String json, final Uint8List? pixels]
        when method == 'profile') {
      return (decodeBoundedObject(json, maxBytes: 4096)..['pixels'] = pixels)
          as T;
    }
    if (reply is String) {
      // A sign-in result wraps the status frame with the authenticated identity.
      final limit =
          method == 'signInAdministrator' ||
              method == 'resumeAdministrator' ||
              route != null
          ? 4352
          : 4096;
      return decodeBoundedObject(reply, maxBytes: limit) as T;
    }
    throw const FormatException('account_response_invalid');
  }
}
