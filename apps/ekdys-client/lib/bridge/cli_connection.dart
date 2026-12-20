import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart' show PlatformException;

import '../bounded_json.dart';
import '../platform/server_profile_platform.dart';
import 'bundled_cli_command.dart';
import 'bundled_cli_process.dart';
import 'frames.dart';
import 'plugin_inspection.dart';
import 'plugin_progress.dart';

enum RuntimeStatus { disconnected, connecting, ready, unavailable, failed }

final class CliOperationError implements Exception {
  const CliOperationError(this.code);
  final String code;
}

final _cliErrorCode = RegExp(r'^[a-z][a-z0-9_]{0,63}$');

String cliErrorCode(Object? value) {
  if (value is! String || !_cliErrorCode.hasMatch(value)) {
    throw const FormatException('gui_error_invalid');
  }
  return value;
}

/// Owns a direct CLI connection and its single in-flight framed request.
class CliConnection extends ChangeNotifier {
  CliConnection({
    this.preview = false,
    this.pluginDirectory,
    this.custody = PluginRuntimeCustody.none,
    this.verifyInstalledExecutable = false,
    this.executable,
    this.nativeServerProfiles = false,
  });

  final PluginRuntimeCustody custody;
  final bool preview;
  bool get systemCustody => custody != PluginRuntimeCustody.none;

  bool get requiresKeychainSigning =>
      Platform.isMacOS &&
      systemCustody &&
      !capabilities.contains('plugin.approvals');
  final bool verifyInstalledExecutable;
  final String? pluginDirectory;
  final String? executable;
  final bool nativeServerProfiles;
  static Future<String?> locateBundledExecutable([Directory? directory]) async {
    final executableDirectory =
        directory ?? File(Platform.resolvedExecutable).parent;
    for (final name in ['ekdys-cli', 'ekdys-cli.exe']) {
      final path = '${executableDirectory.path}${Platform.pathSeparator}$name';
      if (await FileSystemEntity.type(path, followLinks: false) ==
          FileSystemEntityType.file) {
        return path;
      }
    }
    return null;
  }

  static const _timeout = Duration(seconds: 3);
  static const _maxSequence = 9007199254740991;

  Process? _process;
  String? _activeExecutable;
  String? get activeExecutable => _activeExecutable;
  Future<Process>? _launch;
  FrameReader? _reader;
  Future<void>? _stderrClosed;
  Future<void> _cleanup = Future.value();
  String? _session;
  int _sequence = 0;
  int _generation = 0;
  int get generation => _generation;
  bool _opening = false;
  bool _disposed = false;
  bool _cleanupFailed = false;
  Completer<void>? _waitingForIdle;
  Completer<void>? _backgroundRead;
  bool busy = false;
  RuntimeStatus status = RuntimeStatus.disconnected;
  BundledCliCommand? _bundledCommands;
  CliCommandCancellation? _publicProfileCheck;
  Future<Map<String, dynamic>>? _publicProfileRun;
  bool get supportsServerProfiles =>
      executable != null || serverProfileAvailable;
  bool get serverProfileAvailable =>
      nativeServerProfiles ||
      status == RuntimeStatus.ready ||
      _bundledCommands != null;
  LocalPluginInspector? get localPluginInspector {
    final cli = _bundledCommands;
    if (cli == null) return null;
    return (
      path, {
      required archive,
      expectedPackageSha256,
      expectedArchiveSha256,
    }) => inspectBundledPlugin(
      cli,
      path,
      archive: archive,
      expectedPackageSha256: expectedPackageSha256,
      expectedArchiveSha256: expectedArchiveSha256,
    );
  }

  LocalPluginUpdateChecker? get localPluginUpdateChecker {
    final cli = _bundledCommands;
    if (cli == null) return null;
    return (path, expected, cancellation) =>
        checkBundledPluginUpdate(cli, path, expected, cancellation);
  }

  String? version;
  Set<String> capabilities = const {};
  String? error;
  int? get processId => _process?.pid;
  void _changed() {
    if (!busy || status != RuntimeStatus.ready || _disposed) {
      _waitingForIdle?.complete();
      _waitingForIdle = null;
    }
    if (!_disposed) notifyListeners();
  }

  void _fail(String code) {
    status = RuntimeStatus.failed;
    error = code;
    _changed();
  }

