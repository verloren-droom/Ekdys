import 'dart:async';
import 'dart:math';
import 'dart:typed_data';

import 'package:cryptography/cryptography.dart';

import 'media_source.dart';
import 'platform/attachment_file.dart';
import 'sha256.dart';
import 'transfer_page.dart';

/// Sealed data shared by the preview and any authorized readers.
final class _AttachmentSnapshot {
  _AttachmentSnapshot(this.bytes, this.storage, this.size, [this.digest]);

  final Uint8List? bytes;
  late final view = bytes?.asUnmodifiableView();
  final _EncryptedBlocks? storage;
  final int size;
  String? digest;
  int owners = 1;

  Future<void> release() async {
    if (--owners != 0) return;
    bytes?.fillRange(0, size, 0);
    await storage?.close();
  }
}

/// Each consumer closes its own handle. Blocks are borrowed until the next
/// stream event, and random reads use a cursor private to this handle.
final class AttachmentContent implements MediaSource {
  AttachmentContent.memory(Uint8List bytes)
    : this._(_AttachmentSnapshot(bytes, null, bytes.length));

  AttachmentContent._(_AttachmentSnapshot snapshot)
    : _owned = snapshot,
      size = snapshot.size;

  _AttachmentSnapshot? _owned;
  _AttachmentSnapshot get _snapshot => _owned!;
  @override
  final int size;
  @override
  int get blockSize => blockBytes;
  AttachmentReader? _reader;
  Future<void>? _closing;
  @override
  bool get isOpen => _closing == null;
  int _readers = 0;
  Completer<void>? _idle;
  BlockMediaSource? _cursor;

  Uint8List? get bytes => !isOpen ? null : _snapshot.view;
  String get digest {
    if (!isOpen) throw StateError('attachment_closed');
    return _snapshot.digest ??= (Sha256Accumulator()..add(_snapshot.bytes!))
        .finish();
  }

  /// A closed handle can never grant a new read, even if another is alive.
  AttachmentContent share() {
    if (!isOpen) throw StateError('attachment_closed');
    _snapshot.owners++;
    return AttachmentContent._(_snapshot);
  }

  /// The length is a consistency check, never an allocation request.
  static Future<AttachmentContent> capture(
    Stream<Uint8List> chunks, {
    required int? length,
    int? limit,
    required bool Function() current,
  }) async {
    if (!current()) throw const FormatException('attachment_expired');
    if ((limit != null && limit < 1) ||
        (length != null && (length < 1 || (limit != null && length > limit)))) {
      throw const FormatException('attachment_file_size');
    }
    final hash = Sha256Accumulator();
    _EncryptedBlocks? storage;
    var total = 0;
    var used = 0;
    final capacity = min(length ?? limit ?? blockBytes, blockBytes);
    var buffer = Uint8List(length == null ? 0 : capacity);
    var retained = false;
    try {
      await for (final chunk in chunks) {
        if (!current()) throw const FormatException('attachment_expired');
        if ((length != null && chunk.length > length - total) ||
            (limit != null && chunk.length > limit - total)) {
          throw const FormatException('attachment_file_size');
        }
        total += chunk.length;
        // Unknown lengths grow with the input, up to a single transfer block.
        if (buffer.length < capacity && total > buffer.length) {
          final next = Uint8List(min(capacity, max(total, buffer.length * 2)));
          next.setRange(0, used, buffer);
          buffer.fillRange(0, used, 0);
          buffer = next;
        }
        var offset = 0;
        while (offset < chunk.length) {
          if (used == buffer.length) {
            storage ??= await _EncryptedBlocks.create();
            await storage.append(buffer, current);
            if (!current()) throw const FormatException('attachment_expired');
            used = 0;
          }
          final count = min(buffer.length - used, chunk.length - offset);
          buffer.setRange(used, used + count, chunk, offset);
          hash.add(Uint8List.sublistView(buffer, used, used + count));
          offset += count;
          used += count;
        }
      }
      if (!current()) throw const FormatException('attachment_expired');
      if (total == 0 || (length != null && total != length)) {
        throw const FormatException('attachment_file_size');
      }
      final digest = hash.finish();
      if (storage == null) {
        retained = used == buffer.length;
        return AttachmentContent._(
          _AttachmentSnapshot(
            retained ? buffer : buffer.sublist(0, used),
            null,
            total,
            digest,
          ),
        );
      }
      await storage.append(Uint8List.sublistView(buffer, 0, used), current);
      await storage.seal();
      if (!current()) throw const FormatException('attachment_expired');
      return AttachmentContent._(
        _AttachmentSnapshot(null, storage, total, digest),
      );
    } catch (_) {
      await storage?.close();
      rethrow;
    } finally {
      if (!retained) buffer.fillRange(0, buffer.length, 0);
    }
  }

  // A multiple of both the upload page and the digest block size.
  static const blockBytes = 8 * transferPageBytes;

  void _releaseReader() {
    if (--_readers == 0) _idle?.complete();
  }

