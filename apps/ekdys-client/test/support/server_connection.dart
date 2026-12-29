import 'package:ekdys_client/plugin_package.dart';

import 'dart:convert';

import 'package:ekdys_client/account/account_capability.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/preferences.dart';
import 'package:flutter/foundation.dart';

const testAccountCapabilities = {
  AccountCapability.ordinarySignIn,
  AccountCapability.administratorSignIn,
  AccountCapability.accountEmail,
  AccountCapability.accountWorkspace,
};

class TestServerRuntime extends CliConnection {
  TestServerRuntime({super.pluginDirectory}) {
    status = RuntimeStatus.ready;
  }

  String origin = 'https://localhost:59720';
  String digest = 'a' * 64;
  String? errorCode;
  bool passwordOnly = false;
  bool administrator = false;
  bool registration = false;
  Map<String, Object> services = const {};
  Future<void> Function()? beforeCheck;
  final checks = <String?>[];

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    if (operation != 'server_profile' ||
        fields['bytes'] != body.single.length) {
      throw StateError('Unexpected server profile request');
    }
    final expected = fields['expectedOrigin'] as String?;
    checks.add(expected);
    if (beforeCheck case final wait? when expected != null) await wait();
    if (expected != null && expected != origin) {
      throw const CliOperationError('server_origin_mismatch');
    }
    if (errorCode case final code?) throw CliOperationError(code);
    return {
      'sequence': checks.length,
      'status': 'server_profile',
      'origin': origin,
      'connectionSha256': digest,
      if (passwordOnly) 'passwordOnly': true,
      if (administrator) 'administrator': true,
      if (registration) 'registration': true,
      if (fields['discoverServices'] == true) 'services': services,
    };
  }
}

class TestServerPreferences implements AccountPreferences {
  TestServerPreferences({this.beforeWrite});

  final _values = <String, Object>{};
  final writeErrors = <Object>[];
  final Future<void> Function()? beforeWrite;
  String? get profile => _values['server.public-profile'] as String?;

  @override
  Future<bool?> getBool(String key) async => _values[key] as bool?;

  @override
  Future<void> setBool(String key, bool value) async {
    if (writeErrors.isNotEmpty) throw writeErrors.removeAt(0);
    _values[key] = value;
  }

  @override
  Future<String?> getString(String key) async => _values[key] as String?;

  @override
  Future<List<String>?> getStringList(String key) async =>
      _values[key] as List<String>?;

  @override
  Future<void> setStringList(String key, List<String> value) async =>
      _values[key] = List.of(value);

  @override
  Future<void> setString(String key, String value) async {
    if (writeErrors.isNotEmpty) throw writeErrors.removeAt(0);
    if (beforeWrite case final wait?) await wait();
    _values[key] = value;
  }

  @override
  Future<void> remove(String key) async => _values.remove(key);
}

class TestServerBundleRuntime extends TestServerRuntime {
  TestServerBundleRuntime({super.pluginDirectory});

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) {
    final profile =
        jsonDecode(utf8.decode(body.single)) as Map<String, dynamic>;
    origin = profile['origin'] as String;
    administrator = profile['account_role'] == 'administrator';
    registration = profile.containsKey('registration_port');
    passwordOnly = true;
    digest = registration ? '5' * 64 : profile['account_authority'] as String;
    return super.request(
      operation,
      fields,
      body: body,
      beforeSend: beforeSend,
      onProgress: onProgress,
    );
  }
}