  Future<void> connect(String? executable) async {
    if (_opening || busy || _disposed) return;
    _opening = true;
    final closing = close();
    final intent = _generation;
    await closing;
    if (intent != _generation || _disposed || _cleanupFailed) {
      _opening = false;
      return;
    }
    if (executable == null || !File(executable).isAbsolute) {
      status = executable == null
          ? RuntimeStatus.unavailable
          : RuntimeStatus.failed;
      error = executable == null ? null : 'gui_absolute_paths_required';
      _opening = false;
      _changed();
      return;
    }
    final generation = ++_generation;
    status = RuntimeStatus.connecting;
    busy = true;
    _changed();
    try {
      if (generation != _generation || _disposed) return;
      if (systemCustody && executable != this.executable) {
        throw const CliOperationError('gui_runtime_unavailable');
      }
      if (verifyInstalledExecutable) {
        final installed = await BundledCliCommand.locate(executable);
        if (installed == null) {
          throw const CliOperationError('gui_runtime_unavailable');
        }
        await installed.verify('gui_runtime_unavailable');
        if (generation != _generation || _disposed) return;
      }
      final library = pluginDirectory;
      _launch = switch ((custody, library)) {
        (PluginRuntimeCustody.owned, null) when preview =>
          BundledCliProcess.start(null),
        (PluginRuntimeCustody.resumable, final String directory) =>
          BundledCliProcess.attach(directory),
        (PluginRuntimeCustody.owned, final String directory) =>
          BundledCliProcess.start(directory),
        (PluginRuntimeCustody.none, _) => Process.start(
          executable,
          [preview ? 'gui-preview' : 'gui', ?library],
          includeParentEnvironment: false,
          environment: bundledCliEnvironment,
        ),
        _ => throw const CliOperationError('gui_runtime_unavailable'),
      };
      final child = await _launch!.timeout(_timeout);
      if (generation != _generation || _disposed) return;
      _launch = null;
      _process = child;
      _stderrClosed = child.stderr.drain<void>().catchError((Object _) {
        if (_process == child) {
          _fail('gui_channel_failed');
          unawaited(close(preserveFailure: true));
        }
      });
      _reader = FrameReader(child.stdout);
      final resume = child is BundledCliProcess ? child.resume : null;
      final hello = resume?.$2 ?? await _reader!.read().timeout(_timeout);
      if (generation != _generation) return;
      if (hello['status'] == 'error' &&
          exactFields(hello, {'status', 'code'})) {
        throw CliOperationError(cliErrorCode(hello['code']));
      }
      final declared = hello['capabilities'];
      final expectedCapabilities = [
        'widget.echo',
        if (preview) 'widget.preview',
        if (pluginDirectory != null) 'plugin.library',
      ];
      if (!exactFields(hello, {
            'version',
            'session',
            'cliVersion',
            'capabilities',
          }) ||
          hello['version'] != 1 ||
          hello['session'] is! String ||
          !RegExp(r'^[0-9a-f]{64}$').hasMatch(hello['session']) ||
          hello['cliVersion'] is! String ||
          !RegExp(r'^\d{1,6}\.\d{1,6}\.\d{1,6}$')
              .hasMatch(hello['cliVersion']) ||
          declared is! List ||
          (!listEquals(declared, expectedCapabilities) &&
              (pluginDirectory == null ||
                  !listEquals(declared, [
                    ...expectedCapabilities,
                    'plugin.approvals',
                  ])))) {
        throw const FormatException('gui_handshake_invalid');
      }
      _session = hello['session'] as String;
      _sequence = resume?.$1 ?? 0;
      if (_sequence < 0 || _sequence >= _maxSequence) {
        throw const FormatException('gui_handshake_invalid');
      }
      version = hello['cliVersion'] as String;
      _activeExecutable = executable;
      capabilities = Set.unmodifiable(
        (hello['capabilities'] as List).cast<String>(),
      );
      status = RuntimeStatus.ready;
      unawaited(
        child.exitCode.catchError((Object _) => -1).then((_) {
          if (_process == child) {
            _fail('gui_runtime_stopped');
            unawaited(close(preserveFailure: true));
          }
        }),
      );
    } catch (failure) {
      if (generation == _generation) {
        _fail(switch (failure) {
          CliOperationError(:final code) => code,
          PlatformException(code: 'gui_permission_state_unavailable') =>
            'gui_permission_state_unavailable',
          _ => 'gui_connection_failed',
        });
        final cleanup = close(preserveFailure: true);
        final closedGeneration = _generation;
        await cleanup;
        if (closedGeneration == _generation &&
            !_disposed &&
            !_cleanupFailed &&
            executable == this.executable) {
          final bundled = await BundledCliCommand.locate(executable);
          if (closedGeneration == _generation && !_disposed) {
            _bundledCommands = bundled;
          }
        }
      }
    } finally {
      _opening = false;
      if (generation == _generation) busy = false;
      _changed();
    }
  }

