import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/attachment_content.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_playback.dart';
import 'package:ekdys_client/platform/media_surface.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/workspace/plugin_attachment_dialog.dart';
import 'package:ekdys_client/widgets/workspace/plugin_media_preview.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

final _strings = ClientStrings.resolve(const Locale('en'));

Future<LocalMedia> _audio() async {
  final data = File('../../tests/fixtures/media/playback.m4a')
      .readAsBytesSync();
  final content = AttachmentContent.memory(data);
  addTearDown(() async {
    if (content.isOpen) await content.close();
  });
  return openLocalMedia(content, LocalMediaFormat.audio);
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

void main() {
  testWidgets('replacing a source revokes old and in-flight range reads', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final first = await _audio();
    final second = await _audio();
    final connected = <MediaPlayback?>[];
    await tester.pumpWidget(_surface(first, connected));
    await tester.pumpAndSettle();
    final original = host.latest;
    final header = first.content.bytes!.sublist(0, 8);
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
    expect(first.content.bytes!.sublist(0, 8), header);
    final pending = host.read(next);
    await second.content.close();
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
    final clip = await _audio();
    final connected = <MediaPlayback?>[];
    await tester.pumpWidget(_surface(clip, connected));
    await tester.pumpAndSettle();
    final first = host.latest;
    final read = host.read(first);
    binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    expect(await read, isNull);
    expect(await host.read(first), isNull);
    expect(host.commands, [(first, 'dispose')]);
    binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    final next = host.latest;
    expect(next, isNot(first));
    expect(connected, hasLength(2));
    expect(await host.read(next), clip.content.bytes!.sublist(0, 8));
    await tester.pumpWidget(const SizedBox.shrink());
    expect(host.commands, [(first, 'dispose'), (next, 'dispose')]);
    expect(await host.read(next), isNull);
  });

  testWidgets('a late native creation cannot reconnect a removed surface', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final clip = await _audio();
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

  testWidgets('seeks coalesce independently of pause during a delayed poll', (
    tester,
  ) async {
    final host = _Host(tester.binding.defaultBinaryMessenger);
    final clip = await _audio();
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
    await tester.pumpWidget(_preview(await _audio()));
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
    await tester.pumpWidget(_preview(await _audio()));
    await tester.pump();
    final id = host.latest;
    expect(host.commands, [(id, 'state')]);
    host.polling = null;
    await tester.pumpWidget(_preview(await _audio()));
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
    final clip = await _audio();
    Widget dialog(ValueNotifier<bool> owner) => MaterialApp(
      home: PluginAttachmentDialog(
        strings: _strings,
        content: clip.content,
        owner: owner,
        current: () => owner.value,
        fileName: 'song.m4a',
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
