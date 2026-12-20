import 'dart:async';
import 'dart:ffi';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/platform/media_player.dart';
import 'package:ekdys_client/platform/media_surface.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

bool _noWindowsAudioOutput() {
  if (!Platform.isWindows) return false;
  final library = DynamicLibrary.open('winmm.dll');
  try {
    final devices = library.lookupFunction<Uint32 Function(), int Function()>(
      'waveOutGetNumDevs',
    );
    return devices() == 0;
  } finally {
    library.close();
  }
}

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

  Future<void> verify(
    String suffix,
    LocalMediaFormat format, {
    bool closeEarly = false,
  }) async {
    final file = File('../../tests/fixtures/media/playback.$suffix');
    final bytes = await file.readAsBytes();
    final content = AttachmentContent.memory(bytes);
    final noOutput =
        format == LocalMediaFormat.audio && _noWindowsAudioOutput();
    try {
      final media = await openLocalMedia(content, format);
      final connected = Completer<MediaPlayback?>();
      surface.value = MediaSurface(
        media: media,
        onConnected: (channel) {
          if (!connected.isCompleted) connected.complete(channel);
        },
      );
      final player = await connected.future;
      if (player == null) throw StateError('Missing $suffix player');

      Future<void> disconnect() async {
        surface.value = const SizedBox.expand();
        await binding.endOfFrame;
        // Probe the actual host independently of the Dart player's closed flag.
        final channel = MethodChannel(
          (player as NativeMediaPlayer).channelName,
        );
        try {
          await channel.invokeMethod<Object>('state');
          throw StateError('The $suffix player survived disposal');
        } on MissingPluginException {
          // The host removed its handler.
        }
        if (bytes.every((value) => value == 0)) {
          throw StateError('The player released the borrowed attachment');
        }
      }

      if (closeEarly) {
        await disconnect();
        return;
      }

      Future<PlaybackState> command(
        PlaybackCommand action, [
        int? target,
      ]) async {
        var state = await player.request(action, target);
        while (state == null) {
          await binding.endOfFrame;
          state = await player.request(PlaybackCommand.state);
        }
        return state;
      }

      PlaybackState state;
      try {
        state = await command(PlaybackCommand.state);
      } on PlaybackFailure catch (error) {
        // MF_E_CANNOT_CREATE_SINK is expected before playback only on an
        // endpoint-free Windows host. CI also decodes AAC to PCM separately.
        if (!noOutput || error.code?.toUnsigned(32) != 0xc00d36fa) rethrow;
        await disconnect();
        stdout.writeln(
          'Verified missing Windows audio endpoint and disposal. Audio output untested.',
        );
        return;
      }
      if (state.duration <= 0 || state.playing) {
        throw StateError('Invalid initial $suffix state');
      }
      final midpoint = state.duration ~/ 2;
      if ((await command(PlaybackCommand.seek, midpoint)).position !=
              midpoint ||
          !(await command(PlaybackCommand.play)).playing) {
        throw StateError('$suffix seek or play failed');
      }
      do {
        await binding.endOfFrame;
        state = await command(PlaybackCommand.state);
      } while (state.position <= midpoint);
      if ((await command(PlaybackCommand.pause)).playing) {
        throw StateError('$suffix pause failed');
      }
      await disconnect();
      stdout.writeln('Verified $suffix playback and disposal');
    } finally {
      if (surface.value is MediaSurface) {
        surface.value = const SizedBox.expand();
        await binding.endOfFrame;
      }
      await content.close();
      if (bytes.any((value) => value != 0)) {
        throw StateError('The $suffix attachment survived its final owner');
      }
    }
  }

  try {
    await binding.waitUntilFirstFrameRasterized;
    for (final early in [true, false]) {
      await verify('m4a', LocalMediaFormat.audio, closeEarly: early);
      await verify('mp4', LocalMediaFormat.video, closeEarly: early);
    }
    await stdout.flush();
    await const MethodChannel('app.ekdys/desktop').invokeMethod<void>('quit');
  } catch (error, stack) {
    stderr.writeln('$error\n$stack');
    exit(1);
  }
}
