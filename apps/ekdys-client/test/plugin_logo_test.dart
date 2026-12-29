import 'package:crypto/crypto.dart';
import 'package:ekdys_client/plugin_package.dart';

import 'dart:async';

import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:flutter/foundation.dart';
import 'package:flutter_test/flutter_test.dart';

const png =
    '89504e470d0a1a0a0000000d49484452000000010000000108060000001f15c4890000000d49444154789c63f0c8e9fa0f00047c023e9da9633c0000000049454e44ae426082';

class _Catalog extends CliConnection {
  _Catalog() {
    status = RuntimeStatus.ready;
    capabilities = {'plugin.library'};
  }

  final digests = ['a' * 64, 'b' * 64];
  final reads = <String>[];
  final pending = Completer<String>();

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    expect(operation, 'plugin_list');
    return {
      'sequence': 1,
      'status': 'plugin_list',
      'snapshot': sha256.convert(digests.join().codeUnits).toString(),
      'offset': 0,
      'total': digests.length,
      'plugins': [
        for (final digest in digests)
          {
            'name': 'test.plugin-${digest[0]}',
            'version': '0.1.1',
            'sha256': digest,
            'hasLogo': true,
            'canEnable': true,
            'navigationLabel': null,
            'navigationLabels': null,
            'badgeOrder': null,
            'serverConnection': false,
          },
      ],
    };
  }

  @override
  Future<Map<String, dynamic>?> readPluginLogo(
    String sha256,
    bool Function() wanted,
  ) async {
    expect(wanted(), isTrue);
    reads.add(sha256);
    return {
      'sequence': reads.length + 1,
      'status': 'plugin_logo',
      'sha256': sha256,
      'png': sha256.startsWith('a') ? await pending.future : 'invalid',
    };
  }
}

void main() {
  late _Catalog runtime;
  late PluginLibrary library;
  void observe() {}

  setUp(() async {
    runtime = _Catalog();
    library = PluginLibrary(runtime);
    addTearDown(() {
      library.dispose();
      runtime.dispose();
    });
    await library.refresh();
    expect(library.error, isNull);
  });

  test(
    'only mounted consumers share bytes until the last one leaves',
    () async {
      final source = library.logo(library.items.first)!;
      source.addListener(observe);
      source.removeListener(observe);
      await Future<void>.delayed(Duration.zero);
      expect(runtime.reads, isEmpty);

      source.addListener(observe);
      source.addListener(observe);
      await Future<void>.delayed(Duration.zero);
      await library.refresh();
      expect(library.logo(library.items.first), same(source));
      runtime.pending.complete(png);
      await Future<void>.delayed(Duration.zero);
      expect(runtime.reads, [runtime.digests.first]);
      source.removeListener(observe);
      expect(source.value, hasLength(png.length ~/ 2));
      source.removeListener(observe);
      expect(source.value, isNull);
    },
  );

  test('a broken image leaves the verified catalog available', () async {
    final source = library.logo(library.items.last)!;
    source.addListener(observe);
    await Future<void>.delayed(Duration.zero);
    expect(runtime.reads, [runtime.digests.last]);
    expect(source.value, isNull);
    expect(library.items, hasLength(2));
    expect(library.error, isNull);
    expect(library.catalogReadFailed, isFalse);
    source.removeListener(observe);
  });

  for (final disconnect in [false, true]) {
    test(
      'discard late bytes after ${disconnect ? "disconnect" : "uninstall"}',
      () async {
        final plugin = library.items.first;
        final source = library.logo(plugin)!;
        source.addListener(observe);
        await Future<void>.delayed(Duration.zero);
        expect(runtime.reads, [plugin.sha256]);
        if (disconnect) {
          await runtime.close();
        } else {
          runtime.digests.removeAt(0);
          await library.refresh();
        }
        runtime.pending.complete(png);
        await Future<void>.delayed(Duration.zero);
        expect(source.value, isNull);
        expect(library.logo(plugin), isNull);
        source.removeListener(observe);
      },
    );
  }
}
