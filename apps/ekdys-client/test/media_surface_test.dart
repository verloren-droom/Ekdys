import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/cli_error.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/media_source.dart';
import 'package:ekdys_client/platform/media_player.dart';
import 'package:ekdys_client/platform/media_surface.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/workspace/plugin_attachment_dialog.dart';
import 'package:ekdys_client/widgets/workspace/plugin_media_preview.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

final _strings = ClientStrings.resolve(const Locale('en'));

AttachmentContent _audioContent() {
  final data = File('../../tests/fixtures/media/playback.m4a')
      .readAsBytesSync();
  final content = AttachmentContent.memory(data);
  addTearDown(() async {
    if (content.isOpen) await content.close();
  });
  return content;
}

LocalMedia _audio([AttachmentContent? content]) =>
    LocalMedia(content ?? _audioContent(), hasAudio: true);

final class _Source implements MediaSource {
  @override
  final size = 10;
  @override
  final blockSize = 4;
  @override
  bool isOpen = true;
  final reads = <(int, int)>[];
  final buffers = <Uint8List>[];
  Completer<Uint8List>? pending;

  @override
  Future<Uint8List> readAt(int position, int requested) {
    reads.add((position, requested));
    if (pending case final read?) return read.future;
    if (requested > blockSize) throw RangeError('oversized read');
    final bytes = Uint8List(requested)..fillRange(0, requested, 7);
    buffers.add(bytes);
    return Future.value(bytes);
  }
}

class _Host {
  _Host(this.messenger) {
    messenger.setMockMethodCallHandler(_creation, _create);
    addTearDown(() {
      messenger.setMockMethodCallHandler(_creation, null);
      for (final channel in players.values) {
        messenger.setMockMethodCallHandler(channel, null);
      }
    });
  }

  static const _type = 'app.ekdys/media';
  static final _desktop = Platform.isLinux || Platform.isWindows;
  static final _creation = _desktop
      ? const MethodChannel(_type)
      : SystemChannels.platform_views;
  final TestDefaultBinaryMessenger messenger;
  final players = <int, MethodChannel>{};
  final commands = <(int, String)>[];
  final disposedViews = <int>[];
  Completer<void>? creating;
  Completer<void>? polling;
  Object? stateReply;
  bool playing = false;
  int position = 0;

  Future<Object?> _create(MethodCall call) async {
    final args = call.arguments;
    if (call.method == 'dispose') disposedViews.add(args as int);
    if (call.method != 'create') return null;
    final params = _desktop
        ? args as Map
        : const StandardMessageCodec().decodeMessage(
            ByteData.sublistView(args['params'] as Uint8List),
          ) as Map;
    final id = params['id'] as int;
    expect(params.containsKey('bytes'), isFalse);
    expect(players.containsKey(id), isFalse);
    final player = MethodChannel('$_type/${_desktop ? id : args['id']}');
    players[id] = player;
    messenger.setMockMethodCallHandler(player, (message) async {
      commands.add((id, message.method));
      switch (message.method) {
        case 'state':
          await polling?.future;
          if (stateReply case final PlatformException failure) throw failure;
          if (stateReply != null) return stateReply;
        case 'play':
          playing = true;
        case 'pause':
          playing = false;
        case 'seek':
          position = message.arguments as int;
        case 'dispose':
          return null;
        default:
          fail(message.method);
      }
      return {
        'status': 'ready',
        'duration': 10000,
        'position': position,
        'playing': playing,
      };
    });
    await creating?.future;
    return _desktop ? 0 : null;
  }

  Future<Object?> read(int id, {int offset = 0, int size = 8}) async {
    const codec = StandardMethodCodec();
    final response = await messenger.handlePlatformMessage(
      '$_type/source',
      codec.encodeMethodCall(MethodCall('read', [id, offset, size])),
      null,
    );
    return codec.decodeEnvelope(response!);
  }

  int get latest => players.keys.last;
}

Widget _surface(LocalMedia media, List<MediaPlayback?> connected) =>
    Directionality(
      textDirection: TextDirection.ltr,
      child: MediaSurface(media: media, onConnected: connected.add),
    );

