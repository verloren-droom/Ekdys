import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:flutter_test/flutter_test.dart';

Future<LocalMedia> validateLocalMedia(
  Uint8List bytes,
  LocalMediaFormat format,
) => openLocalMedia(AttachmentContent.memory(bytes), format);

void main() {
  for (final format in LocalMediaFormat.values) {
    final suffix = format == LocalMediaFormat.video ? 'mp4' : 'm4a';
    test(
      'accepts long $suffix timelines and checks both time headers',
      () async {
        final bytes = File('../../tests/fixtures/media/playback.$suffix')
            .readAsBytesSync();
        final labels = latin1.decode(bytes);
        final data = ByteData.sublistView(bytes);
        for (final type in ['mvhd', 'mdhd']) {
          final start = labels.indexOf(type) + 4;
          expect(start, greaterThan(3));
          data.setUint32(start + 12, 1000);
          data.setUint32(start + 16, 7200000);
          await validateLocalMedia(bytes, format);
          for (final invalid in [0, 0xffffffff]) {
            data.setUint32(start + 16, invalid);
            await expectLater(
              () => validateLocalMedia(bytes, format),
              throwsFormatException,
            );
          }
          data.setUint32(start + 16, 7200000);
          data.setUint32(start + 12, 0);
          await expectLater(
            () => validateLocalMedia(bytes, format),
            throwsFormatException,
          );
          data.setUint32(start + 12, 1000);
        }
        if (format == LocalMediaFormat.video) {
          final entry = labels.lastIndexOf('avc1') + 4;
          data.setUint16(entry + 24, 3840);
          data.setUint16(entry + 26, 2160);
          expect((await validateLocalMedia(bytes, format)).aspectRatio, 16 / 9);
        }
        final media = await validateLocalMedia(bytes, format);
        expect(media.hasAudio, format == LocalMediaFormat.audio);
        await media.content.close();
        expect(bytes, everyElement(0));
      },
    );
  }

  test('reads the full 64-bit movie duration in version 1', () async {
    final bytes = File('../../tests/fixtures/media/playback.mp4')
        .readAsBytesSync();
    final start = latin1.decode(bytes).indexOf('mvhd') + 4;
    final data = ByteData.sublistView(bytes);
    data.setUint8(start, 1);
    data.setUint32(start + 20, 90000);
    data.setUint64(start + 24, 0x100000000);
    await validateLocalMedia(bytes, LocalMediaFormat.video);
    for (final invalid in [0, 0xffffffffffffffff]) {
      data.setUint64(start + 24, invalid);
      await expectLater(
        () => validateLocalMedia(bytes, LocalMediaFormat.video),
        throwsFormatException,
      );
    }
  });

  test('media preview admits bounded self-contained audio and video', () async {
    final video = File('../../tests/fixtures/media/playback.mp4')
        .readAsBytesSync();
    final audio = File('../../tests/fixtures/media/playback.m4a')
        .readAsBytesSync();
    await validateLocalMedia(video, LocalMediaFormat.video);
    await validateLocalMedia(audio, LocalMediaFormat.audio);
    await expectLater(
      () => validateLocalMedia(video, LocalMediaFormat.audio),
      throwsFormatException,
    );
    await expectLater(
      () => validateLocalMedia(audio, LocalMediaFormat.video),
      throwsFormatException,
    );
    await expectLater(
      () => validateLocalMedia(
        Uint8List.sublistView(video, 0, 40),
        LocalMediaFormat.video,
      ),
      throwsFormatException,
    );
    final forged = Uint8List.fromList(video);
    final reference = latin1.decode(forged).indexOf('url ');
    expect(reference, greaterThan(0));
    forged[reference + 7] = 0;
    await expectLater(
      () => validateLocalMedia(forged, LocalMediaFormat.video),
      throwsFormatException,
    );
  });
}
