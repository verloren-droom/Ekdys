import 'dart:async';

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/bridge/preview_session.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

final class _Runtime extends CliConnection {
  _Runtime() : super(preview: true);
  int saves = 0;
  bool released = false;
  final locales = <String>[];

  @override
  Future<void> connect(String? executable) async {
    status = RuntimeStatus.ready;
  }

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    if (operation != 'preview' && operation != 'preview_reset') {
      throw StateError('unexpected operation');
    }
    locales.add(fields['locale'] as String);
    final id = ++saves;
    return {
      'sequence': id,
      'widgetId': id,
      'status': 'administration',
      'plugin': 'dev.ekdys.settings',
      'description': '{}',
      'resumed': false,
      'lifetimeSeconds': 60,
    };
  }

  void disconnect() {
    status = RuntimeStatus.failed;
    error = 'gui_channel_closed';
    notifyListeners();
  }

  @override
  void dispose() {
    released = true;
    super.dispose();
  }
}

void main() {
  final header = ByteData(16)
    ..setUint32(0, 1)
    ..setUint32(4, 1);
  final build = [...header.buffer.asUint8List(), 1, 2];
  late _Runtime runtime;
  late List<String> output;
  late List<String> errors;
  List<FlutterErrorDetails> captureDiagnostics() {
    final previous = FlutterError.onError;
    final reports = <FlutterErrorDetails>[];
    FlutterError.onError = reports.add;
    addTearDown(() => FlutterError.onError = previous);
    return reports;
  }

  setUp(() {
    runtime = _Runtime();
    output = [];
    errors = [];
  });

  PreviewSession session(Stream<List<int>> input) => PreviewSession(runtime, (
    input: input,
    send: (line) async => output.add(line),
    report: errors.add,
  ));

  Future<int> run(
    PreviewSession preview, {
    Future<void> Function()? endOfFrame,
  }) => preview.run(
    locale: () => 'zh',
    showWindow: () async => output.add('shown'),
    endOfFrame: endOfFrame ?? () async {},
  );

  test('only the current settings instance can acknowledge a build', () async {
    final preview = session(
      Stream.value([...build, ...Uint8List(16), ...build]),
    );
    preview.builds.addListener(() {
      if (preview.builds.value?.built != true) return;
      final id = preview.bridge.administration!.id;
      preview.settingsLoaded(id - 1, false);
      preview.settingsLoaded(id, true);
      preview.settingsLoaded(id, false);
    });
    expect(await run(preview), 0);
    expect(output, [
      'shown',
      'ekdys-preview-v2',
      'preview-ready',
      'preview-error',
      'preview-ready',
    ]);
    expect(errors, isEmpty);
    expect(runtime.locales, ['zh', 'zh']);
    expect(runtime.released, isTrue);
  });

  test(
    'a reset retires the pending receipt without stalling the next save',
    () async {
      final preview = session(Stream.value([...build, ...build]));
      preview.builds.addListener(() {
        final id = preview.bridge.administration!.id;
        if (id == 1) {
          unawaited(preview.bridge.resetPreview(locale: 'zh'));
        } else {
          preview.settingsLoaded(1, false);
          preview.settingsLoaded(id, true);
        }
      });
      expect(await run(preview), 0);
      expect(output, [
        'shown',
        'ekdys-preview-v2',
        'preview-error',
        'preview-ready',
      ]);
      expect(errors, ['management_plugin_response_invalid']);
      expect(runtime.saves, 3);
      expect(runtime.released, isTrue);
    },
  );

  for (final phase in ['loading', 'drawing']) {
    test(
      'runtime loss during $phase stops before a reply or buffered build',
      () async {
        final preview = session(Stream.value([...build, ...build]));
        preview.builds.addListener(() {
          if (phase == 'loading') {
            runtime.disconnect();
          } else {
            preview.settingsLoaded(preview.bridge.administration!.id, true);
          }
        });
        final result = await run(
          preview,
          endOfFrame: () async => runtime.disconnect(),
        );
        expect(result, 1);
        expect(output, ['shown', 'ekdys-preview-v2']);
        expect(errors, ['gui_channel_closed']);
        expect(runtime.saves, 1);
        expect(runtime.released, isTrue);
      },
    );
  }

  test(
    'runtime loss during a pending read waits for transport cleanup',
    () async {
      final listening = Completer<void>();
      final release = Completer<void>();
      final input = StreamController<List<int>>(
        onListen: listening.complete,
        onCancel: () => release.future,
      );
      final result = run(session(input.stream));
      await listening.future;
      runtime.disconnect();
      await Future<void>.delayed(Duration.zero);
      expect(runtime.released, isFalse);
      release.complete();
      expect(await result, 1);
      await input.close();
      expect(runtime.released, isTrue);
      expect(errors, ['gui_channel_closed']);
    },
  );

  test(
    'a malformed build releases the session without raw exception details',
    () async {
      final reports = captureDiagnostics();
      expect(await run(session(Stream.value([1, 2, 3]))), 1);
      expect(
        reports.single.stack.toString(),
        contains('FrameReader.readBytes'),
      );
      expect(output, ['shown', 'ekdys-preview-v2']);
      expect(errors, ['preview_channel_failed']);
      expect(runtime.saves, 0);
      expect(runtime.released, isTrue);
    },
  );
  test(
    'preview reports primary and cleanup stacks without private details',
    () async {
      final reports = captureDiagnostics();
      final input = StreamController<List<int>>(
        onCancel: () async => throw StateError('private cleanup detail'),
      );
      input.add(Uint8List(16));
      final result = await run(
        session(input.stream),
        endOfFrame: () async => throw StateError('private window detail'),
      );
      expect(result, 1);
      expect(errors, [
        'preview_channel_failed',
        'preview_input_cleanup_failed',
      ]);
      expect(reports, hasLength(2));
      for (final report in reports) {
        expect(report.stack.toString(), contains('preview_session_test.dart'));
        expect(report.toString(), isNot(contains('private')));
      }
      expect(runtime.released, isTrue);
      await input.close();
    },
  );
}
