import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';

import '../account/account_capability.dart';
import '../bounded_json.dart';
import 'host_channel.dart';

/// Resolves the installed native adapter once at application startup.
abstract final class AccountPlatform {
  static const channel = MethodChannel('app.ekdys/account');
  static String get devicePlatform => Platform.operatingSystem;

  static Future<Set<AccountCapability>> capabilities() async {
    final values = await channel.probe<List>('capabilities');
    if (values == null ||
        values.any((value) => value is! String) ||
        !values.contains(AccountCapability.ordinarySignIn.name)) {
      return const {};
    }
    return Set.unmodifiable(
      AccountCapability.values.where((value) => values.contains(value.name)),
    );
  }
}

/// Desktop Rust adapters return public JSON and a separate binary avatar.
/// Keep the account model independent of the runner's representation.
final class AccountChannel {
  AccountChannel(
    this.capabilities,
    this.owner, {
    required this.onSubmitted,
    required this.onEnded,
    required this.onStorageIssue,
    required this.retire,
  }) {
    final previous = _callbacks.bind(this, _handle);
    if (previous != null && previous.retire()) cancel().ignore();
  }

  static final _callbacks = HostCallbacks<AccountChannel>(
    AccountPlatform.channel,
  );
  static Future<void>? _cancelling;
  final Set<AccountCapability> capabilities;
  final int? Function() owner;
  final Future<void> Function(int, String) onSubmitted;
  final void Function(int) onEnded;
  final void Function(int, SessionStorageIssue) onStorageIssue;
  final bool Function() retire;

  Future<void> _handle(MethodCall call) async {
    switch (call) {
      case MethodCall(
            method: 'accountSubmitted',
            arguments: {'attempt': final int attempt, 'id': final String id},
          )
          when (call.arguments as Map).length == 2:
        await onSubmitted(attempt, id);
      case MethodCall(method: 'ended', arguments: final int attempt):
        onEnded(attempt);
      case MethodCall(
        method: 'sessionStorageUnavailable',
        arguments: final int attempt,
      ):
        onStorageIssue(attempt, SessionStorageIssue.unavailable);
      case MethodCall(
        method: 'sessionSigningRequired',
        arguments: final int attempt,
      ):
        onStorageIssue(attempt, SessionStorageIssue.signingRequired);
      default:
        throw MissingPluginException();
    }
  }

  // Cancellation is global to the native session. A replacement waits for its
  // acknowledgement before starting another sign-in on the same channel.
  Future<void>? get cancelling => _cancelling;

  Future<void> cancel() {
    if (!_callbacks.owns(this)) return Future.value();
    return _cancelling ??= _cancel();
  }

  static Future<void> _cancel() async {
    try {
      await AccountPlatform.channel.invokeMethod<void>('cancel');
    } on MissingPluginException {
      // A missing native owner cannot keep an authenticated session.
    } finally {
      _cancelling = null;
    }
  }

  void dispose() {
    if (!_callbacks.owns(this)) return;
    if (retire()) cancel().ignore();
    _callbacks.release(this);
  }

  Future<bool> canSetUpSession() async =>
      _callbacks.owns(this) &&
      await AccountPlatform.channel.probe<bool>('canSetUpSession') == true &&
      _callbacks.owns(this);

  Future<bool> verifySavedSession(int attempt) async =>
      _callbacks.owns(this) &&
      owner() == attempt &&
      await AccountPlatform.channel.invokeMethod<bool>(
            'verifySavedSession',
            attempt,
          ) ==
          true &&
      _callbacks.owns(this) &&
      owner() == attempt;

  Future<T?> invokeMethod<T>(String method, [Object? argument]) async {
    if (!_callbacks.owns(this)) {
      throw PlatformException(code: 'account_connection_failed');
    }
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
