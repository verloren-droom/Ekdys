import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bounded_json.dart';
import '../cli_error.dart';
import '../cli_frames.dart';
import '../platform/bundled_cli_command.dart';
import '../platform/bundled_cli_process.dart';
import '../platform/cli_launcher.dart';
import '../platform/cli_process_start.dart';
import '../platform/request_transport.dart';
import '../platform/server_profile_platform.dart';
import 'plugin_inspection.dart';
import 'plugin_progress.dart';

export '../cli_error.dart';

enum RuntimeStatus { disconnected, connecting, ready, unavailable, failed }

/// A single profile operation may inspect a saved entry and then discover routes.
final class ServerProfileCheck {
  bool _cancelled = false;
  void Function()? _stop;
  bool get cancelled => _cancelled;

  void cancel() {
    if (_cancelled) return;
    _cancelled = true;
    _stop?.call();
  }

  void ensureActive() {
    if (_cancelled) throw const CliOperationError('gui_request_cancelled');
  }
}

/// Owns one CLI connection and its single in-flight framed request.
class CliConnection extends ChangeNotifier {
  CliConnection({
    this.preview = false,
    this.pluginDirectory,
    this.launcher = CliLauncher.direct,
    this.verifyInstalledExecutable = false,
    this.executable,
    this.profileTransport,
  });

  final CliLauncher launcher;
  final bool preview;
  bool get requiresKeychainSigning =>
      launcher.usesKeychain && !capabilities.contains('plugin.approvals');
  final bool verifyInstalledExecutable;
  final String? pluginDirectory;
  final String? executable;
  final ServerProfileTransport? profileTransport;

  static const _timeout = Duration(seconds: 3);
  static const _maxSequence = 9007199254740991;

  BundledCliProcess? _process;
  String? _activeExecutable;
  RequestLauncher? get requestLauncher {
    final path = _activeExecutable;
    if (path == null || status != RuntimeStatus.ready) return null;
    final generation = _generation;
    return (current, disconnected) => openRequestTransport(
      path,
      verify: verifyInstalledExecutable,
      current: () =>
          generation == _generation &&
          status == RuntimeStatus.ready &&
          current(),
      disconnected: disconnected,
    );
  }

  Future<BundledCliProcess>? _launch;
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
  ServerProfileCheck? _profileCheck;
  Future<String>? _publicProfileRun;
  bool get supportsServerProfiles =>
      executable != null || serverProfileAvailable;
  bool get serverProfileAvailable =>
      profileTransport != null ||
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
    if (executable == null || !isAbsolutePath(executable)) {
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
      if ((launcher != CliLauncher.direct || verifyInstalledExecutable) &&
          executable != this.executable) {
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
      final launch = launcher.launch(
        executable,
        library: pluginDirectory,
        preview: preview,
      );
      if (launch == null) {
        throw const CliOperationError('gui_runtime_unavailable');
      }
      _launch = awaitCliLaunch(launch, (late) => _stop(late, null, null));
      final child = await _launch!;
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
      final resume = child.resume;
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
        child.completion.catchError((Object _) => -1).then((status) {
          if (status != null && _process == child) {
            _fail('gui_runtime_stopped');
            unawaited(close(preserveFailure: true));
          }
        }),
      );
    } catch (failure) {
      if (generation == _generation) {
        _fail(switch (failure) {
          CliOperationError(:final code) => code,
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
    required ServerProfileCheck check,
    String? expectedOrigin,
    required bool discoverServices,
  }) async {
    check.ensureActive();
    if (_disposed || busy || _profileCheck != null) {
      throw const CliOperationError('server_runtime_unavailable');
    }
    _profileCheck = check;
    try {
      if (status == RuntimeStatus.ready) {
        // Once sent, a shared frame must be consumed even if its owner leaves.
        final response = await request(
          'server_profile',
          {
            'bytes': profile.length,
            'expectedOrigin': ?expectedOrigin,
            if (discoverServices) 'discoverServices': true,
          },
          body: [profile],
          beforeSend: check.ensureActive,
        );
        check.ensureActive();
        if (response['sequence'] is! int) {
          throw const FormatException('server_profile_response_invalid');
        }
        return {...response}..remove('sequence');
      }
      final inspect = profileTransport ?? _bundledCommands?.inspectProfile;
      if (inspect == null) {
        throw const CliOperationError('server_runtime_unavailable');
      }
      final call = inspect(profile, expectedOrigin, discoverServices);
      check._stop = call.cancel;
      _publicProfileRun = call.response;
      busy = true;
      _changed();
      final response = await call.response;
      check.ensureActive();
      return decodeBoundedObject(response, maxBytes: serverProfileReceiptBytes);
    } on Exception {
      check.ensureActive();
      rethrow;
    } finally {
      _profileCheck = null;
      check._stop = null;
      if (_publicProfileRun != null) {
        _publicProfileRun = null;
        busy = false;
        _changed();
      }
    }
  }

  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    void Function()? beforeSend,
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
      return await _exchange(
        operation,
        fields,
        body,
        onProgress,
        beforeSend: beforeSend,
      );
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
    void Function(PluginProgress)? onProgress, {
    void Function()? beforeSend,
  }) async {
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
    final initial = onProgress == null ? null : PluginStage.initial(operation);
    PluginProgress? progress;
    if (initial != null) {
      progress = (stage: initial, received: null, total: null);
      onProgress!(progress);
    }
    // Waiting for a logo read or notifying progress may retire the owner.
    // Reject before reserving a sequence. Once written, always drain the reply.
    beforeSend?.call();
    if (generation != _generation) throw StateError('gui_request_cancelled');
    final sequence = ++_sequence;
    try {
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
    if (launcher != CliLauncher.resumable || busy || _opening) {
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
      if (status != RuntimeStatus.ready ||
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
    _profileCheck?.cancel();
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
      BundledCliProcess? owned = child;
      if (owned == null && launch != null) {
        try {
          owned = await launch;
        } catch (_) {
          return;
        }
      }
      if (owned == null) return;
      try {
        await _stop(owned, reader, stderrClosed);
      } catch (_) {
        _cleanupFailed = true;
        _fail('gui_cleanup_failed');
      }
    }();
    _changed();
    return _cleanup;
  }

  static Future<void> _stop(
    BundledCliProcess child,
    FrameReader? reader,
    Future<void>? stderrClosed,
  ) async {
    const grace = Duration(seconds: 2);
    try {
      await child.stdin.close().timeout(grace);
      await child.stopped.timeout(_timeout);
    } catch (_) {
      child.stop();
      try {
        await child.stopped.timeout(grace);
      } catch (_) {
        child.stop(force: true);
        await child.stopped.timeout(grace);
      }
    } finally {
      await Future.wait([
        reader?.close() ?? child.stdout.drain<void>(),
        stderrClosed ?? child.stderr.drain<void>(),
      ]).timeout(grace);
    }
  }

  @override
  void dispose() {
    _disposed = true;
    unawaited(close());
    super.dispose();
  }
}
