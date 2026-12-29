import 'dart:async';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

typedef _Frame = Map<String, dynamic>;

class _Runtime extends CliConnection {
  _Runtime() {
    status = RuntimeStatus.ready;
    capabilities = {'plugin.library'};
  }

  final requests = <_Frame>[];
  late FutureOr<_Frame> Function(int) reply;

  @override
  Future<_Frame> request(
    String operation,
    _Frame fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    expect(operation, 'plugin_list');
    beforeSend?.call();
    requests.add(fields);
    return reply(requests.length);
  }
}

String _digest(int index) => index.toRadixString(16).padLeft(64, '0');

_Frame _row(int index) => {
  'name': 'test.plugin-$index',
  'version': '0.1.1',
  'sha256': _digest(index),
  'canEnable': true,
  'navigationLabel': null,
  'navigationLabels': null,
  'badgeOrder': null,
  'serverConnection': false,
};

_Frame _page(int offset, int count, {int total = 2}) => {
  'sequence': offset + 1,
  'status': 'plugin_list',
  'offset': offset,
  'total': total,
  'snapshot': sha256
      .convert(List.generate(total, _digest).join().codeUnits)
      .toString(),
  'plugins': [for (var i = offset; i < offset + count; i++) _row(i)],
};

void main() {
  late _Runtime runtime;
  late PluginLibrary library;

  setUp(() {
    runtime = _Runtime();
    library = PluginLibrary(runtime);
    addTearDown(() {
      library.dispose();
      runtime.dispose();
    });
  });

  test(
    'receives an ordered catalog without exposing a partial refresh',
    () async {
      final initial = [InstalledPlugin.parse(_row(999))];
      library.items = initial;
      final finish = Completer<_Frame>();
      final first = _page(0, 80, total: 145)..['cleanupPending'] = true;
      final second = _page(80, 60, total: 145)..['cleanupPending'] = true;
      runtime.reply = (request) => switch (request) {
        1 => first,
        2 => second,
        3 => finish.future,
        _ => throw StateError('unexpected request'),
      };
      final refresh = library.refresh();
      final shared = library.refresh();
      await Future<void>.delayed(Duration.zero);
      expect(runtime.requests, [
        <String, dynamic>{},
        for (final offset in [80, 140])
          {
            'cursor': {'snapshot': first['snapshot'], 'offset': offset},
          },
      ]);
      expect(library.items, same(initial));
      expect(library.cleanupPending, isFalse);
      expect(library.busy, isTrue);
      finish.complete(_page(140, 5, total: 145)..['cleanupPending'] = true);
      await Future.wait([refresh, shared]);
      expect(library.error, isNull);
      expect(library.busy, isFalse);
      expect(library.cleanupPending, isTrue);
      expect(
        library.items.map((item) => item.sha256),
        List.generate(145, _digest),
      );
      expect(() => library.items.clear(), throwsUnsupportedError);
    },
  );

  test('an empty library completes in one request', () async {
    runtime.reply = (_) => _page(0, 0, total: 0);
    await library.refresh();
    expect(runtime.requests, hasLength(1));
    expect(library.items, isEmpty);
    expect(library.catalogReadFailed, isFalse);
    expect(library.error, isNull);
  });

  test(
    'transport failure drops stale actions and the unfinished scan',
    () async {
      library.items = [InstalledPlugin.parse(_row(999))];
      runtime.reply = (request) async {
        if (request == 1) return _page(0, 1);
        await runtime.abort('gui_channel_failed');
        throw StateError('closed');
      };
      await library.refresh();
      expect(library.items, isEmpty);
      expect(library.catalogReadFailed, isTrue);
      expect(library.error, 'gui_channel_failed');
      expect(library.busy, isFalse);
    },
  );

  for (final (description, invalid) in <(String, _Frame)>[
    ('wrong snapshot', _page(1, 1)..['snapshot'] = _digest(42)),
    ('total changed', _page(1, 1)..['total'] = 3),
    ('cleanup changed', _page(1, 1)..['cleanupPending'] = true),
    ('replayed offset', _page(0, 1)),
    ('offset skipped', _page(2, 1)),
    ('decimal offset', _page(1, 1)..['offset'] = 1.0),
    ('stalled cursor', _page(1, 0)),
    ('past end', _page(1, 2)),
    (
      'duplicate name',
      _page(1, 1)..['plugins'] = [_row(1)..['name'] = _row(0)['name']],
    ),
    (
      'duplicate digest',
      _page(1, 1)..['plugins'] = [_row(1)..['sha256'] = _digest(0)],
    ),
    ('unmatched final digest', _page(1, 1)..['plugins'] = [_row(31)]),
    ('invalid sequence', _page(1, 1)..['sequence'] = 0),
    ('unknown field', _page(1, 1)..['extra'] = false),
    ('missing snapshot', _page(1, 1)..remove('snapshot')),
  ]) {
    test('rejects $description without fetching further pages', () async {
      library.items = [InstalledPlugin.parse(_row(5))];
      runtime.reply = (request) => request == 1 ? _page(0, 1) : invalid;
      await library.refresh();
      expect(runtime.requests, hasLength(2));
      expect(library.error, 'plugin_library_response_invalid');
      expect(library.items, isEmpty);
      expect(library.catalogReadFailed, isTrue);
      runtime.reply = (_) => _page(0, 2);
      await library.refresh();
      expect(runtime.requests.last, isEmpty);
      expect(library.items, hasLength(2));
      expect(library.error, isNull);
    });
  }

  for (final failed in [true, false]) {
    test('ignores late completion after reconnect (failed=$failed)', () async {
      final pending = Completer<_Frame>();
      runtime.reply = (request) => request == 1 ? _page(0, 1) : pending.future;
      final refresh = library.refresh();
      await Future<void>.delayed(Duration.zero);
      expect(runtime.requests, hasLength(2));
      await runtime.close();
      runtime.status = RuntimeStatus.ready;
      runtime.capabilities = {'plugin.library'};
      final replacement = Completer<_Frame>();
      runtime.reply = (_) => replacement.future;
      final next = library.refresh();
      expect(runtime.requests.last, isEmpty);
      if (failed) {
        pending.completeError(
          const CliOperationError('plugin_library_unavailable'),
        );
      } else {
        pending.complete(_page(1, 1));
      }
      await refresh;
      expect(library.items, isEmpty);
      expect(library.busy, isTrue);
      replacement.complete(_page(0, 3, total: 3));
      await next;
      expect(library.items, hasLength(3));
      expect(library.busy, isFalse);
      expect(library.catalogReadFailed, isFalse);
      expect(library.error, isNull);
      expect(runtime.requests, hasLength(3));
    });
  }
}
