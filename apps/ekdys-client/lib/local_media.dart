import 'dart:typed_data';

import 'bridge/plugin_attachments.dart';

enum LocalMediaFormat { audio, video }

LocalMediaFormat? attachmentMediaFormat(String name) =>
    switch (name.split('.').last.toLowerCase()) {
      'm4a' => LocalMediaFormat.audio,
      'mp4' => LocalMediaFormat.video,
      _ => null,
    };

typedef _Box = ({String type, int start, int end});

/// Check the subset of ISO base media accepted by the in-memory player.
/// Self-contained references keep the decoder from opening other resources.
void validateLocalMedia(Uint8List bytes, LocalMediaFormat format) {
  Never invalid() => throw const FormatException('attachment_media_invalid');
  if (bytes.length > maxPluginAttachmentBytes) invalid();
  final data = ByteData.sublistView(bytes);
  String fourcc(int offset) =>
      String.fromCharCodes(bytes.sublist(offset, offset + 4));
  Iterable<_Box> boxes(int start, int end) sync* {
    while (start < end) {
      if (end - start < 8) invalid();
      final size = data.getUint32(start);
      if (size < 8 || size > end - start) invalid();
      yield (type: fourcc(start + 4), start: start + 8, end: start + size);
      start += size;
    }
  }

  _Box only(Iterable<_Box> source, String type) {
    final matches = source.where((box) => box.type == type).toList();
    return matches.length == 1 ? matches.single : invalid();
  }

  Iterable<_Box> children(_Box box) => boxes(box.start, box.end);
  void checkDuration(_Box box) {
    final start = box.start;
    if (box.end - start < 20) invalid();
    final version = data.getUint8(start);
    final int scale;
    final int duration;
    if (version == 0) {
      scale = data.getUint32(start + 12);
      duration = data.getUint32(start + 16);
    } else {
      if (version != 1 || box.end - start < 32) invalid();
      scale = data.getUint32(start + 20);
      if (data.getUint32(start + 24) != 0) invalid();
      duration = data.getUint32(start + 28);
    }
    if (scale == 0 || duration == 0 || duration > scale * 30) invalid();
  }

  final top = boxes(0, bytes.length).toList();
  if (top.isEmpty ||
      top.first.type != 'ftyp' ||
      top.any(
        (box) => !const {
          'ftyp',
          'mdat',
          'moov',
          'free',
          'skip',
          'wide',
        }.contains(box.type),
      )) {
    invalid();
  }
  final ftyp = only(top, 'ftyp');
  if (ftyp.end - ftyp.start < 8 ||
      ftyp.end % 4 != 0 ||
      ftyp.end > attachmentPartBytes) {
    invalid();
  }
  final allowedBrands = format == LocalMediaFormat.video
      ? const {'isom', 'iso2', 'mp41', 'mp42', 'avc1'}
      : const {'M4A ', 'isom', 'mp42'};
  var brandAllowed = allowedBrands.contains(fourcc(ftyp.start));
  for (var offset = ftyp.start + 8; offset + 4 <= ftyp.end; offset += 4) {
    brandAllowed |= allowedBrands.contains(fourcc(offset));
  }
  if (!brandAllowed ||
      !top.any((box) => box.type == 'mdat' && box.end > box.start)) {
    invalid();
  }
  final movie = children(only(top, 'moov')).toList();
  if (movie.any(
    (box) => !const {
      'mvhd',
      'trak',
      'udta',
      'meta',
      'free',
      'skip',
    }.contains(box.type),
  )) {
    invalid();
  }
  checkDuration(only(movie, 'mvhd'));
  final tracks = movie.where((box) => box.type == 'trak');
  final types = <String>{};
  for (final track in tracks) {
    final media = children(only(children(track), 'mdia')).toList();
    checkDuration(only(media, 'mdhd'));
    final handler = only(media, 'hdlr');
    if (handler.end - handler.start < 12) invalid();
    final type = fourcc(handler.start + 8);
    if (!const {'vide', 'soun'}.contains(type) || !types.add(type)) invalid();
    final info = children(only(media, 'minf')).toList();
    final references = only(children(only(info, 'dinf')), 'dref');
    if (references.end - references.start < 8 ||
        data.getUint32(references.start) != 0 ||
        data.getUint32(references.start + 4) != 1) {
      invalid();
    }
    final url = only(boxes(references.start + 8, references.end), 'url ');
    if (url.start + 4 != url.end ||
        url.end != references.end ||
        url.start != references.start + 16 ||
        data.getUint32(url.start) != 1) {
      invalid();
    }
    final descriptions = only(children(only(info, 'stbl')), 'stsd');
    if (descriptions.end - descriptions.start < 8 ||
        data.getUint32(descriptions.start + 4) != 1) {
      invalid();
    }
    final samples = boxes(descriptions.start + 8, descriptions.end).toList();
    if (samples.length != 1) invalid();
    final sample = samples.single;
    if (sample.end - sample.start < 8 ||
        data.getUint16(sample.start + 6) != 1) {
      invalid();
    }
    if (type == 'vide') {
      if (sample.type != 'avc1' || sample.end - sample.start < 28) invalid();
      final width = data.getUint16(sample.start + 24);
      final height = data.getUint16(sample.start + 26);
      if (width == 0 ||
          height == 0 ||
          width > 1280 ||
          height > 1280 ||
          (width > 720 && height > 720)) {
        invalid();
      }
    } else if (sample.type != 'mp4a') {
      invalid();
    }
  }
  if (format == LocalMediaFormat.video
      ? !types.contains('vide')
      : types.length != 1 || !types.contains('soun')) {
    invalid();
  }
}
