import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'bounded_json.dart';

/// One paused stream consumer; no unbounded frame queue or text log.
final class FrameReader {
  FrameReader(Stream<List<int>> stream) : _chunks = StreamIterator(stream);
  final StreamIterator<List<int>> _chunks;
  Future<void>? _closing;
  List<int> _chunk = const [];
  int _offset = 0;
  bool get atFrameBoundary => _offset == _chunk.length;

  Future<Uint8List> readBytes(int length, {bool allowEnd = false}) async {
    final result = Uint8List(length);
    var filled = 0;
    while (filled < length) {
      if (_offset == _chunk.length) {
        if (!await _chunks.moveNext() || _closing != null) {
          if (allowEnd && filled == 0) return Uint8List(0);
          throw const FormatException('gui_channel_closed');
        }
        // A pipe read may span several frames. Each protocol bounds its
        // declared lengths before requesting the corresponding bytes.
        _chunk = _chunks.current;
        _offset = 0;
      }
      final count = (length - filled).clamp(0, _chunk.length - _offset);
      result.setRange(filled, filled + count, _chunk, _offset);
      _offset += count;
      filled += count;
    }
    return result;
  }

  Future<Map<String, dynamic>> read({bool catalog = false}) async {
    final header = await readBytes(4);
    final length = ByteData.sublistView(header).getUint32(0);
    final maxBytes = catalog ? 32768 : 16384;
    if (length == 0 || length > maxBytes) {
      throw const FormatException('gui_frame_too_large');
    }
    return decodeBoundedObject(
      utf8.decode(await readBytes(length)),
      maxBytes: maxBytes,
    );
  }

  Future<void> close() {
    // A pipe read may have also delivered the beginning of the next frame.
    _chunk = const [];
    _offset = 0;
    return _closing ??= _chunks.cancel();
  }
}

Uint8List encodeFrame(Map<String, dynamic> value, {int? maxBytes}) {
  final bytes = utf8.encode(jsonEncode(value));
  final limit =
      maxBytes ??
      (value['operation'] == 'action' && value['device'] is Map ? 16384 : 4096);
  if (bytes.isEmpty || bytes.length > limit) {
    throw const FormatException('gui_frame_too_large');
  }
  final result = Uint8List(bytes.length + 4);
  ByteData.sublistView(result).setUint32(0, bytes.length);
  result.setRange(4, result.length, bytes);
  return result;
}
