import 'dart:io';
import 'dart:typed_data';

/// One private ciphertext file. Keys and plaintext stay with the snapshot.
final class AttachmentFile {
  AttachmentFile._(this._file, this._writer);

  final File _file;
  RandomAccessFile? _writer;

  static Future<AttachmentFile> create() async {
    final directory = await Directory.systemTemp.createTemp(
      'ekdys-attachment-',
    );
    try {
      final file = File.fromUri(directory.uri.resolve('blocks'));
      await file.create(exclusive: true);
      return AttachmentFile._(
        file,
        await file.open(mode: FileMode.writeOnlyAppend),
      );
    } catch (_) {
      await _remove(directory);
      rethrow;
    }
  }

  Future<void> append(Uint8List ciphertext) => _writer!.writeFrom(ciphertext);

  Future<void> seal() async {
    final writer = _writer;
    _writer = null;
    await writer?.close();
  }

  Future<AttachmentReader> openReader() async {
    try {
      return AttachmentReader._(await _file.open());
    } on FileSystemException {
      throw const FormatException('attachment_incomplete');
    }
  }

  Future<void> close() async {
    try {
      await seal();
    } finally {
      await _remove(_file.parent);
    }
  }

  static Future<void> _remove(Directory directory) async {
    try {
      await directory.delete(recursive: true);
    } on PathNotFoundException {
      // The OS can evict the temporary directory before the last handle closes.
    }
  }
}

/// A private cursor for a sequential stream or a handle's serialized seeks.
final class AttachmentReader {
  AttachmentReader._(this._input);
  final RandomAccessFile _input;

  Future<Uint8List> read(int length, {int? position}) async {
    try {
      if (position != null) await _input.setPosition(position);
      final first = await _input.read(length);
      if (first.length == length) return first;
      // Only a short read needs an assembly buffer.
      final bytes = Uint8List(length)..setRange(0, first.length, first);
      var offset = first.length;
      while (offset < length) {
        final count = await _input.readInto(bytes, offset);
        if (count == 0) throw const FormatException('attachment_incomplete');
        offset += count;
      }
      return bytes;
    } on FileSystemException {
      throw const FormatException('attachment_incomplete');
    }
  }

  Future<void> close() => _input.close();
}
