import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import 'package:ekdys_client/local_media.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  test('media preview admits bounded self-contained audio and video', () {
    final video = File('../../tests/fixtures/media/playback.mp4')
        .readAsBytesSync();
    final audio = File('../../tests/fixtures/media/playback.m4a')
        .readAsBytesSync();
    validateLocalMedia(video, LocalMediaFormat.video);
    validateLocalMedia(audio, LocalMediaFormat.audio);
    expect(
      () => validateLocalMedia(video, LocalMediaFormat.audio),
      throwsFormatException,
    );
    expect(
      () => validateLocalMedia(audio, LocalMediaFormat.video),
      throwsFormatException,
    );
    expect(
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
    expect(
      () => validateLocalMedia(forged, LocalMediaFormat.video),
      throwsFormatException,
    );
  });
}
