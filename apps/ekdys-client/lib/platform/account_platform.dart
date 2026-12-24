import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/services.dart';

import '../account/account_capability.dart';
import '../account/account_failure.dart';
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

/// Operations that return public account fields or an empty acknowledgement.
enum AccountOperation {
  signIn,
  signInAdministrator,
  resume,
  resumeAdministrator,
  manageAdministrator,
  signOut,
  checkSession,
  announcement,
  setAvatar,
  setNickname,
  withdrawAvatar,
  forgetLogin,
  forgetRecentLogin,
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
    } on PlatformException {
      throw _unavailable;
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
      await AccountPlatform.channel.probe<bool>(
            'verifySavedSession',
            attempt,
          ) ==
          true &&
      _callbacks.owns(this) &&
      owner() == attempt;

  static const _unavailable = AccountFailure(code: 'account_connection_failed');
  static const _invalid = FormatException('account_response_invalid');
  bool get _json => capabilities.contains(AccountCapability.jsonPayloads);

  Future<Object?> _call(String method, [Object? argument]) async {
    if (!_callbacks.owns(this)) throw _unavailable;
    try {
      return await AccountPlatform.channel.invokeMethod<Object>(
        method,
        argument,
      );
    } on MissingPluginException {
      if (method == 'forgetLogin') return null;
      throw _unavailable;
    } on PlatformException catch (error) {
      if (!_callbacks.owns(this)) return null;
      // Transport diagnostics, platform details and stack traces are private.
      // Rejections from the server travel in the validated business receipt.
      throw switch ((method, error.code)) {
        (
          _,
          'account_connection_failed' ||
              'account_security_required' ||
              'account_storage_failed',
        ) ||
        ('signIn', 'account_email_unknown') ||
        (
          'changePassword',
          'account_password_rejected' || 'account_password_change_unknown',
        ) ||
        (
          'manageAdministrator' || 'signOut',
          'account_management_unknown' || 'account_management_timeout',
        ) ||
        (
          'workspace',
          'account_workspace_unknown' ||
              'account_workspace_unavailable' ||
              'gui_permission_state_unavailable',
        ) ||
        (
          'setAvatar' || 'withdrawAvatar',
          'account_avatar_unknown' || 'account_profile_invalid',
        ) ||
        (
          'setNickname',
          'account_nickname_unknown',
        ) => AccountFailure(code: error.code),
        ('manageAdministrator' || 'changePassword', _) => _invalid,
        _ => _unavailable,
      };
    }
  }

  static Map<String, dynamic> _decode(String json, {int maxBytes = 4096}) {
    try {
      return decodeBoundedObject(json, maxBytes: maxBytes);
    } on FormatException {
      // JSON parser failures can include a copy of the original input.
      throw _invalid;
    }
  }

  Future<Map?> request(AccountOperation operation, [Object? argument]) async {
    final fields = _json ? _desktopFields(operation, argument) : argument;
    final reply = await _call(operation.name, fields);
    if (!_callbacks.owns(this) || reply == null) return null;
    if (!_json) {
      if (reply is! Map) throw _invalid;
      return reply;
    }
    if (reply is! String) throw _invalid;
    if (operation == AccountOperation.announcement && reply == 'null') {
      return null;
    }
    // The administrator sign-in receipt wraps the status and identity.
    final administrator =
        operation == AccountOperation.signInAdministrator ||
        operation == AccountOperation.resumeAdministrator ||
        (operation == AccountOperation.signIn &&
            argument is Map &&
            argument['management'] != null);
    return _decode(reply, maxBytes: administrator ? 4352 : 4096);
  }

  Object? _desktopFields(AccountOperation operation, Object? argument) {
    final route = argument is Map ? argument['management'] : null;
    return switch (operation) {
      AccountOperation.signIn when route is Map => {
        for (final entry in (argument as Map).entries)
          if (entry.key != 'management') entry.key: entry.value,
        'managementProfile': route['profile'],
        'managementDigest': route['digest'],
        'managementSelectors': jsonEncode(route['selectors']),
      },
      AccountOperation.manageAdministrator => {
        'attempt': owner(),
        'connectionSha256': (argument as Map)['connectionSha256'],
        'argument': jsonEncode(argument['action']),
      },
      AccountOperation.signOut when argument is Map => {
        'attempt': owner(),
        'connectionSha256': argument['connectionSha256'],
      },
      AccountOperation.announcement => {
        'attempt': owner(),
        'argument': jsonEncode(argument),
      },
      AccountOperation.setAvatar => {'attempt': owner(), 'pixels': argument},
      AccountOperation.setNickname || AccountOperation.withdrawAvatar => {
        'attempt': owner(),
        'argument': argument,
      },
      AccountOperation.signOut ||
      AccountOperation.checkSession => {'attempt': owner()},
      _ => argument,
    };
  }

  Future<String?> workspace(int attempt, Map<String, Object?> request) async {
    final reply = await _call('workspace', {
      'attempt': attempt,
      if (_json) 'argument': jsonEncode(request) else 'request': request,
    });
    if (!_callbacks.owns(this) || owner() != attempt) return null;
    if (reply is! String) throw _invalid;
    return reply;
  }

  Future<bool> changePassword(int attempt, Map<String, String> labels) async {
    try {
      final reply = await _call('changePassword', {
        ...labels,
        'attempt': attempt,
      });
      // The native session may have ended as part of a successful rotation.
      if (!_callbacks.owns(this) || reply == null) return false;
      if (reply != (_json ? 'true' : true)) throw _invalid;
      return true;
    } on FormatException {
      throw const AccountFailure(code: 'account_password_change_unknown');
    }
  }

  /// The codec lends a view of the reply buffer. Release it after decoding,
  /// including malformed receipts and requests overtaken by session changes.
  Future<T?> withProfile<T>(FutureOr<T> Function(Map profile) read) async {
    final attempt = owner();
    if (attempt == null) return null;
    final reply = await _call('profile', _json ? {'attempt': attempt} : null);
    final pixels = switch (reply) {
      {'pixels': final Uint8List bytes} ||
      [_, final Uint8List bytes, ...] => bytes,
      _ => null,
    };
    try {
      if (!_callbacks.owns(this) || owner() != attempt) return null;
      if (!_json && reply is Map) return await read(reply);
      if (reply case [final String json, Uint8List? _] when _json) {
        final profile = _decode(json);
        if (profile.containsKey('pixels')) throw _invalid;
        return await read(profile..['pixels'] = pixels);
      }
      throw _invalid;
    } finally {
      pixels?.fillRange(0, pixels.length, 0);
    }
  }
}
