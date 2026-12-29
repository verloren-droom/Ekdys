import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import '../bounded_json.dart';
import '../bridge/plugin_metadata.dart' show maxPluginStorageBytes;
import '../plugin_package.dart';
import 'host_channel.dart';
import 'selected_file.dart';

/// The system grant stays native. The shared reader maps a logical request
/// to the numbered regular files covered by that single grant.
final class PluginInputGrant {
  PluginInputGrant(this._token);

  int? _token;
  Future<void>? _release;

  Future<void> release() => _release ??= _revoke();

  Future<void> _revoke() {
    final token = _token!;
    _token = null;
    return releasePluginInput(token);
  }

  Future<Uint8List> _read(int part, int length, int offset, int count) async {
    final token = _token;
    if (token == null) throw const FormatException('package_selection_invalid');
    final bytes = await fileSelection(
      () => clientChannel.invokeMethod<Uint8List>('readPluginInput', [
        token,
        part,
        length,
        offset,
        count,
      ]),
    );
    if (_token != token || bytes == null || bytes.length != count) {
      bytes?.fillRange(0, bytes.length, 0);
      throw const FormatException('package_unreadable');
    }
    return bytes;
  }

  PluginPayload archive(int length) => PluginPayload(
    length,
    (offset, count) => _read(-1, length, offset, count),
  );

  PluginPayload resources(Uint8List manifest) {
    const error = FormatException('package_resources_invalid');
    final fields = decodeBoundedObject(
      utf8.decode(manifest),
      maxBytes: maxPluginManifestBytes,
    );
    final resources = fields['resources'];
    final layout = fields['resourcePacks'];
    if (resources is! List || resources.isEmpty || layout is! Map) throw error;
    final pack = layout['bytes'];
    if (pack is! int ||
        pack <= 0 ||
        pack > maxPluginStorageBytes ||
        pack % (64 * 1024) != 0) {
      throw error;
    }
    var total = 0;
    for (final entry in resources) {
      if (entry is! Map) throw error;
      final bytes = entry['bytes'];
      if (bytes is! int ||
          bytes <= 0 ||
          bytes > maxPluginStorageBytes - total) {
        throw error;
      }
      total += bytes;
    }
    return PluginPayload(total, (offset, count) async {
      Uint8List? result;
      var filled = 0;
      try {
        while (filled < count) {
          final part = offset ~/ pack;
          final length = min(pack, total - part * pack);
          final start = offset % pack;
          final size = min(count - filled, length - start);
          final bytes = await _read(part, length, start, size);
          if (size == count) return bytes;
          result ??= Uint8List(count);
          result.setRange(filled, filled + size, bytes);
          bytes.fillRange(0, size, 0);
          offset += size;
          filled += size;
        }
        return result!;
      } catch (_) {
        result?.fillRange(0, filled, 0);
        rethrow;
      }
    });
  }
}
