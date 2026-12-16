import 'dart:typed_data';

import 'attachment_content.dart';

enum LocalMediaFormat { audio, video }

/// Parsed metadata borrows the caller's attachment for playback.
final class LocalMedia {
  const LocalMedia._(this.content, this.hasAudio, this.aspectRatio);

  final AttachmentContent content;
  final bool hasAudio;
  final double? aspectRatio;
}

LocalMediaFormat? attachmentMediaFormat(String name) =>
    switch (name.split('.').last.toLowerCase()) {
      'm4a' => LocalMediaFormat.audio,
      'mp4' => LocalMediaFormat.video,
      _ => null,
    };

typedef _Box = ({String type, int start, int end});

Never _invalid() => throw const FormatException('attachment_media_invalid');

/// Inspect container headers only. Skip media payloads and sample tables by
/// offset so a seek never requires decoding the preceding blocks.
final class _MediaHeaders {
  _MediaHeaders(this.source);
  final AttachmentContent source;

  Future<ByteData> read(int offset, int length) async {
    final data = await source.readAt(offset, length);
    if (data.length == length) return ByteData.sublistView(data);
    if (length > source.size - offset) _invalid();
    final tail = await source.readAt(
      offset + data.length,
      length - data.length,
    );
    if (data.length + tail.length != length) _invalid();
    return ByteData.sublistView(Uint8List.fromList([...data, ...tail]));
  }

  Stream<_Box> boxes(int start, int end) async* {
    while (start < end) {
      if (end - start < 8) _invalid();
      final header = await read(start, 8);
      final type = String.fromCharCodes(
        header.buffer.asUint8List(header.offsetInBytes + 4, 4),
      );
      var size = header.getUint32(0);
      var headerLength = 8;
      if (size == 1) {
        if (end - start < 16) _invalid();
        size = (await read(start + 8, 8)).getUint64(0);
        headerLength = 16;
      }
      if (size < headerLength || size > end - start) _invalid();
      yield (type: type, start: start + headerLength, end: start + size);
      start += size;
    }
  }

  Future<_Box> only(_Box parent, String type) async {
    _Box? match;
    await for (final child in boxes(parent.start, parent.end)) {
      if (child.type != type) continue;
      if (match != null) _invalid();
      match = child;
    }
    return match ?? _invalid();
  }

  Future<ByteData> prefix(_Box box, int length) {
    if (box.end - box.start < length) _invalid();
    return read(box.start, length);
  }

  Future<void> duration(_Box box) async {
    final header = await prefix(box, 20);
    final version = header.getUint8(0);
    if (version == 0) {
      final ticks = header.getUint32(16);
      if (header.getUint32(12) == 0 || ticks == 0 || ticks == 0xffffffff) {
        _invalid();
      }
      return;
    }
    if (version != 1) _invalid();
    final extended = await prefix(box, 32);
    final ticks = extended.getUint64(24);
    if (extended.getUint32(20) == 0 ||
        ticks == 0 ||
        ticks == 0xffffffffffffffff) {
      _invalid();
    }
  }

  Future<void> brands(_Box box, LocalMediaFormat format) async {
    if (box.end > attachmentPartBytes ||
        box.end % 4 != 0 ||
        box.end - box.start < 8) {
      _invalid();
    }
    final data = await prefix(box, box.end - box.start);
    final allowed = format == LocalMediaFormat.video
        ? const {'isom', 'iso2', 'mp41', 'mp42', 'avc1'}
        : const {'M4A ', 'isom', 'mp42'};
    for (var i = 0; i < data.lengthInBytes; i += 4) {
      if (i == 4) continue;
      final brand = String.fromCharCodes(
        data.buffer.asUint8List(data.offsetInBytes + i, 4),
      );
      if (allowed.contains(brand)) return;
    }
    _invalid();
  }

  Future<double?> track(_Box track) async {
    final media = await only(track, 'mdia');
    await duration(await only(media, 'mdhd'));
    final handler = await prefix(await only(media, 'hdlr'), 12);
    final type = String.fromCharCodes(
      handler.buffer.asUint8List(handler.offsetInBytes + 8, 4),
    );
    if (type != 'vide' && type != 'soun') _invalid();
    final info = await only(media, 'minf');
    final refs = await only(await only(info, 'dinf'), 'dref');
    final ref = await prefix(refs, 20);
    if (refs.end - refs.start != 20 ||
        ref.getUint32(0) != 0 ||
        ref.getUint32(4) != 1 ||
        ref.getUint32(8) != 12 ||
        ref.getUint32(12) != 0x75726c20 ||
        ref.getUint32(16) != 1) {
      _invalid(); // Exactly one self-contained 'url ' entry.
    }
    final descriptions = await only(await only(info, 'stbl'), 'stsd');
    final entries = await prefix(descriptions, 8);
    if (entries.getUint32(4) != 1) _invalid();
    final samples = boxes(descriptions.start + 8, descriptions.end);
    _Box? sample;
    await for (final entry in samples) {
      if (sample != null) _invalid();
      sample = entry;
    }
    if (sample == null || sample.type != (type == 'vide' ? 'avc1' : 'mp4a')) {
      _invalid();
    }
    final data = await prefix(sample, type == 'vide' ? 28 : 8);
    if (data.getUint16(6) != 1) _invalid();
    if (type == 'soun') return null;
    final width = data.getUint16(24);
    final height = data.getUint16(26);
    if (width == 0 || height == 0) _invalid();
    return width / height;
  }
}

Future<LocalMedia> openLocalMedia(
  AttachmentContent source,
  LocalMediaFormat format,
) async {
  final headers = _MediaHeaders(source);
  _Box? movie;
  var branded = false;
  var payload = false;
  await for (final box in headers.boxes(0, source.size)) {
    if (!branded && box.type != 'ftyp') _invalid();
    switch (box.type) {
      case 'ftyp':
        if (branded) _invalid();
        await headers.brands(box, format);
        branded = true;
      case 'mdat':
        payload |= box.end > box.start;
      case 'moov':
        if (movie != null) _invalid();
        movie = box;
      case 'free' || 'skip' || 'wide':
        break;
      default:
        _invalid();
    }
  }
  if (movie == null || !payload) _invalid();
  double? aspectRatio;
  var audio = false;
  var timed = false;
  await for (final box in headers.boxes(movie.start, movie.end)) {
    switch (box.type) {
      case 'mvhd':
        if (timed) _invalid();
        await headers.duration(box);
        timed = true;
      case 'trak':
        final ratio = await headers.track(box);
        if (ratio == null) {
          if (audio) _invalid();
          audio = true;
        } else {
          if (aspectRatio != null) _invalid();
          aspectRatio = ratio;
        }
      case 'udta' || 'meta' || 'free' || 'skip':
        break;
      default:
        _invalid();
    }
  }
  if (!timed ||
      (format == LocalMediaFormat.video
          ? aspectRatio == null
          : !audio || aspectRatio != null)) {
    _invalid();
  }
  return LocalMedia._(source, audio, aspectRatio);
}