  Stream<Uint8List> blocks() async* {
    if (!isOpen) throw StateError('attachment_closed');
    _readers++;
    try {
      if (_snapshot.view case final memory?) {
        for (var offset = 0; offset < size; offset += blockBytes) {
          if (!isOpen) throw StateError('attachment_closed');
          yield Uint8List.sublistView(
            memory,
            offset,
            min(size, offset + blockBytes),
          );
        }
        return;
      }
      final storage = _snapshot.storage!;
      final reader = await storage.file.openReader();
      try {
        for (var offset = 0; offset < size; offset += blockBytes) {
          if (!isOpen) throw StateError('attachment_closed');
          final block = await storage.read(
            reader,
            offset,
            min(blockBytes, size - offset),
          );
          try {
            if (!isOpen) throw StateError('attachment_closed');
            yield block.asUnmodifiableView();
          } finally {
            block.fillRange(0, block.length, 0);
          }
        }
      } finally {
        await reader.close();
      }
    } finally {
      _releaseReader();
    }
  }

  /// A seek reads at most one authenticated block. The result belongs to the
  /// caller. Adjacent decoder requests share the most recently opened block.
  @override
  Future<Uint8List> readAt(int position, int requested) async {
    if (!isOpen || position < 0 || position >= size || requested <= 0) {
      throw const FormatException('attachment_range');
    }
    if (_snapshot.bytes case final memory?) {
      final length = min(requested, blockBytes - position % blockBytes);
      return memory.sublist(position, position + min(length, size - position));
    }
    final cursor = _cursor ??= BlockMediaSource(
      size: size,
      blockSize: blockSize,
      current: () => isOpen,
      load: _readBlock,
    );
    return cursor.readAt(position, requested);
  }

  Future<Uint8List> _readBlock(int offset, int length) async {
    final storage = _snapshot.storage!;
    final reader = _reader ??= await storage.file.openReader();
    if (!isOpen) throw const FormatException('attachment_expired');
    return storage.read(reader, offset, length, seek: true);
  }

  /// For size-checked image and clipboard consumers that need contiguous bytes.
  /// The read-only view is borrowed until the callback completes.
  Future<T> withBytes<T>(Future<T> Function(Uint8List) use) async {
    if (!isOpen) throw StateError('attachment_closed');
    _readers++;
    Uint8List? scratch;
    try {
      if (_snapshot.view case final memory?) {
        return await use(memory);
      }
      scratch = Uint8List(size);
      var offset = 0;
      await for (final block in blocks()) {
        scratch.setRange(offset, offset + block.length, block);
        offset += block.length;
      }
      if (!isOpen) throw StateError('attachment_closed');
      return await use(scratch.asUnmodifiableView());
    } finally {
      scratch?.fillRange(0, size, 0);
      _releaseReader();
    }
  }

  Future<void> close() => _closing ??= _dispose();

  Future<void> _dispose() async {
    final pending = _cursor?.close();
    _cursor = null;
    if (_readers != 0) await (_idle = Completer<void>()).future;
    _idle = null;
    if (pending != null) await pending;
    // A closed handle can remain in a widget or a completed transfer. It must
    // no longer retain the shared snapshot, its byte view or the file cursor.
    final snapshot = _snapshot;
    _owned = null;
    final reader = _reader;
    _reader = null;
    try {
      await reader?.close();
    } finally {
      await snapshot.release();
    }
  }
}

/// One ephemeral key per snapshot. No names, digests or key material on disk.
final class _EncryptedBlocks {
  _EncryptedBlocks(this.file, this._key);

  static final _cipher = Xchacha20.poly1305Aead();
  final AttachmentFile file;
  final SecretKey _key;
  int _offset = 0;

  static Future<_EncryptedBlocks> create() async {
    final key = await _cipher.newSecretKey();
    try {
      return _EncryptedBlocks(await AttachmentFile.create(), key);
    } catch (_) {
      key.destroy();
      rethrow;
    }
  }

  Uint8List _position(int offset) =>
      (ByteData(8)..setUint64(0, offset)).buffer.asUint8List();

  Future<void> append(Uint8List bytes, bool Function() current) async {
    if (!current()) throw const FormatException('attachment_expired');
    final box = await _cipher.encrypt(
      bytes,
      secretKey: _key,
      aad: _position(_offset),
    );
    if (!current()) throw const FormatException('attachment_expired');
    await file.append(box.concatenation());
    _offset += bytes.length;
  }

  Future<void> seal() => file.seal();

  Future<Uint8List> read(
    AttachmentReader reader,
    int offset,
    int length, {
    bool seek = false,
  }) async {
    final nonce = _cipher.nonceLength;
    final mac = _cipher.macAlgorithm.macLength;
    final overhead = nonce + mac;
    final data = await reader.read(
      length + overhead,
      position: seek
          ? offset + offset ~/ AttachmentContent.blockBytes * overhead
          : null,
    );
    final box = SecretBox.fromConcatenation(
      data,
      nonceLength: nonce,
      macLength: mac,
      copy: false,
    );
    final plain = await _cipher.decrypt(
      box,
      secretKey: _key,
      aad: _position(offset),
    );
    return plain is Uint8List ? plain : Uint8List.fromList(plain);
  }

  Future<void> close() async {
    _key.destroy();
    await file.close();
  }
}
