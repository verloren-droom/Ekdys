import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_surface.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

Future<void> main() async {
  final binding = WidgetsFlutterBinding.ensureInitialized();
  FlutterError.onError = (details) {
    FlutterError.presentError(details);
    exit(1);
  };
  final surface = ValueNotifier<Widget>(const SizedBox.expand());
  runApp(
    ValueListenableBuilder(
      valueListenable: surface,
      builder: (_, child, _) => child,
    ),
  );

  Future<void> verify(String suffix, LocalMediaFormat format) async {
    final file = File('../../tests/fixtures/media/playback.$suffix');
    final content = AttachmentContent.memory(await file.readAsBytes());
    try {
      final media = await openLocalMedia(content, format);
      final connected = Completer<MethodChannel?>();
      surface.value = MediaSurface(
        media: media,
        onConnected: connected.complete,
      );
      final player = await connected.future;
      if (player == null) throw StateError('Missing $suffix player');

      Future<Map<String, Object?>> command(String name, [int? target]) async {
        final state = await player.invokeMapMethod<String, Object?>(
          name,
          target,
        );
        if (state == null || state['status'] == 'failed') {
          throw StateError('$suffix player failed on $name');
        }
        return state;
      }

      var state = await command('state');
      while (state['status'] == 'loading') {
        await binding.endOfFrame;
        state = await command('state');
      }
      final duration = state['duration'] as int;
      if (duration <= 0 || state['playing'] != false) {
        throw StateError('Invalid initial $suffix state');
      }
      final midpoint = duration ~/ 2;
      if ((await command('seek', midpoint))['position'] != midpoint ||
          (await command('play'))['playing'] != true) {
        throw StateError('$suffix seek or play failed');
      }
      do {
        await binding.endOfFrame;
        state = await command('state');
      } while ((state['position'] as int) <= midpoint);
      if ((await command('pause'))['playing'] != false) {
        throw StateError('$suffix pause failed');
      }
      surface.value = const SizedBox.expand();
      await binding.endOfFrame;
      try {
        await command('state');
        throw StateError('The $suffix player survived disposal');
      } on MissingPluginException {
        stdout.writeln('Verified $suffix playback and disposal');
      }
    } finally {
      await content.close();
    }
  }

  try {
    await binding.waitUntilFirstFrameRasterized;
    await verify('m4a', LocalMediaFormat.audio);
    await verify('mp4', LocalMediaFormat.video);
    await stdout.flush();
    await const MethodChannel('app.ekdys/desktop').invokeMethod<void>('quit');
  } catch (error, stack) {
    stderr.writeln('$error\n$stack');
    exit(1);
  }
}
