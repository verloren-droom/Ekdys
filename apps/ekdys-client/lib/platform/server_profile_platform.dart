import 'dart:convert';

import 'package:flutter/services.dart';

import '../cli_error.dart';
import 'bundled_cli_command.dart';
import 'host_channel.dart';

const serverProfileReceiptBytes = 4096;
typedef ServerProfileCall = ({Future<String> response, void Function() cancel});
typedef ServerProfileTransport = ServerProfileCall Function(
  Uint8List profile,
  String? expectedOrigin,
  bool discoverServices,
);

/// The engine can outlive a window. A late cancel must name its own request.
abstract final class ServerProfilePlatform {
  static const _channel = MethodChannel('app.ekdys/server-profile');
  static int _nextRequest = 0;

  static Future<ServerProfileTransport?> detect() async =>
      await _channel.probe<bool>('available') == true ? _start : null;

  static ServerProfileCall _start(
    Uint8List profile,
    String? expectedOrigin,
    bool discoverServices,
  ) {
    final request = ++_nextRequest;
    return (
      response: _inspect({
        'request': request,
        'profile': profile,
        'expectedOrigin': ?expectedOrigin,
        'discoverServices': discoverServices,
      }),
      // The inspect reply, not the cancel acknowledgement, ends ownership.
      cancel: () => _channel.invokeMethod<void>('cancel', request).ignore(),
    );
  }

  static Future<String> _inspect(Map<String, Object> fields) async {
    try {
      final response = await _channel.invokeMethod<Object>('inspect', fields);
      if (response is! String) {
        throw const FormatException('server_profile_response_invalid');
      }
      return response;
    } on MissingPluginException {
      throw const CliOperationError('server_runtime_unavailable');
    } on PlatformException catch (error) {
      throw CliOperationError(cliErrorCode(error.code));
    }
  }
}

extension PublicProfileCommand on BundledCliCommand {
  ServerProfileCall inspectProfile(
    Uint8List profile,
    String? expectedOrigin,
    bool discoverServices,
  ) {
    final cancellation = CliCommandCancellation();
    return (
      response: _inspect(
        profile,
        expectedOrigin,
        discoverServices,
        cancellation,
      ),
      cancel: cancellation.cancel,
    );
  }

  Future<String> _inspect(
    Uint8List profile,
    String? expectedOrigin,
    bool discoverServices,
    CliCommandCancellation cancellation,
  ) async {
    final (exitCode, output, diagnostic) = await run(
      [
        'server',
        'public-profile',
        if (discoverServices)
          'discover'
        else if (expectedOrigin != null)
          'check'
        else
          'inspect',
        ?expectedOrigin,
      ],
      input: profile,
      cancellation: cancellation,
      timeout: expectedOrigin == null
          ? const Duration(seconds: 5)
          : const Duration(seconds: 17),
      maxOutputBytes: serverProfileReceiptBytes,
      unavailable: 'server_runtime_unavailable',
      failed: 'server_profile_response_invalid',
    );
    if (exitCode != 0 && output.isEmpty) {
      final message = utf8.decode(diagnostic);
      if (message.endsWith('\n')) {
        throw CliOperationError(cliErrorCode(message.trimRight()));
      }
    }
    if (exitCode != 0 || diagnostic.isNotEmpty) {
      throw const FormatException('server_profile_response_invalid');
    }
    return utf8.decode(output);
  }
}
