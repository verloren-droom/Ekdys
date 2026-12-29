import 'dart:async';

import 'package:flutter/foundation.dart';

import '../cli_frames.dart';
import '../diagnostics.dart';
import '../platform/preview_process.dart';
import '../plugin_package.dart';
import 'cli_connection.dart';
import 'client_bridge.dart';
import 'plugin_metadata.dart';

Stream<PluginFiles?> previewPackages(FrameReader reader) async* {
  while (true) {
    final header = await reader.readBytes(16, allowEnd: true);
    if (header.isEmpty) return;
    final lengths = ByteData.sublistView(header);
    final manifest = lengths.getUint32(0);
    final source = lengths.getUint32(4);
    final resources = lengths.getUint64(8);
    if (manifest == 0 && source == 0 && resources == 0) {
      yield null;
      continue;
    }
    if (manifest < 1 ||
        manifest > maxPluginManifestBytes ||
        source < 1 ||
        source > maxPluginSourceBytes ||
        resources < 0 ||
        resources > maxPluginStorageBytes) {
      throw const FormatException('gui_package_size');
    }
    final payload = resources == 0
        ? null
        : PluginPayload(resources, (_, count) => reader.readBytes(count));
    yield PluginFiles(
      await reader.readBytes(manifest),
      await reader.readBytes(source),
      payload: payload,
    );
    // A rejected manifest can leave a body in the SDK pipe. Its bytes are
    // never interpreted as the next build, even after an early host refusal.
    if (payload != null && payload.remaining != 0) await payload.discard();
  }
}

/// Serializes SDK builds, CLI responses and the corresponding window receipt.
final class PreviewSession {
  PreviewSession(CliConnection runtime, this._transport)
    : bridge = ClientBridge(connection: runtime),
      _reader = FrameReader(_transport.input);

  final ClientBridge bridge;
  final PreviewTransport _transport;
  final FrameReader _reader;
  final builds = ValueNotifier<({int revision, bool built})?>(null);
  int _revision = 0;
  ({int id, Completer<bool> result})? _loading;

  void settingsLoaded(int id, bool success) {
    final pending = _loading;
    if (pending == null || pending.id != id) return;
    _loading = null;
    pending.result.complete(success);
  }

  void _changed() {
    final pending = _loading;
    if (pending != null && bridge.administration?.id != pending.id) {
      settingsLoaded(pending.id, false);
    }
    if (bridge.runtime.status != RuntimeStatus.ready) {
      // The session awaits the same cancellation during shutdown.
      _reader.close().ignore();
    }
  }

  void _requireReady() {
    final runtime = bridge.runtime;
    if (runtime.status != RuntimeStatus.ready) {
      throw CliOperationError(runtime.error ?? 'preview_runtime_unavailable');
    }
  }

  Future<bool> _present(PluginFiles? package, String Function() locale) async {
    if (package != null) {
      await bridge.preview(package, locale: locale());
      _requireReady();
      // Do not acknowledge a rejection while the SDK is still writing this build.
      if (package.payload case final payload? when payload.remaining != 0) {
        await payload.discard();
        _requireReady();
      }
      if (bridge.error case final error?) _transport.report(error);
    }
    final accepted = package != null && bridge.error == null;
    final settings = accepted ? bridge.administration : null;
    if (settings == null) {
      builds.value = (revision: ++_revision, built: package != null);
      return accepted && bridge.view != null;
    }
    final loaded = Completer<bool>();
    _loading = (id: settings.id, result: loaded);
    builds.value = (revision: ++_revision, built: package != null);
    final success = await loaded.future;
    _requireReady();
    if (!success) _transport.report('management_plugin_response_invalid');
    return success && bridge.administration?.id == settings.id;
  }

  Future<int> run({
    required Future<void> Function() showWindow,
    required Future<void> Function() endOfFrame,
    required String Function() locale,
  }) async {
    var failed = false;
    Future<void> close(Future<void> Function() release, String code) async {
      try {
        await release();
      } catch (_, stack) {
        failed = true;
        reportFailure(code, stack);
        _transport.report(code);
      }
    }

    try {
      await bridge.runtime.connect(bridge.runtime.executable);
      _requireReady();
      bridge.addListener(_changed);
      await showWindow();
      _requireReady();
      await _transport.send('ekdys-preview-v2');
      await for (final package in previewPackages(_reader)) {
        _requireReady();
        final accepted = await _present(package, locale);
        final generation = bridge.widgetGeneration;
        await endOfFrame();
        _requireReady();
        final current = accepted && bridge.widgetGeneration == generation;
        await _transport.send(current ? 'preview-ready' : 'preview-error');
      }
      _requireReady();
    } on CliOperationError catch (error) {
      failed = true;
      _transport.report(error.code);
    } catch (_, stack) {
      failed = true;
      reportFailure('preview_channel_failed', stack);
      _transport.report('preview_channel_failed');
    } finally {
      bridge.removeListener(_changed);
      try {
        await Future.wait([
          close(_reader.close, 'preview_input_cleanup_failed'),
          close(bridge.close, 'preview_runtime_cleanup_failed'),
        ]);
      } finally {
        bridge.dispose();
        builds.dispose();
      }
    }
    return failed ? 1 : 0;
  }
}
