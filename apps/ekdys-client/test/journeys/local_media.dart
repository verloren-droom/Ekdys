import 'dart:async';
import 'dart:ffi';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/platform/cli_launcher.dart';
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
  var failed = false;
  Completer<MediaPlayback?>? connecting;
  FlutterError.onError = (details) {
    FlutterError.presentError(details);
    // Let the attachment and process owners finish their cleanup before exit.
    failed = true;
    if (connecting case final waiting? when !waiting.isCompleted) {
      waiting.complete(null);
    }
  };
  final surface = ValueNotifier<Widget>(const SizedBox.expand());
  runApp(
    ValueListenableBuilder(
      valueListenable: surface,
      // Keep a first frame on screen while the audio-only probe has no texture.
      builder: (_, child, _) =>
          ColoredBox(color: const Color(0xff343434), child: child),
    ),
  );

  Future<void> verify(
    CliConnection runtime,
    String suffix,
    LocalMediaFormat format, {
    bool closeEarly = false,
  }) async {
    final file = File('../../tests/fixtures/media/playback.$suffix');
    final bytes = await file.readAsBytes();
    final content = AttachmentContent.memory(bytes);
    try {
      final media = await runtime.inspectMedia(
        content,
        format,
        upload: false,
        current: () => !failed,
      );
      final audioOnly = format == LocalMediaFormat.audio;
      if (!identical(media.content, content) ||
          media.hasAudio != audioOnly ||
          media.aspectRatio != (audioOnly ? null : 16 / 9)) {
        throw StateError('Invalid $suffix host metadata');
      }
      final noOutput = audioOnly && _noWindowsAudioOutput();
      final connected = connecting = Completer<MediaPlayback?>();
      surface.value = MediaSurface(
        media: media,
        onConnected: (channel) {
          if (!connected.isCompleted) connected.complete(channel);
        },
      );
      final player = await connected.future;
      connecting = null;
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
          if (failed) throw StateError('Failed to load $suffix');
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
        if (failed) throw StateError('Failed to play $suffix');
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
    final cli = await CliLauncher.discover();
    final library = await Directory.systemTemp.createTemp('ekdys-media-');
    final runtime = CliConnection(
      // The CLI creates its private child with platform-specific permissions.
      pluginDirectory: Directory.fromUri(
        library.absolute.uri.resolve('plugin-library'),
      ).path,
      launcher: cli.launcher,
      executable: cli.executable,
      verifyInstalledExecutable: true,
    );
    try {
      await runtime.connect(cli.executable);
      if (runtime.status != RuntimeStatus.ready) {
        throw StateError(runtime.error ?? 'gui_runtime_unavailable');
      }
      for (final early in [true, false]) {
        await verify(runtime, 'm4a', LocalMediaFormat.audio, closeEarly: early);
        await verify(runtime, 'mp4', LocalMediaFormat.video, closeEarly: early);
      }
    } finally {
      try {
        await runtime.close();
        if (runtime.status != RuntimeStatus.disconnected) {
          throw StateError(runtime.error ?? 'gui_cleanup_failed');
        }
      } finally {
        runtime.dispose();
        await library.delete(recursive: true);
      }
    }
    if (failed) throw StateError('Media journey failed');
    await stdout.flush();
    await const MethodChannel('app.ekdys/desktop').invokeMethod<void>('quit');
  } catch (error, stack) {
    stderr.writeln('$error\n$stack');
    exit(1);
  }
}
