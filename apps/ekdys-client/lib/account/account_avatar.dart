import 'dart:math' as math;
import 'dart:ui' as ui;

import 'package:flutter/services.dart';

import '../local_image.dart';

const _avatarSide = 64;
const _pixelBytes = _avatarSide * _avatarSide * 4;
const _frameBytes = 2 + _pixelBytes;
const _maxAvatarFrames = 7;

Future<Uint8List?> selectAccountAvatar() =>
    selectLocalImage(allowAnimation: true);

Future<T> _withAvatarCodec<T>(
  Uint8List bytes,
  Future<T> Function(ui.Codec) use,
) => withLocalImageCodec(
  bytes,
  side: 512,
  formats: const {
    LocalImageFormat.png,
    LocalImageFormat.jpeg,
    LocalImageFormat.gif87a,
    LocalImageFormat.gif89a,
  },
  maxAnimatedFrames: 120,
  use: (codec, _) => use(codec),
);

Future<ui.Image> avatarCropPreview(Uint8List bytes) => _withAvatarCodec(
  bytes,
  (codec) async => (await codec.getNextFrame()).image,
);

/// An offset from the center, normalized to the available travel on each axis.
final class AvatarCrop {
  const AvatarCrop({this.zoom = 1, this.position = ui.Offset.zero});
  final double zoom;
  final ui.Offset position;

  ui.Rect source(ui.Image image) {
    final side = math.min(image.width, image.height) / zoom;
    return ui.Rect.fromLTWH(
      (image.width - side) * (1 + position.dx) / 2,
      (image.height - side) * (1 + position.dy) / 2,
      side,
      side,
    );
  }

  AvatarCrop move(ui.Image image, double viewport, ui.Offset delta) {
    final side = source(image).width;
    double axis(double offset, double drag, double length) => length > side
        ? (offset - drag * 2 * side / (viewport * (length - side))).clamp(
            -1.0,
            1.0,
          )
        : 0;
    return AvatarCrop(
      zoom: zoom,
      position: ui.Offset(
        axis(position.dx, delta.dx, image.width.toDouble()),
        axis(position.dy, delta.dy, image.height.toDouble()),
      ),
    );
  }
}

/// The wire format is a bounded series of delay (u16 big-endian) and RGBA frames.
Future<Uint8List> renderAccountAvatar(Uint8List bytes, AvatarCrop crop) =>
    _withAvatarCodec(bytes, (codec) async {
      final frames = math.min(codec.frameCount, _maxAvatarFrames);
      final output = Uint8List(frames * _frameBytes);
      final durations = ByteData.sublistView(output);
      var previous = -1;
      for (var i = 0; i < codec.frameCount; i++) {
        final index = i * frames ~/ codec.frameCount;
        final offset = index * _frameBytes;
        final frame = await codec.getNextFrame();
        try {
          final delay = frame.duration == Duration.zero
              ? 100
              : frame.duration.inMilliseconds.clamp(40, 10000);
          durations.setUint16(
            offset,
            (durations.getUint16(offset) + delay).clamp(40, 10000),
          );
          if (index != previous) {
            await _renderFrame(frame.image, crop, output, offset + 2);
            previous = index;
          }
        } finally {
          frame.image.dispose();
        }
      }
      return output;
    });

Future<void> _renderFrame(
  ui.Image image,
  AvatarCrop crop,
  Uint8List output,
  int offset,
) async {
  const side = _avatarSide * 1.0;
  const bounds = ui.Rect.fromLTWH(0, 0, side, side);
  final recorder = ui.PictureRecorder();
  ui.Canvas(recorder)
    ..clipPath(ui.Path()..addOval(bounds), doAntiAlias: true)
    ..drawImageRect(
      image,
      crop.source(image),
      bounds,
      ui.Paint()..filterQuality = ui.FilterQuality.medium,
    );
  final picture = recorder.endRecording();
  try {
    final thumbnail = await picture.toImage(_avatarSide, _avatarSide);
    try {
      final data = await thumbnail.toByteData(
        format: ui.ImageByteFormat.rawRgba,
      );
      if (data == null || data.lengthInBytes != _pixelBytes) {
        throw const FormatException('avatar_size');
      }
      output.setRange(
        offset,
        offset + _pixelBytes,
        data.buffer.asUint8List(data.offsetInBytes, _pixelBytes),
      );
    } finally {
      thumbnail.dispose();
    }
  } finally {
    picture.dispose();
  }
}

typedef AvatarFrame = ({ui.Image image, Duration duration});

/// Decoded frames are owned by the account connection and shared by its views.
final class AccountAvatarImage {
  AccountAvatarImage._(this.frames);
  final List<AvatarFrame> frames;

  static bool validLength(int bytes) =>
      bytes >= _frameBytes &&
      bytes <= _frameBytes * _maxAvatarFrames &&
      bytes % _frameBytes == 0;

  static void validate(Uint8List bytes) {
    if (!validLength(bytes.length)) {
      throw const FormatException('avatar_size');
    }
    final data = ByteData.sublistView(bytes);
    for (var offset = 0; offset < bytes.length; offset += _frameBytes) {
      final duration = data.getUint16(offset);
      if (duration < 40 || duration > 10000) {
        throw const FormatException('avatar_duration');
      }
    }
  }

  static Future<AccountAvatarImage> decode(Uint8List bytes) async {
    validate(bytes);
    final data = ByteData.sublistView(bytes);
    final frames = <AvatarFrame>[];
    try {
      for (var offset = 0; offset < bytes.length; offset += _frameBytes) {
        frames.add((
          image: await _decodePixels(
            Uint8List.sublistView(bytes, offset + 2, offset + _frameBytes),
          ),
          duration: Duration(milliseconds: data.getUint16(offset)),
        ));
      }
      return AccountAvatarImage._(List.unmodifiable(frames));
    } on Object {
      for (final frame in frames) {
        frame.image.dispose();
      }
      rethrow;
    }
  }

  void dispose() {
    for (final frame in frames) {
      frame.image.dispose();
    }
  }
}

Future<ui.Image> _decodePixels(Uint8List bytes) async {
  final buffer = await ui.ImmutableBuffer.fromUint8List(bytes);
  try {
    final descriptor = ui.ImageDescriptor.raw(
      buffer,
      width: _avatarSide,
      height: _avatarSide,
      pixelFormat: ui.PixelFormat.rgba8888,
    );
    try {
      final codec = await descriptor.instantiateCodec();
      try {
        return (await codec.getNextFrame()).image;
      } finally {
        codec.dispose();
      }
    } finally {
      descriptor.dispose();
    }
  } finally {
    buffer.dispose();
  }
}
