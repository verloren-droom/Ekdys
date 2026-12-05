import 'dart:async';
import 'dart:io';
import 'dart:math' as math;
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:file_selector/file_selector.dart';
import 'package:flutter/foundation.dart' show listEquals;
import 'package:flutter/services.dart' show MethodChannel;

import 'selected_file.dart';

const maxLocalImageBytes = 2 * 1024 * 1024;
const _maxImagePixels = 4 * 1024 * 1024;
const _maxSourceImageSide = 4096;

Future<Uint8List?> selectLocalImage({bool allowAnimation = false}) async {
  if (Platform.isAndroid) {
    return const MethodChannel('app.ekdys/client')
        .invokeMethod<Uint8List>('selectLocalImage', allowAnimation);
  }
  final file = await openFile(
    acceptedTypeGroups: [
      XTypeGroup(
        label: allowAnimation ? 'PNG / JPEG / GIF' : 'PNG / JPEG',
        extensions: ['png', 'jpg', 'jpeg', if (allowAnimation) 'gif'],
        mimeTypes: ['image/png', 'image/jpeg', if (allowAnimation) 'image/gif'],
        uniformTypeIdentifiers: [
          'public.png',
          'public.jpeg',
          if (allowAnimation) 'com.compuserve.gif',
        ],
      ),
    ],
  );
  if (file == null) return null;
  return readSelectedFile(
    file,
    limit: maxLocalImageBytes,
    error: 'local_image_size',
  );
}

enum LocalImageFormat {
  png([137, 80, 78, 71, 13, 10, 26, 10]),
  jpeg([255, 216, 255]),
  gif87a([71, 73, 70, 56, 55, 97], animated: true),
  gif89a([71, 73, 70, 56, 57, 97], animated: true);

  const LocalImageFormat(this.signature, {this.animated = false});
  final List<int> signature;
  final bool animated;

  bool matches(Uint8List bytes) =>
      bytes.length >= signature.length &&
      listEquals(bytes.sublist(0, signature.length), signature);
}

Future<T> withLocalImageCodec<T>(
  Uint8List bytes, {
  required int side,
  required Set<LocalImageFormat> formats,
  required FutureOr<T> Function(ui.Codec codec, int sourceSide) use,
  int maxAnimatedFrames = 1,
  int maxSourceSide = _maxSourceImageSide,
}) async {
  if (bytes.isEmpty || bytes.length > maxLocalImageBytes) {
    throw const FormatException('local_image_size');
  }
  final format = formats.where((format) => format.matches(bytes)).firstOrNull;
  if (format == null) {
    throw const FormatException('local_image_type');
  }
  final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
  ui.ImageDescriptor? descriptor;
  ui.Codec? codec;
  try {
    descriptor = await ui.ImageDescriptor.encoded(buffer);
    final pixels = descriptor.width * descriptor.height;
    if (descriptor.width < 1 || descriptor.height < 1) {
      throw const FormatException('local_image_type');
    }
    if (descriptor.width > maxSourceSide ||
        descriptor.height > maxSourceSide ||
        pixels > _maxImagePixels) {
      throw const FormatException('local_image_pixels');
    }
    final wide = descriptor.width >= descriptor.height;
    codec = await descriptor.instantiateCodec(
      targetWidth: wide ? side.clamp(1, descriptor.width) : null,
      targetHeight: wide ? null : side.clamp(1, descriptor.height),
    );
    if (codec.frameCount < 1 ||
        codec.frameCount > (format.animated ? maxAnimatedFrames : 1) ||
        codec.frameCount * pixels > 8 * _maxImagePixels) {
      throw const FormatException('local_image_animation');
    }
    return await use(codec, math.max(descriptor.width, descriptor.height));
  } finally {
    codec?.dispose();
    descriptor?.dispose();
    buffer.dispose();
  }
}

Future<({Uint8List bytes, ui.Image? thumbnail})> prepareAttachmentImage(
  Uint8List source,
  int maxBytes, {
  required LocalImageFormat sourceFormat,
}) async {
  if (source.length > maxBytes) {
    throw const FormatException('attachment_file_size');
  }
  final thumbnail = await tryAttachmentImagePreview(
    source,
    sourceFormat,
    side: 96,
  );
  return (bytes: Uint8List.fromList(source), thumbnail: thumbnail);
}

Future<ui.Image?> tryAttachmentImagePreview(
  Uint8List bytes,
  LocalImageFormat format, {
  int side = _maxSourceImageSide,
}) async {
  try {
    return await decodeAttachmentImage(bytes, format, side: side);
  } on FormatException catch (error) {
    if (error.message != 'local_image_pixels') rethrow;
    // The encoded original fits the transfer budget. It can be sent and saved
    // even when decoding its pixels would exceed the local preview budget.
    return null;
  }
}

Future<ui.Image> decodeAttachmentImage(
  Uint8List bytes,
  LocalImageFormat format, {
  int side = _maxSourceImageSide,
}) => withLocalImageCodec(
  bytes,
  side: side,
  formats: {format},
  use: (codec, _) async => (await codec.getNextFrame()).image,
);