  /// Serialize a widget release behind the current frame on this shared pipe.
  Future<Map<String, dynamic>> closeWidget(int widgetId) async {
    final generation = _generation;
    while (generation == _generation && busy && status == RuntimeStatus.ready) {
      await (_waitingForIdle ??= Completer<void>()).future;
    }
    if (generation != _generation || _disposed) {
      throw const CliOperationError('gui_widget_stale');
    }
    return request('close', {'widgetId': widgetId});
  }

  Future<Map<String, dynamic>> requestServerProfile(
    Uint8List profile, {
    String? expectedOrigin,
    required bool discoverServices,
  }) async {
    if (status == RuntimeStatus.ready) {
      final response = await request(
        'server_profile',
        {
          'bytes': profile.length,
          'expectedOrigin': ?expectedOrigin,
          if (discoverServices) 'discoverServices': true,
        },
        body: [profile],
      );
      if (response['sequence'] is! int) {
        throw const FormatException('server_profile_response_invalid');
      }
      return {...response}..remove('sequence');
    }
    final cli = _bundledCommands;
    if ((!nativeServerProfiles && cli == null) ||
        _disposed ||
        busy ||
        _publicProfileRun != null) {
      throw const CliOperationError('server_runtime_unavailable');
    }
    final generation = _generation;
    final cancellation = nativeServerProfiles || expectedOrigin != null
        ? CliCommandCancellation()
        : null;
    _publicProfileCheck = cancellation;
    busy = true;
    final running = _publicProfileRun = nativeServerProfiles
        ? _inspectNativeProfile(profile, expectedOrigin, discoverServices)
        : _inspectBundledProfile(
            cli!,
            profile,
            expectedOrigin,
            discoverServices,
            cancellation,
          );
    _changed();
    try {
      final response = await running;
      if (generation != _generation ||
          _disposed ||
          cancellation?.cancelled == true) {
        throw const CliOperationError('gui_request_cancelled');
      }
      return response;
    } on Exception {
      if (cancellation?.cancelled == true) {
        throw const CliOperationError('gui_request_cancelled');
      }
      rethrow;
    } finally {
      if (identical(_publicProfileRun, running)) _publicProfileRun = null;
      if (generation == _generation) {
        busy = false;
        _publicProfileCheck = null;
        _changed();
      }
    }
  }

  Future<Map<String, dynamic>> _inspectNativeProfile(
    Uint8List profile,
    String? expectedOrigin,
    bool discoverServices,
  ) async {
    try {
      final response = await ServerProfilePlatform.inspect(
        profile,
        expectedOrigin,
        discoverServices,
      );
      if (response == null) {
        throw const FormatException('server_profile_response_invalid');
      }
      return decodeBoundedObject(response, maxBytes: 4096);
    } on PlatformException catch (error) {
      throw CliOperationError(cliErrorCode(error.code));
    }
  }

