import 'dart:typed_data';

import '../bounded_json.dart';
import '../cli_error.dart';
import '../media_source.dart';
import '../plugin_package.dart' show pluginTransferBytes;

/// A GUI request can only lend the selected source, never a path or a URL.
final class MediaInput {
  MediaInput(this.source, this.current);

  final MediaSource source;
  final bool Function() current;

  Future<Uint8List> read(Map<String, dynamic> request, Duration timeout) {
    final offset = request['offset'];
    final count = request['bytes'];
    if (!exactFields(request, {'sequence', 'status', 'offset', 'bytes'}) ||
        offset is! int ||
        offset < 0 ||
        count is! int ||
        count <= 0 ||
        count > pluginTransferBytes ||
        count > source.size - offset) {
      throw const FormatException('gui_request_invalid');
    }
    var expired = false;
    void check() {
      if (expired || !source.isOpen || !current()) {
        throw const CliOperationError('gui_request_cancelled');
      }
    }

    return _readExact(offset, count, check).timeout(
      timeout,
      onTimeout: () {
        expired = true;
        throw const CliOperationError('media_inspection_timeout');
      },
    );
  }

  Future<Uint8List> _readExact(
    int offset,
    int count,
    void Function() check,
  ) async {
    check();
    Uint8List? joined;
    var used = 0;
    try {
      while (used < count) {
        final bytes = await source.readAt(offset + used, count - used);
        var handedOff = false;
        try {
          check();
          if (bytes.isEmpty || bytes.length > count - used) {
            throw const CliOperationError('media_input_unavailable');
          }
          if (bytes.length == count) {
            handedOff = true;
            return bytes;
          }
          joined ??= Uint8List(count);
          joined.setRange(used, used + bytes.length, bytes);
          used += bytes.length;
        } finally {
          if (!handedOff) bytes.fillRange(0, bytes.length, 0);
        }
      }
      return joined!;
    } catch (_) {
      joined?.fillRange(0, count, 0);
      rethrow;
    }
  }
}
