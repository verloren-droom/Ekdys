import 'dart:async';
import 'dart:typed_data';

import 'diagnostics.dart';

const maxPluginManifestBytes = 16 * 1024;
const maxPluginSourceBytes = 1024 * 1024;
const pluginTransferBytes = 256 * 1024;

/// One forward-only reader. The caller retains ownership until the CLI
/// finishes or refuses the transfer. Late blocks stay with their original reader.
final class PluginPayload {
  PluginPayload(this.length, this._read, {this.borrowed = false});
  PluginPayload.bytes(Uint8List bytes)
    : this(
        bytes.length,
        (offset, count) async =>
            Uint8List.sublistView(bytes, offset, offset + count),
        borrowed: true,
      );

  final bool borrowed;
  final int length;
  final Future<Uint8List> Function(int offset, int count) _read;
  int _offset = 0;
  bool _busy = false;
  bool _failed = false;
  int get remaining => length - _offset;

  Future<Uint8List> read(int count, {Duration? timeout}) async {
    if (_busy ||
        _failed ||
        count <= 0 ||
        count > remaining ||
        count > pluginTransferBytes) {
      throw const FormatException('package_length_invalid');
    }
    _busy = true;
    try {
      final pending = _read(_offset, count);
      final bytes = timeout == null
          ? await pending
          : await pending.timeout(
              timeout,
              onTimeout: () {
                unawaited(_discardLateBlock(pending));
                throw TimeoutException('package_unreadable');
              },
            );
      if (bytes.length != count) {
        releaseBlock(bytes);
        throw const FormatException('package_unreadable');
      }
      _offset += count;
      return bytes;
    } catch (_) {
      _failed = true;
      rethrow;
    } finally {
      _busy = false;
    }
  }

  void releaseBlock(Uint8List bytes) {
    if (!borrowed) bytes.fillRange(0, bytes.length, 0);
  }

  Future<void> _discardLateBlock(Future<Uint8List> pending) async {
    try {
      releaseBlock(await pending);
    } on Exception {
      // Provider refusal and cancellation already surfaced as a read timeout.
    } catch (_, stack) {
      reportFailure('plugin_input_cleanup_failed', stack);
    }
  }

  Future<void> discard() async {
    while (remaining > 0) {
      releaseBlock(await read(remaining.clamp(1, pluginTransferBytes)));
    }
  }
}

sealed class PluginInput {
  const PluginInput();
  List<Uint8List> get buffers => const [];
  PluginPayload? get payload => null;
  bool get archive;
}

final class PluginPath extends PluginInput {
  const PluginPath(this.path, {this.archive = false});
  final String path;
  @override
  final bool archive;
}

final class PluginArchive extends PluginInput {
  const PluginArchive(this.payload);
  @override
  final PluginPayload payload;
  @override
  bool get archive => true;
}

final class PluginFiles extends PluginInput {
  const PluginFiles(this.manifest, this.source, {this.payload});
  final Uint8List manifest;
  final Uint8List source;
  @override
  final PluginPayload? payload;
  @override
  bool get archive => false;
  @override
  List<Uint8List> get buffers => [manifest, source];
}