  Future<Map<String, dynamic>> _inspectBundledProfile(
    BundledCliCommand cli,
    Uint8List profile,
    String? expectedOrigin,
    bool discoverServices,
    CliCommandCancellation? cancellation,
  ) async {
    final (exitCode, output, diagnostic) = await cli.run(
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
      maxOutputBytes: 4096,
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
    return decodeBoundedObject(utf8.decode(output), maxBytes: 4096);
  }

  void cancelServerProfileCheck() {
    final request = _publicProfileCheck;
    if (request == null || request.cancelled) return;
    request.cancel();
    if (nativeServerProfiles) unawaited(ServerProfilePlatform.cancel());
  }

  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    void Function(PluginProgress)? onProgress,
  }) async {
    // Optional image reads use the same framed pipe. Reserve the next
    // foreground turn before waiting so another image cannot overtake it.
    if (busy || status != RuntimeStatus.ready) {
      throw StateError('gui_runtime_unavailable');
    }
    final generation = _generation;
    busy = true;
    try {
      _changed();
      if (_backgroundRead case final read?) await read.future;
      if (generation != _generation) throw StateError('gui_request_cancelled');
      return await _exchange(operation, fields, body, onProgress);
    } finally {
      if (generation == _generation) busy = false;
      _changed();
    }
  }

  Future<Map<String, dynamic>?> readPluginLogo(
    String sha256,
    bool Function() wanted,
  ) async {
    final generation = _generation;
    while (wanted() &&
        generation == _generation &&
        !_disposed &&
        status == RuntimeStatus.ready) {
      if (busy) {
        await (_waitingForIdle ??= Completer<void>()).future;
      } else if (_backgroundRead case final read?) {
        await read.future;
      } else {
        final pending = _backgroundRead = Completer<void>();
        try {
          return await _exchange(
            'plugin_logo',
            {'sha256': sha256},
            const [],
            null,
          );
        } finally {
          if (identical(_backgroundRead, pending)) _backgroundRead = null;
          pending.complete();
        }
      }
    }
    return null;
  }

  Future<Map<String, dynamic>> _exchange(
    String operation,
    Map<String, dynamic> fields,
    List<Uint8List> body,
    void Function(PluginProgress)? onProgress,
  ) async {
    final child = _process;
    final reader = _reader;
    if (status != RuntimeStatus.ready || child == null || reader == null) {
      throw StateError('gui_runtime_unavailable');
    }
    if (_sequence == _maxSequence ||
        fields.keys.any(
          {'session', 'sequence', 'operation', 'progress'}.contains,
        )) {
      _fail('gui_request_invalid');
      await close(preserveFailure: true);
      throw StateError('gui_request_invalid');
    }
    final generation = _generation;
    final sequence = ++_sequence;
    final initial = onProgress == null ? null : PluginStage.initial(operation);
    PluginProgress? progress;
    try {
      if (initial != null) {
        progress = (stage: initial, received: null, total: null);
        onProgress!(progress);
      }
      if (generation != _generation) throw StateError('gui_request_cancelled');
      final response =
          await (() async {
            child.stdin.add(
              encodeFrame({
                ...fields,
                'session': _session,
                'sequence': sequence,
                'operation': operation,
                if (initial != null) 'progress': true,
              }),
            );
            for (final bytes in body) {
              child.stdin.add(bytes);
            }
            await child.stdin.flush();
            for (var count = 0; count <= 32; count++) {
              final frame = await reader.read(
                catalog: operation == 'plugin_list',
              );
              if (generation != _generation || frame['sequence'] != sequence) {
                throw const FormatException('gui_response_stale');
              }
              if (frame['status'] != 'plugin_progress') return frame;
              final previous = progress;
              if (previous == null || onProgress == null) {
                throw const FormatException('gui_progress_invalid');
              }
              final next = parsePluginProgress(frame, operation, previous);
              progress = next;
              onProgress(next);
            }
            throw const FormatException('gui_progress_limit');
          })().timeout(
            const {
                      'plugin_install_network',
                      'plugin_check_update',
                      'server_plugin_check_update',
                    }.contains(operation) ||
                    (operation == 'server_profile' &&
                        fields['expectedOrigin'] != null)
                ? const Duration(seconds: 17)
                : _timeout,
          );
      if (generation != _generation) throw StateError('gui_request_cancelled');
      if (response['status'] == 'error') {
        if (!exactFields(response, {'sequence', 'status', 'code'})) {
          throw const FormatException('gui_error_invalid');
        }
        throw CliOperationError(cliErrorCode(response['code']));
      }
      return response;
    } on CliOperationError {
      rethrow;
    } catch (_) {
      if (generation == _generation) {
        _fail('gui_channel_failed');
        await close(preserveFailure: true);
      }
      rethrow;
    }
  }

  Future<void> waitForIdle() async {
    if (busy && status == RuntimeStatus.ready) {
      final idle = Completer<void>();
      void changed() {
        if (!idle.isCompleted &&
            (!busy || _disposed || status != RuntimeStatus.ready)) {
          idle.complete();
        }
      }

      addListener(changed);
      try {
        await idle.future.timeout(_timeout);
      } on TimeoutException {
        throw const CliOperationError('plugin_library_busy');
      } finally {
        removeListener(changed);
      }
    }
    if (_disposed || status != RuntimeStatus.ready) {
      throw CliOperationError(error ?? 'plugin_library_unavailable');
    }
    if (busy) throw const CliOperationError('plugin_library_busy');
  }

  Future<void> abort(String code) {
    _fail(code);
    return close(preserveFailure: true);
  }

  /// A resumable native launcher can retain an idle child across engines.
  Future<bool> parkForTray() async {
    if (custody != PluginRuntimeCustody.resumable || busy || _opening) {
      return false;
    }
    final generation = _generation;
    busy = true;
    try {
      if (_backgroundRead case final read?) await read.future;
      if (generation != _generation) return false;
      final child = _process;
      if (child == null) {
        await _cleanup;
        return !_cleanupFailed && _process == null && !_opening;
      }
      final reader = _reader;
      final session = _session;
      final cliVersion = version;
      if (child is! BundledCliProcess ||
          status != RuntimeStatus.ready ||
          reader == null ||
          !reader.atFrameBoundary ||
          session == null ||
          cliVersion == null ||
          _sequence == _maxSequence) {
        return false;
      }
      if (!await child.park(_sequence, {
            'version': 1,
            'session': session,
            'cliVersion': cliVersion,
            'capabilities': capabilities.toList(growable: false),
          }) ||
          _process != child) {
        return false;
      }
      _process = null;
      _activeExecutable = null;
      child.releaseExitObserver();
      _reader = null;
      _stderrClosed = null;
      _session = null;
      _sequence = 0;
      version = null;
      capabilities = const {};
      status = RuntimeStatus.disconnected;
      await reader.close();
      return true;
    } finally {
      if (generation == _generation) busy = false;
      _changed();
    }
  }

  Future<void> close({bool preserveFailure = false}) {
    ++_generation;
    _backgroundRead = null;
    cancelServerProfileCheck();
    _publicProfileCheck = null;
    final publicProfile = _publicProfileRun;
    final child = _process;
    final launch = _launch;
    final reader = _reader;
    final stderrClosed = _stderrClosed;
    _process = null;
    _bundledCommands = null;
    _activeExecutable = null;
    _launch = null;
    _reader = null;
    _stderrClosed = null;
    _session = null;
    _sequence = 0;
    version = null;
    capabilities = const {};
    busy = false;
    if (!preserveFailure && !_cleanupFailed) {
      status = RuntimeStatus.disconnected;
      error = null;
    }
    final prior = _cleanup;
    _cleanup = () async {
      await prior;
      if (publicProfile != null) {
        try {
          await publicProfile;
        } on Exception {
          // The caller of the public profile command receives its diagnostic.
        }
      }
      Process? owned = child;
      if (owned == null && launch != null) {
        try {
          owned = await launch;
        } catch (_) {
          return;
        }
      }
      if (owned != null) await _stop(owned, reader, stderrClosed);
    }();
    _changed();
    return _cleanup;
  }

  Future<void> _stop(
    Process child,
    FrameReader? reader,
    Future<void>? stderrClosed,
  ) async {
    try {
      await child.stdin.close().timeout(const Duration(seconds: 2));
      await child.exitCode.timeout(_timeout);
    } catch (_) {
      child.kill(ProcessSignal.sigterm);
      try {
        await child.exitCode.timeout(const Duration(seconds: 2));
      } catch (_) {
        child.kill(ProcessSignal.sigkill);
        try {
          await child.exitCode.timeout(const Duration(seconds: 2));
        } catch (_) {
          _cleanupFailed = true;
          _fail('gui_cleanup_failed');
        }
      }
    } finally {
      try {
        if (reader == null) {
          await Future.wait([
            child.stdout.drain<void>(),
            child.stderr.drain<void>(),
          ]).timeout(const Duration(seconds: 2));
        } else {
          await reader.close().timeout(const Duration(seconds: 2));
          await stderrClosed?.timeout(const Duration(seconds: 2));
        }
      } catch (_) {
        _cleanupFailed = true;
        _fail('gui_cleanup_failed');
      }
    }
  }

  @override
  void dispose() {
    _disposed = true;
    unawaited(close());
    super.dispose();
  }
}
