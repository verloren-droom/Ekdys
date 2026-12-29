import 'dart:async';
import 'dart:math' show min;
import 'dart:typed_data';

/// Borrowed by a player. The owner can revoke the source at any time.
/// A read returns an independent copy up to the next block boundary.
abstract interface class MediaSource {
  int get size;
  int get blockSize;
  bool get isOpen;
  Future<Uint8List> readAt(int position, int requested);
}

/// Serializes one cursor and owns just its most recently loaded block.
/// A failed request never poisons the queue or hands out a partial block.
final class BlockMediaSource implements MediaSource {
  BlockMediaSource({
    required this.size,
    required this.blockSize,
    required this._current,
    required this._load,
  }) : assert(size > 0 && blockSize > 0);

  @override
  final int size;
  @override
  final int blockSize;
  final bool Function() _current;
  final Future<Uint8List> Function(int, int) _load;
  Future<void>? _pending;
  Uint8List? _block;
  int _offset = -1;
  int _generation = 0;
  bool _closed = false;

  @override
  bool get isOpen => !_closed && _current();

  void _forgetBlock() {
    _block?.fillRange(0, _block!.length, 0);
    _block = null;
    _offset = -1;
  }

  /// Retire queued reads, including any that finish after a resume.
  void discard() {
    _generation++;
    _forgetBlock();
  }

  Future<void> close() {
    if (!_closed) {
      _closed = true;
      discard();
    }
    return _pending ?? Future<void>.value();
  }

  @override
  Future<Uint8List> readAt(int position, int requested) async {
    if (!isOpen || position < 0 || position >= size || requested <= 0) {
      throw const FormatException('media_range');
    }
    final start = position % blockSize;
    final offset = position - start;
    final length = min(blockSize, size - offset);
    final end = start + min<int>(requested, length - start);
    if (offset == _offset) return _block!.sublist(start, end);

    final generation = _generation;
    final previous = _pending;
    final done = Completer<void>();
    _pending = done.future;
    try {
      if (previous != null) await previous;
      if (generation != _generation || !isOpen) {
        throw const FormatException('media_expired');
      }
      if (offset != _offset) {
        _forgetBlock();
        final block = await _load(offset, length);
        if (generation != _generation || !isOpen || block.length != length) {
          block.fillRange(0, block.length, 0);
          throw const FormatException('media_block_invalid');
        }
        _block = block;
        _offset = offset;
      }
      return _block!.sublist(start, end);
    } finally {
      if (identical(_pending, done.future)) _pending = null;
      done.complete();
    }
  }
}