Widget _preview(LocalMedia media) => MaterialApp(
  home: Scaffold(
    body: PluginMediaPreview(
      media: media,
      format: LocalMediaFormat.audio,
      strings: _strings,
      loading: false,
    ),
  ),
);

void _hide(WidgetTester tester) {
  tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
  tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
}

void _resume(WidgetTester tester) {
  tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
  tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
}

void main() {
  testWidgets('late and malformed desktop creations retire their handles', (
    tester,
  ) async {
    final messenger = tester.binding.defaultBinaryMessenger;
    const creation = MethodChannel(mediaChannelName);
    final late = Completer<void>();
    final disposed = <int>[];
    const codec = StandardMethodCodec();
    messenger.setMockMessageHandler(creation.name, (data) async {
      final call = codec.decodeMethodCall(data!);
      final args = call.arguments as Map;
      expectSync(args['blockBytes'], 1024);
      final id = args['id'] as int;
      final channel = MethodChannel('$mediaChannelName/$id');
      messenger.setMockMethodCallHandler(channel, (message) async {
        expectSync(message.method, 'dispose');
        disposed.add(id);
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      if (id == 1) return codec.encodeSuccessEnvelope('not a texture');
      await late.future;
      return switch (id) {
        2 => codec.encodeSuccessEnvelope(27),
        3 => ByteData(0),
        _ => codec.encodeErrorEnvelope(code: 'media_unavailable'),
      };
    });
    addTearDown(() => messenger.setMockMessageHandler(creation.name, null));
    Future<int> create(int id) => NativeMediaPlayer(
      id,
      timeout: const Duration(milliseconds: 50),
    ).createTexture(size: 1024, blockBytes: 1024, audio: false, video: true);
    Matcher failure(String code) => throwsA(
      isA<PlaybackFailure>().having((e) => e.diagnostic, 'diagnostic', code),
    );
    await expectLater(create(1), failure('media_response_invalid'));
    final timeout = Future.wait([
      for (final id in [2, 3, 4])
        expectLater(create(id), failure('media_playback_timeout')),
    ]);
    await tester.pump(const Duration(milliseconds: 60));
    await timeout;
    expect(disposed, [1]);
    late.complete();
    await tester.idle();
    expect(disposed, [1, 2, 3]);
  });

  testWidgets('all close callers share a single bounded cleanup', (
    tester,
  ) async {
    final messenger = tester.binding.defaultBinaryMessenger;
    final player = NativeMediaPlayer(
      1,
      timeout: const Duration(milliseconds: 50),
    );
    final channel = MethodChannel(player.channelName);
    final gate = Completer<void>();
    var calls = 0;
    messenger.setMockMethodCallHandler(channel, (call) async {
      expect(call.method, 'dispose');
      calls++;
      await gate.future;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final closing = player.close();
    expect(player.close(), same(closing));
    await expectLater(
      player.request(PlaybackCommand.play),
      throwsA(isA<PlaybackFailure>()),
    );
    await tester.pump(const Duration(milliseconds: 60));
    await closing;
    expect(
      tester.takeException(),
      isA<StateError>().having(
        (error) => error.message,
        'code',
        'media_cleanup_failed',
      ),
    );
    gate.complete();
    await player.close();
    expect(calls, 1);
  });

  testWidgets(
    'native reads reject invalid ranges and short-read at block and file boundaries',
    (tester) async {
      final host = _Host(tester.binding.defaultBinaryMessenger);
      final source = _Source();
      await tester.pumpWidget(_surface(LocalMedia(source, hasAudio: true), []));
      await tester.pumpAndSettle();
      final id = host.latest;
      const max = 0x7fffffffffffffff;
      for (final offset in [-1, source.size, max]) {
        expect(await host.read(id, offset: offset), isNull);
      }
      for (final length in [-1, 0]) {
        expect(await host.read(id, size: length), isNull);
      }
      expect(source.reads, isEmpty);
      expect(await host.read(id, offset: 3, size: max), [7]);
      expect(await host.read(id, offset: 8, size: max), [7, 7]);
      expect(source.reads, [(3, 1), (8, 2)]);
      expect(source.buffers.expand((bytes) => bytes), everyElement(0));
      final oversized = Uint8List.fromList([7, 7]);
      source.pending = Completer<Uint8List>()..complete(oversized);
      expect(await host.read(id, offset: 3), isNull);
      expect(oversized, everyElement(0));
      expect(
        tester.takeException(),
        isA<StateError>().having((e) => e.message, 'code', 'media_read_failed'),
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'only active read failures report the original stack without private data',
    (tester) async {
      final host = _Host(tester.binding.defaultBinaryMessenger);
      final source = _Source();
      await tester.pumpWidget(_surface(LocalMedia(source, hasAudio: true), []));
      await tester.pumpAndSettle();
      final reports = <FlutterErrorDetails>[];
      final previous = FlutterError.onError;
      final stack = StackTrace.current;
      Future<void> reject(Object failure, {VoidCallback? beforeReply}) async {
        final read = source.pending = Completer<Uint8List>();
        final result = host.read(host.latest);
        await tester.idle();
        beforeReply?.call();
        read.completeError(failure, stack);
        expect(await result, isNull);
      }

      try {
        FlutterError.onError = reports.add;
        await reject(const CliOperationError('gui_request_cancelled'));
        await reject(StateError('gui_request_cancelled'));
        const failure = FileSystemException('private path');
        await reject(
          failure,
          beforeReply: () {
            _hide(tester);
            _resume(tester);
          },
        );
        await tester.pumpAndSettle();
        expect(reports, isEmpty);
        await reject(failure);
        expect(reports.single.stack, same(stack));
        expect(
          reports.single.exceptionAsString(),
          contains('media_read_failed'),
        );
        expect(reports.single.toString(), isNot(contains('private path')));
        await reject(failure, beforeReply: () => source.isOpen = false);
        expect(reports, hasLength(1));
      } finally {
        FlutterError.onError = previous;
      }
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('replacing a source revokes old and in-flight range reads', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final first = _audio();
    final attachment = _audioContent();
    final second = _audio(attachment);
    final connected = <MediaPlayback?>[];
    await tester.pumpWidget(_surface(first, connected));
    await tester.pumpAndSettle();
    final original = host.latest;
    final header = await first.content.readAt(0, 8);
    expect(await host.read(original), header);
    expect(await host.read(original, offset: -1), isNull);
    expect(await host.read(original, size: 0), isNull);
    await tester.pumpWidget(_surface(second, connected));
    await tester.pumpAndSettle();
    final next = host.latest;
    expect(next, isNot(original));
    expect(connected, hasLength(2));
    expect(connected.first, isNot(same(connected.last)));
    await expectLater(
      connected.first!.request(PlaybackCommand.play),
      throwsA(isA<PlaybackFailure>()),
    );
    expect(host.commands, [(original, 'dispose')]);
    expect(await host.read(original), isNull);
    expect(await host.read(next), header);
    expect(await first.content.readAt(0, 8), header);
    final pending = host.read(next);
    await attachment.close();
    expect(await pending, isNull);
    expect(await host.read(next), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(host.commands, [(original, 'dispose'), (next, 'dispose')]);
    expect(first.content.isOpen, isTrue);
  });

  testWidgets('suspension without a frame revokes the player before resuming', (
    tester,
  ) async {
    final binding = tester.binding;
    final host = _Host(binding.defaultBinaryMessenger);
    final clip = _audio();
    final connected = <MediaPlayback?>[];
    await tester.pumpWidget(_surface(clip, connected));
    await tester.pumpAndSettle();
    final first = host.latest;
    final read = host.read(first);
    _hide(tester);
    expect(await read, isNull);
    expect(await host.read(first), isNull);
    expect(host.commands, [(first, 'dispose')]);
    _resume(tester);
    await tester.pumpAndSettle();
    final next = host.latest;
    expect(next, isNot(first));
    expect(connected, hasLength(2));
    expect(await host.read(next), await clip.content.readAt(0, 8));
    await tester.pumpWidget(const SizedBox.shrink());
    expect(host.commands, [(first, 'dispose'), (next, 'dispose')]);
    expect(await host.read(next), isNull);
  });

  testWidgets('a late native creation cannot reconnect a removed surface', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final clip = _audio();
    final connected = <MediaPlayback?>[];
    host.creating = Completer<void>();
    await tester.pumpWidget(_surface(clip, connected));
    await tester.pump();
    final id = host.latest;
    await tester.pumpWidget(const SizedBox.shrink());
    expect(await host.read(id), isNull);
    host.creating!.complete();
    await tester.pumpAndSettle();
    expect(connected, isEmpty);
    if (_Host._desktop) {
      expect(host.commands, [(id, 'dispose')]);
    } else {
      expect(host.disposedViews, hasLength(1));
    }
  });

  testWidgets('a decoder created after hiding closes without a frame', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final gate = host.creating = Completer<void>();
    final connected = <MediaPlayback?>[];
    await tester.pumpWidget(_surface(_audio(), connected));
    await tester.pump();
    final first = host.latest;
    _hide(tester);
    gate.complete();
    await tester.idle();
    expect(connected, isEmpty);
    expect(host.commands, [(first, 'dispose')]);
    expect(await host.read(first), isNull);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    await tester.pump();
    expect(host.players, hasLength(1));
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(connected, hasLength(1));
    final next = host.latest;
    await tester.pumpWidget(const SizedBox.shrink());
    expect(host.commands, [(first, 'dispose'), (next, 'dispose')]);
  });

  testWidgets('resume restores only confirmed progress and stays paused', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    await tester.pumpWidget(_preview(_audio()));
    await tester.pumpAndSettle();
    final first = host.latest;
    final toggle = find.byKey(const ValueKey('toggle-media-playback'));
    await tester.tap(toggle);
    await tester.pump();
    tester.widget<Slider>(find.byType(Slider)).onChangeEnd!(3500);
    await tester.pump();
    final stale = host.polling = Completer<void>();
    await tester.pump(const Duration(seconds: 1));
    expect(host.commands.last, (first, 'state'));
    tester.widget<Slider>(find.byType(Slider)).onChangeEnd!(7900);
    _hide(tester);
    final before = host.commands.length;
    expect(host.commands.last, (first, 'dispose'));
    await tester.pump(const Duration(minutes: 10));
    expect(host.commands, hasLength(before));
    expect(tester.takeException(), isNull);
    host.polling = null;
    host.position = 0;
    host.playing = false;
    _resume(tester);
    await tester.pumpAndSettle();
    final next = host.latest;
    stale.complete();
    await tester.pump(const Duration(minutes: 10));
    expect(host.commands.skip(before), [(next, 'state'), (next, 'seek')]);
    expect(host.position, 3500);
    expect(tester.widget<IconButton>(toggle).tooltip, _strings.playAttachment);
    _hide(tester);
    host.position = 0;
    await tester.pumpWidget(_preview(_audio()));
    _resume(tester);
    await tester.pumpAndSettle();
    final replacement = host.latest;
    expect(host.commands.where((c) => c.$1 == replacement), [
      (replacement, 'state'),
    ]);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('a revoked source cannot be reattached on resume', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final content = _audioContent();
    await tester.pumpWidget(_preview(_audio(content)));
    await tester.pumpAndSettle();
    final id = host.latest;
    _hide(tester);
    await content.close();
    _resume(tester);
    await tester.pumpAndSettle();
    expect(host.players, hasLength(1));
    expect(await host.read(id), isNull);
    expect(find.text(_strings.attachmentPreviewUnsupported), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  for (final (reply, diagnostic) in [
    ({'status': 'failed', 'code': -1}, null),
    ({'status': 'loading', 'extra': true}, 'media_response_invalid'),
    (
      PlatformException(code: 'unknown', message: 'private path'),
      'media_channel_failed',
    ),
  ]) {
    testWidgets('playback failure retires the source ($diagnostic)', (
      tester,
    ) async {
      final host = _Host(tester.binding.defaultBinaryMessenger)
        ..stateReply = reply;
      await tester.pumpWidget(_preview(_audio()));
      await tester.pumpAndSettle();
      final id = host.latest;
      final error = tester.takeException();
      if (diagnostic != null) {
        expect(
          error,
          isA<StateError>().having((e) => e.message, 'code', diagnostic),
        );
      } else {
        expect(error, isNull);
      }
      expect(find.text(_strings.attachmentPreviewUnsupported), findsOneWidget);
      expect(find.textContaining('private path'), findsNothing);
      expect(await host.read(id), isNull);
      await tester.pump(const Duration(minutes: 1));
      expect(host.commands, [(id, 'state'), (id, 'dispose')]);
      await tester.pumpWidget(const SizedBox.shrink());
    });
  }

  testWidgets('seeks coalesce independently of pause during a delayed poll', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final clip = _audio();
    await tester.pumpWidget(_preview(clip));
    await tester.pumpAndSettle();
    final id = host.latest;
    final toggle = find.byKey(const ValueKey('toggle-media-playback'));
    final slider = find.byType(Slider);
    await tester.tap(toggle);
    await tester.pump();
    expect(host.playing, isTrue);
    host.polling = Completer<void>();
    await tester.pump(const Duration(seconds: 1));
    expect(host.commands.last, (id, 'state'));
    final end = tester.widget<Slider>(slider).onChangeEnd!;
    end(500);
    await tester.tap(toggle);
    end(1500);
    await tester.pump();
    expect(host.commands.last, (id, 'state'));
    host.polling!.complete();
    host.polling = null;
    await tester.pumpAndSettle();
    expect(host.commands.skip(3), [(id, 'pause'), (id, 'seek')]);
    expect(host.position, 1500);
    expect(host.playing, isFalse);
    final count = host.commands.length;
    await tester.pump(const Duration(seconds: 3));
    expect(host.commands, hasLength(count));
    await tester.pumpWidget(_preview(_audio()));
    await tester.pumpAndSettle();
    end(4000);
    await tester.pump();
    expect(host.position, 1500);
    expect(host.latest, isNot(id));
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('a late state reply never controls the next attachment', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final poll = host.polling = Completer<void>();
    await tester.pumpWidget(_preview(_audio()));
    await tester.pump();
    final id = host.latest;
    expect(host.commands, [(id, 'state')]);
    host.polling = null;
    await tester.pumpWidget(_preview(_audio()));
    await tester.pumpAndSettle();
    final next = host.latest;
    host.position = 3000;
    poll.complete();
    await tester.pumpAndSettle();
    expect(host.commands, [(id, 'state'), (id, 'dispose'), (next, 'state')]);
    expect(find.text('0:00 / 0:10'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('dialog switches owners and keeps revoked content closed', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final a = ValueNotifier(true);
    final b = ValueNotifier(true);
    addTearDown(a.dispose);
    addTearDown(b.dispose);
    final content = _audioContent();
    Widget dialog(ValueNotifier<bool> owner) => MaterialApp(
      home: PluginAttachmentDialog(
        strings: _strings,
        content: content,
        owner: owner,
        current: () => owner.value,
        fileName: 'song.m4a',
        media: _audio(content),
      ),
    );
    await tester.pumpWidget(dialog(a));
    await tester.pumpAndSettle();
    final first = host.latest;
    await tester.pumpWidget(dialog(b));
    await tester.pumpAndSettle();
    final second = host.latest;
    expect(second, isNot(first));
    a.value = false;
    expect(await host.read(first), isNull);
    expect(await host.read(second), isNotNull);
    b.value = false;
    await tester.pumpAndSettle();
    b.value = true;
    await tester.pumpWidget(dialog(b));
    await tester.pumpAndSettle();
    expect(await host.read(second), isNull);
    expect(find.text(_strings.attachmentUnavailable), findsOneWidget);
    expect(host.players, hasLength(2));
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
