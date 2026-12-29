import 'dart:async';
import 'dart:io';
import 'dart:convert';
import 'dart:typed_data';

import 'package:archive/archive.dart';
import 'package:crypto/crypto.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/cli_frames.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/bridge/preview_session.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:flutter_test/flutter_test.dart';

final cli =
    Platform.environment['EKDYS_TEST_INSTALLED_CLI'] ??
    const String.fromEnvironment('EKDYS_TEST_CLI');
const package = String.fromEnvironment('EKDYS_TEST_PACKAGE');
const echo = ['host.echo'];

void main() {
  final enabled = cli.isNotEmpty && package.isNotEmpty;
  final skip = enabled
      ? false
      : 'Requires explicitly selected CLI and built test package.';

  Future<Map<String, dynamic>> previewManifest() async {
    final manifest = jsonDecode(
      await File('$package/plugin.json').readAsString(),
    ) as Map<String, dynamic>;
    manifest['target'] = 'client';
    manifest['permissions'] = [];
    manifest['contributions'] = [
      {'type': 'ui.navigation', 'label': 'Counter'},
    ];
    return manifest;
  }

  Uint8List packResources(
    Map manifest,
    Map<String, Uint8List> files,
    int packSize,
  ) {
    manifest['resources'] = [
      for (final MapEntry(:key, :value) in files.entries)
        {
          'name': key,
          'bytes': value.length,
          'sha256': sha256.convert(value).toString(),
        },
    ];
    final body = BytesBuilder(copy: false);
    files.values.forEach(body.add);
    final resources = body.takeBytes();
    Uint8List hashes(Uint8List bytes, int chunk) {
      final digests = BytesBuilder(copy: false);
      for (var start = 0; start < bytes.length; start += chunk) {
        final end = (start + chunk).clamp(0, bytes.length);
        digests.add(
          sha256.convert(Uint8List.sublistView(bytes, start, end)).bytes,
        );
      }
      return digests.takeBytes();
    }

    var root = hashes(resources, 64 * 1024);
    while (root.length > 4096) {
      root = hashes(root, 4096);
    }
    manifest['resourcePacks'] = {
      'bytes': packSize,
      'indexSha256': sha256.convert(root).toString(),
    };
    return resources;
  }

  test(
    'preview media crosses a pack boundary and expires with the view',
    () async {
      final runtime = CliConnection(preview: true);
      final bridge = ClientBridge(connection: runtime);
      addTearDown(() async {
        await bridge.close();
        bridge.dispose();
      });
      await runtime.connect(cli);
      final manifest = await previewManifest();
      final original = await File('$package/plugin.js').readAsString();
      final script =
          '''
$original
const counter = globalThis.handle;
globalThis.handle = input => {
  const result = counter(input);
  result.payload.view.media = {resource: "video.mp4"};
  return result;
};
''';
      const block = 64 * 1024;
      final video = await File('../../tests/fixtures/media/playback.mp4')
          .readAsBytes();
      final payload = packResources(manifest, {
        'padding.bin': Uint8List(block - 8),
        'video.mp4': video,
        'z.txt': utf8.encode('z'),
      }, block);
      await bridge.preview(
        PluginFiles(
          utf8.encode(jsonEncode(manifest)),
          utf8.encode(script),
          payload: PluginPayload.bytes(payload),
        ),
        locale: 'en',
      );
      expect(bridge.error, isNull);
      final view = bridge.view!;
      expect(view.media?.bytes, video.length);
      final opening = bridge.openMedia(view);
      final media = await opening.info;
      expect(media.hasAudio, isFalse);
      expect(media.aspectRatio, 16 / 9);
      expect(await opening.source.readAt(4, 8), video.sublist(4, 12));
      // The first accepted preview's widget id is its request sequence.
      Future<void> rejected(int offset, int length, String code) => expectLater(
        runtime.request('media_read', {
          'widgetId': 1,
          'revision': view.revision,
          'range': {'offset': offset, 'length': length},
        }),
        throwsA(isA<CliOperationError>().having((e) => e.code, 'code', code)),
      );
      await rejected(video.length - 1, 2, 'package_resource_range');
      await bridge.dispatch(view.actions.first, observedView: view);
      expect(bridge.view?.text, 'Count: 1');
      expect(opening.source.isOpen, isFalse);
      await rejected(4, 8, 'gui_widget_stale');
      final next = bridge.openMedia(bridge.view!);
      await next.info;
      expect(await next.source.readAt(4, 8), video.sublist(4, 12));
    },
    skip: skip,
  );

  test('the SDK preview stream recovers through the real CLI after a failed build and rejected source', () async {
    final manifest = utf8.encode(jsonEncode(await previewManifest()));
    final script = await File('$package/plugin.js').readAsBytes();
    List<int> frame(Uint8List source) {
      final header = ByteData(16)
        ..setUint32(0, manifest.length)
        ..setUint32(4, source.length);
      return [...header.buffer.asUint8List(), ...manifest, ...source];
    }

    final runtime = CliConnection(preview: true, executable: cli);
    final output = <String>[];
    final errors = <String>[];
    final views = <String?>[];
    final preview = PreviewSession(runtime, (
      input: Stream.fromIterable([
        frame(script),
        Uint8List(16),
        frame(utf8.encode('invalid syntax')),
        frame(script),
      ]),
      send: (line) async => output.add(line),
      report: errors.add,
    ));
    final result = await preview.run(
      showWindow: () async {},
      locale: () => 'en',
      endOfFrame: () async => views.add(preview.bridge.view?.text),
    );
    expect(result, 0);
    expect(output, [
      'ekdys-preview-v2',
      'preview-ready',
      'preview-error',
      'preview-error',
      'preview-ready',
    ]);
    expect(errors, ['script_execution']);
    expect(views, List.filled(4, 'Count: 0'));
    expect(runtime.processId, isNull);
  }, skip: skip);

  test('preview serializes saves with actions and keeps the last accepted instance', () async {
    final runtime = CliConnection(preview: true);
    final bridge = ClientBridge(connection: runtime);
    addTearDown(() async {
      await bridge.close();
      bridge.dispose();
    });
    await runtime.connect(cli);
    expect(runtime.capabilities, {'widget.echo', 'widget.preview'});
    final manifest = await previewManifest();
    final script = await File('$package/plugin.js').readAsString();
    Future<void> save(String source) => bridge.preview(
      PluginFiles(utf8.encode(jsonEncode(manifest)), utf8.encode(source)),
      locale: 'en',
    );
    await save(script);
    expect(bridge.view?.text, 'Count: 0');
    final generation = bridge.widgetGeneration;
    final first = bridge.view!;
    final clicking = bridge.dispatch(first.actions.first);
    final updated = script.replaceFirst('"Increment"', '"Add another"');
    await Future.wait([clicking, save(updated)]);
    expect(bridge.view?.text, 'Count: 1');
    expect(bridge.view?.actions.first.label, 'Add another');
    expect(bridge.widgetGeneration, generation);
    final accepted = bridge.view!;
    await bridge.dispatch(first.actions.first, observedView: first);
    expect(bridge.view, same(accepted));
    await save(script.replaceFirst('count = state.count;', 'count = 0;'));
    expect(bridge.error, 'widget_redraw_state_changed');
    expect(bridge.view, same(accepted));
    await save('invalid syntax');
    expect(bridge.error, 'script_execution');
    expect(bridge.view, same(accepted));
    await bridge.dispatch(accepted.actions.first);
    expect(bridge.view?.text, 'Count: 2');
    await save(
      script.replaceFirst('count = state.count + 1;', 'throw Error();'),
    );
    await bridge.dispatch(bridge.view!.actions.first);
    expect(bridge.error, 'script_execution');
    expect(bridge.view?.text, 'Count: 2');
    await save(script);
    expect(bridge.error, isNull);
    expect(bridge.view?.text, 'Count: 2');
    await bridge.resetPreview(locale: 'en');
    expect(bridge.error, isNull);
    expect(bridge.view?.text, 'Count: 0');
    expect(bridge.widgetGeneration, isNot(generation));
    manifest['permissions'] = [
      {
        'capability': 'client.account.invoke',
        'scope': 'self',
        'purpose': 'Fetch synthetic messages',
        'required': true,
      },
    ];
    manifest['contributions'].add({'type': 'ui.server-connection'});
    await save(script);
    expect(bridge.error, 'gui_required_permission_missing');
    expect(bridge.view?.text, 'Count: 0');
    await bridge.close();
    expect(runtime.processId, isNull);
  }, skip: skip);

  test(
    'a rejected library reports its startup error and allows a fresh launch',
    () async {
      final directory = await Directory.systemTemp.createTemp(
        'ekdys-runtime-startup-',
      );
      addTearDown(() => directory.delete(recursive: true));
      final blocked = File('${directory.path}${Platform.pathSeparator}library');
      await blocked.writeAsString('synthetic non-directory');
      final runtime = CliConnection(pluginDirectory: blocked.path);
      addTearDown(() async {
        await runtime.close();
        runtime.dispose();
      });

      await runtime.connect(cli);
      expect(runtime.status, RuntimeStatus.failed);
      expect(runtime.error, 'plugin_library_unavailable');
      expect(runtime.capabilities, isEmpty);
      expect(runtime.processId, isNull);
      await blocked.delete();

      await runtime.connect(cli);
      expect(runtime.status, RuntimeStatus.ready);
      expect(runtime.capabilities, {'widget.echo', 'plugin.library'});
    },
    skip: skip,
  );

  test('large archive installation reports progress and verifies package boundaries and digests', () async {
    final directory = await Directory.systemTemp.createTemp(
      'ekdys-install-test-',
    );
    addTearDown(() => directory.delete(recursive: true));
    final bridge = ClientBridge(
      connection: CliConnection(pluginDirectory: '${directory.path}/library'),
    );
    addTearDown(() async {
      await bridge.close();
      bridge.dispose();
    });
    await bridge.start(cli);
    final manifest =
        jsonDecode(await File('$package/plugin.json').readAsString()) as Map;
    final original = await File('$package/plugin.js').readAsString();
    final source =
        '''
$original
const originalHandle = globalThis.handle;
globalThis.handle = (input) => {
  const result = originalHandle(input);
  const payload = __ekdysResources.load("sample.bin");
  if (payload.length !== 4 * 1024 * 1024 || payload[0] !== 0) throw Error("resource size");
  const image = __ekdysResources.load("logo.png");
  if (!(image instanceof Uint8Array) || image[0] !== 137 ||
      __ekdysResources.load("../plugin.js") !== null) throw Error("resource");
  image[0] = 0;
  if (__ekdysResources.load("logo.png")[0] !== 137) throw Error("resource copied");
  result.payload.view.text = __ekdysResources.load("labels.txt", { type: "text" });
  return result;
};
''';
    const manifestLimit = 16 * 1024;
    const sourceLimit = 1024 * 1024;
    final labels = utf8.encode('包内资源已读取');
    final image = base64Decode(
      'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGPwyOn6DwAEfAI+naljPAAAAABJRU5ErkJggg==',
    );
    const resourceLimit = 4 * 1024 * 1024;
    final files = {
      'labels.txt': labels,
      'logo.png': image,
      'sample.bin': Uint8List(resourceLimit),
      'tail.bin': Uint8List(
        7 * 1024 * 1024 - labels.length - image.length + 13,
      ),
    };
    const packSize = 8 * 1024 * 1024;
    final resources = packResources(manifest, files, packSize);
    final manifestBytes = utf8.encode(
      jsonEncode(manifest).padRight(manifestLimit),
    );
    final sourceBytes = utf8.encode(source.padRight(sourceLimit));
    expect(manifestBytes, hasLength(manifestLimit));
    expect(sourceBytes, hasLength(sourceLimit));

    Uint8List buildArchive(List<int> script, List<int> bundle) {
      final tar = Archive()
        ..add(ArchiveFile('plugin.json', manifestBytes.length, manifestBytes))
        ..add(ArchiveFile('plugin.js', script.length, script))
        ..add(
          ArchiveFile('resources-0.bin', packSize, bundle.sublist(0, packSize)),
        )
        ..add(
          ArchiveFile(
            'resources-1.bin',
            bundle.length - packSize,
            bundle.sublist(packSize),
          ),
        );
      final compressed = GZipCodec(level: 0).encode(TarEncoder().encode(tar));
      return compressed is Uint8List
          ? compressed
          : Uint8List.fromList(compressed);
    }

    final bytes = buildArchive(sourceBytes, resources);
    expect(bytes.length, greaterThan(10 * 1024 * 1024));
    final fingerprint = BytesBuilder()
      ..add(utf8.encode('Ekdys M1 plugin package\u0000\u0001'));
    for (final bytes in [manifestBytes, sourceBytes]) {
      fingerprint
        ..add((ByteData(8)..setUint64(0, bytes.length)).buffer.asUint8List())
        ..add(bytes);
    }
    final packageDigest = sha256.convert(fingerprint.takeBytes()).toString();
    final archiveDigest = sha256.convert(bytes).toString();
    Future<void> rejectArchive(
      Uint8List data,
      String error, {
      String? expected,
    }) async {
      await expectLater(
        bridge.library.selectPackage(
          PluginArchive(PluginPayload.bytes(data)),
          sha256: expected,
        ),
        throwsA(isA<CliOperationError>().having((e) => e.code, 'code', error)),
      );
    }

    final runtime = bridge.runtime;
    final generation = runtime.generation;
    var requests = 0;
    final tooLargeForVolume = PluginPayload((1 << 53) - 1, (_, count) async {
      requests++;
      throw const FormatException('unexpected_read');
    });
    await expectLater(
      bridge.library.selectPackage(PluginArchive(tooLargeForVolume)),
      throwsA(
        isA<CliOperationError>().having(
          (e) => e.code,
          'code',
          'package_disk_full',
        ),
      ),
    );
    expect(requests, 0);
    final transferred = <PluginProgress>[];
    final broken = PluginPayload(bytes.length, (offset, count) async {
      requests++;
      if (offset != 0) {
        throw const FormatException('provider_closed');
      }
      return bytes.sublist(offset, offset + count);
    });
    await expectLater(
      bridge.library.selectPackage(
        PluginArchive(broken),
        onProgress: transferred.add,
      ),
      throwsA(
        isA<CliOperationError>().having(
          (e) => e.code,
          'code',
          'package_unreadable',
        ),
      ),
    );
    expect(requests, 2);
    expect(transferred.single, (
      stage: PluginStage.reading,
      received: pluginTransferBytes,
      total: bytes.length,
    ));
    expect(runtime.generation, generation);
    expect(runtime.status, RuntimeStatus.ready);
    await bridge.library.refresh();
    expect(bridge.library.items, isEmpty);
    expect(bridge.library.error, isNull);

    await rejectArchive(
      bytes,
      'package_archive_reference_mismatch',
      expected: '0' * 64,
    );
    await rejectArchive(
      buildArchive(
        Uint8List(sourceBytes.length + 1)..setAll(0, sourceBytes),
        resources,
      ),
      'package_archive_too_large',
    );
    final changedResource = Uint8List.fromList(resources)..[0] ^= 1;
    await rejectArchive(
      buildArchive(sourceBytes, changedResource),
      'package_resource_mismatch',
    );
    final stale = await bridge.library.selectPackage(
      PluginArchive(PluginPayload.bytes(bytes)),
    );
    await bridge.library.discardSelection(stale);
    await bridge.library.installSelection(stale, null);
    expect(bridge.library.error, 'package_selection_invalid');
    expect(bridge.library.items, isEmpty);
    final stages = <PluginStage>[];
    bridge.library.progress.addListener(() {
      if (bridge.library.progress.value case final current?) {
        stages.add(current.stage);
      }
    });
    const installStages = [
      PluginStage.reading,
      PluginStage.verifying,
      PluginStage.installing,
    ];
    final installTime = Stopwatch()..start();
    transferred.clear();
    final archive = await bridge.library.selectPackage(
      PluginArchive(PluginPayload.bytes(bytes)),
      sha256: archiveDigest,
      onProgress: transferred.add,
    );
    void expectTransfer(int actualSize) {
      var previous = 0;
      for (final progress in transferred) {
        expect(progress.stage, PluginStage.reading);
        expect(progress.total, actualSize);
        expect(progress.received, greaterThan(previous));
        previous = progress.received!;
      }
      expect(previous, actualSize);
    }

    expectTransfer(bytes.length);
    expect(archive.package.sha256, packageDigest);
    expect(archive.archiveBytes, bytes.length);
    // Expire the owner during the initial progress callback, immediately
    // before the frame. The same candidate and CLI sequence must still work.
    await bridge.library.installSelection(
      archive,
      archiveDigest,
      current: () => stages.isEmpty,
    );
    expect(stages, [PluginStage.reading]);
    expect(bridge.library.error, 'plugin_library_unavailable');
    expect(bridge.library.items, isEmpty);
    stages.clear();
    await bridge.library.installSelection(archive, archiveDigest);
    installTime.stop();
    expect(stages, installStages);
    expect(bridge.library.progress.value, isNull);
    expect(bridge.library.error, isNull);
    expect(bridge.library.items.single.sha256, packageDigest);
    printOnFailure(
      'Local install of ${bytes.length} B took ${installTime.elapsedMilliseconds} ms.',
    );
    expect(bridge.view, isNull);
    final plugin = bridge.library.items.single;
    final startupStages = <PluginStage>[];
    bridge.addListener(() {
      if (bridge.startupStageFor(plugin) case final stage?
          when startupStages.lastOrNull != stage) {
        startupStages.add(stage);
      }
    });
    await bridge.enable(plugin);
    expect(startupStages, [PluginStage.verifying]);
    expect(
      await bridge.consent(bridge.pendingConsent!, echo),
      isTrue,
      reason: bridge.error,
    );
    expect(startupStages, [PluginStage.verifying, PluginStage.starting]);
    expect(bridge.view?.text, '包内资源已读取');
    await bridge.stop();
    await bridge.enable(plugin, review: true);
    expect(bridge.consentReview?.granted, echo.toSet());
    await bridge.consent(bridge.pendingConsent!, null);
    await bridge.enable(plugin);
    expect(bridge.status, BridgeStatus.active);
    expect(startupStages.sublist(startupStages.length - 2), [
      PluginStage.verifying,
      PluginStage.starting,
    ]);
    expect(bridge.pendingConsent, isNull);
    await bridge.stop();
    await bridge.enable(plugin, review: true);
    expect(bridge.consentReview?.granted, echo.toSet());
    expect(await bridge.revokeInstalled(plugin), isNull);
    final current = bridge.library.items.single;
    await bridge.enable(current, review: true);
    expect(bridge.consentReview?.granted, isEmpty);
    await bridge.consent(bridge.pendingConsent!, null);
    await bridge.enable(current);
    expect(await bridge.consent(bridge.pendingConsent!, echo), isTrue);
    await bridge.close();
    await bridge.start(cli);
    final installed = bridge.library.items.single;
    final entry = File(
      '${directory.path}/library/packages/$packageDigest/plugin.js',
    );
    final snapshot = await entry.readAsBytes();
    await entry.writeAsBytes(Uint8List.fromList(snapshot)..[0] ^= 1);
    await bridge.enable(installed);
    expect(bridge.error, 'package_reference_mismatch');
    expect(bridge.view, isNull);
    await entry.writeAsBytes(snapshot);
    final resource = File(
      '${directory.path}/library/packages/$packageDigest/resources-0.bin',
    );
    final resourceSnapshot = await resource.readAsBytes();
    final originalResource = await resource.rename(
      '${directory.path}/verified-resources-0.bin',
    );
    await resource.writeAsBytes(Uint8List.fromList(resourceSnapshot)..[0] ^= 1);
    // Enabling reads only metadata and the authenticated index. Corrupt
    // resource data is refused when the worker first asks for that block.
    await bridge.enable(installed);
    expect(bridge.status, BridgeStatus.consent);
    expect(await bridge.consent(bridge.pendingConsent!, echo), isFalse);
    expect(bridge.error, 'package_resource_mismatch');
    expect(bridge.runtime.status, RuntimeStatus.ready);
    expect(bridge.view, isNull);
    await resource.delete();
    await originalResource.rename(resource.path);
    await bridge.enable(installed);
    expect(bridge.status, BridgeStatus.consent);
    await bridge.stop();
    await bridge.library.uninstall(installed);
    final selected = await Directory('${directory.path}/selected').create();
    await File('${selected.path}/plugin.json').writeAsBytes(manifestBytes);
    await File('${selected.path}/plugin.js').writeAsBytes(sourceBytes);
    await File('${selected.path}/resources-0.bin')
        .writeAsBytes(resources.sublist(0, packSize));
    await File('${selected.path}/resources-1.bin')
        .writeAsBytes(resources.sublist(packSize));
    for (final directoryMode in [true, false]) {
      stages.clear();
      transferred.clear();
      final candidate = await bridge.library.selectPackage(
        directoryMode
            ? PluginPath(selected.path)
            : PluginFiles(
                manifestBytes,
                sourceBytes,
                payload: PluginPayload.bytes(resources),
              ),
        onProgress: transferred.add,
      );
      expectTransfer(directoryMode ? 0 : candidate.package.packageBytes);
      if (!directoryMode) {
        expect(
          transferred.first.received,
          manifestBytes.length + sourceBytes.length,
        );
      }
      expect(
        candidate.package.packageBytes,
        manifestBytes.length + sourceBytes.length + resources.length,
      );
      if (directoryMode) await File('${selected.path}/plugin.js').delete();
      await bridge.library.installSelection(candidate, packageDigest);
      expect(bridge.library.error, isNull);
      expect(stages, installStages);
      final logo = bridge.library.logo(bridge.library.items.single)!;
      expect(logo.value, isNull);
      final loaded = Completer<Uint8List>();
      void observe() {
        if (logo.value case final bytes?) loaded.complete(bytes);
      }

      logo.addListener(observe);
      expect(await loaded.future.timeout(const Duration(seconds: 5)), image);
      await bridge.library.uninstall(bridge.library.items.single);
      expect(logo.value, isNull);
      logo.removeListener(observe);
    }
  }, skip: skip);

  test('cancelled launch and in-flight action cannot revive UI; reconnect is explicit', () async {
    final bridge = ClientBridge();
    addTearDown(() async {
      await bridge.close();
      bridge.dispose();
    });
    final opening = bridge.start(cli);
    await Future<void>.delayed(Duration.zero);
    await bridge.close();
    await opening;
    expect(bridge.runtime.status, RuntimeStatus.disconnected);
    expect(bridge.view, isNull);
    await bridge.start(cli);
    await bridge.open(package);
    await bridge.consent(bridge.pendingConsent!, echo);
    final action = bridge.dispatch(bridge.view!.actions.first);
    expect(bridge.busy, isTrue);
    await bridge.revoke(bridge.view!);
    await action;
    expect(bridge.view, isNull);
    expect(bridge.runtime.status, RuntimeStatus.disconnected);
    await bridge.start(cli);
    await bridge.open(package);
    expect(bridge.status, BridgeStatus.consent);
  }, skip: skip);

  test('one CLI process: rejected package, consent, action, stop, reopen, deny and disconnect', () async {
    final bridge = ClientBridge();
    addTearDown(() async {
      await bridge.close();
      bridge.dispose();
    });
    await bridge.start(cli);
    final runtime = bridge.runtime;
    expect(runtime.status, RuntimeStatus.ready);
    final buildInfo = await Process.run(cli, ['update', 'build-info']);
    expect(buildInfo.exitCode, 0);
    final identity = jsonDecode(buildInfo.stdout as String) as Map;
    expect(runtime.version, identity['version']);
    expect(runtime.capabilities, {'widget.echo'});
    final pid = runtime.processId;
    await bridge.open(Directory.systemTemp.path);
    expect(bridge.status, BridgeStatus.failed);
    expect(runtime.status, RuntimeStatus.ready);
    await bridge.open(package);
    expect(bridge.status, BridgeStatus.consent);
    expect(bridge.view, isNull);
    final oldConsent = bridge.pendingConsent!;
    await bridge.consent(oldConsent, echo);
    expect(bridge.status, BridgeStatus.active);
    expect(bridge.view!.text, 'Count: 0');
    final observed = bridge.view!;
    await bridge.dispatch(
      observed.actions.firstWhere((a) => a.id == 'increment'),
    );
    expect(bridge.view!.text, 'Count: 1');
    expect(bridge.view!.revision, 2);
    await bridge.stop();
    expect(bridge.status, BridgeStatus.disconnected);
    expect(runtime.processId, pid);
    final manifest = await File('$package/plugin.json').readAsBytes();
    final source = await File('$package/plugin.js').readAsBytes();
    final changed = source.sublist(0)..[0] = 32;
    if (changed[0] == source[0]) changed[0] = 10;
    await bridge.openSelected(manifest, changed);
    expect(bridge.status, BridgeStatus.consent);
    expect(bridge.view, isNull);
    expect(await bridge.consent(oldConsent, echo), isFalse);
    await bridge.openSelected(manifest, source);
    expect(await bridge.consent(oldConsent, echo), isFalse);
    expect(bridge.status, BridgeStatus.consent);
    await bridge.consent(bridge.pendingConsent!, echo);
    final current = bridge.view;
    await bridge.dispatch(observed.actions.first, observedView: observed);
    expect(identical(bridge.view, current), isTrue);
    await bridge.revoke(bridge.view!);
    expect(bridge.status, BridgeStatus.revoked);
    await bridge.open(package);
    await bridge.consent(bridge.pendingConsent!, null);
    expect(bridge.status, BridgeStatus.disconnected);
    expect(bridge.view, isNull);
    expect(runtime.processId, pid);
    await bridge.close();
    expect(runtime.processId, isNull);
    expect(runtime.status, RuntimeStatus.disconnected);
  }, skip: skip);

  test('CLI authority rejects stale instances, revisions, repeated consent and cross-session frames', () async {
    final child = await Process.start(cli, ['gui']);
    final reader = FrameReader(child.stdout);
    final errors = child.stderr.drain<void>();
    addTearDown(() async {
      child.kill();
      await child.exitCode;
      await reader.close();
      await errors;
    });
    final hello = await reader.read();
    expect(hello['version'], 1);
    var sequence = 0;
    Future<Map<String, dynamic>> send(
      String operation,
      Map<String, dynamic> fields,
    ) async {
      child.stdin.add(
        encodeFrame({
          'session': hello['session'],
          'sequence': ++sequence,
          'operation': operation,
          ...fields,
        }),
      );
      await child.stdin.flush();
      return reader.read();
    }

    final first = await send('open', {'directory': package});
    final widget = first['widgetId'];
    expect(first['confirmationSeconds'], 60);
    expect(first['lifetimeSeconds'], 1800);
    expect((first['permissions'] as List).single['required'], isTrue);
    expect(
      (await send('consent', {
        'widgetId': widget,
        'selected': echo,
      }))['revision'],
      1,
    );
    expect(
      (await send('consent', {'widgetId': widget, 'selected': echo}))['code'],
      'gui_consent_already_resolved',
    );
    expect(
      (await send('action', {
        'widgetId': widget,
        'revision': 1,
        'action': 'increment',
      }))['revision'],
      2,
    );
    final staleAction = await send('action', {
      'widgetId': widget,
      'revision': 1,
      'action': 'reset',
    });
    expect(staleAction['status'], 'error');
    expect(staleAction['code'], 'stale_widget_action');
    await send('close', {'widgetId': widget});
    final second = await send('open', {'directory': package});
    expect(second['widgetId'], isNot(widget));
    expect(
      (await send('consent', {'widgetId': widget, 'selected': echo}))['code'],
      'gui_widget_stale',
    );
    await send('consent', {'widgetId': second['widgetId'], 'selected': null});
    expect(
      (await send('consent', {
        'widgetId': second['widgetId'],
        'selected': echo,
      }))['code'],
      'gui_widget_unavailable',
    );
    child.stdin.add(
      encodeFrame({
        'session': 'wrong',
        'sequence': ++sequence,
        'operation': 'shutdown',
      }),
    );
    await child.stdin.close();
    expect(await child.exitCode.timeout(const Duration(seconds: 3)), isNot(0));
  }, skip: skip);

  test('invalid old command, failed executable and a killed runtime leave no actionable view', () async {
    final old = await Process.run(cli, ['gui', package]);
    expect(old.exitCode, isNot(0));
    final bridge = ClientBridge();
    addTearDown(() async {
      await bridge.close();
      bridge.dispose();
    });
    await bridge.start(
      '${Directory.systemTemp.path}${Platform.pathSeparator}nonexistent-ekdys-cli',
    );
    expect(bridge.runtime.status, RuntimeStatus.failed);
    await bridge.start(cli);
    await bridge.open(package);
    await bridge.consent(bridge.pendingConsent!, echo);
    final stopped = bridge.runtime.processId!;
    expect(Process.killPid(stopped), isTrue);
    final end = DateTime.now().add(const Duration(seconds: 3));
    while (bridge.runtime.processId != null && DateTime.now().isBefore(end)) {
      await Future<void>.delayed(const Duration(milliseconds: 10));
    }
    expect(bridge.runtime.status, RuntimeStatus.failed);
    expect(bridge.view, isNull);
    await bridge.start(cli);
    await bridge.open(package);
    expect(bridge.status, BridgeStatus.consent);
  }, skip: skip);
  test('shutdown, input EOF and a partial header release the CLI', () async {
    for (final ending in ['shutdown', 'eof', 'partial']) {
      final child = await Process.start(cli, ['gui']);
      final reader = FrameReader(child.stdout);
      final errors = child.stderr.drain<void>();
      try {
        final hello = await reader.read();
        if (ending == 'partial') {
          child.stdin.add([0]);
          await child.stdin.flush();
          expect(
            await child.exitCode.timeout(const Duration(seconds: 5)),
            isNot(0),
          );
        } else if (ending == 'eof') {
          await child.stdin.close();
          expect(await child.exitCode.timeout(const Duration(seconds: 3)), 0);
        } else {
          child.stdin.add(
            encodeFrame({
              'session': hello['session'],
              'sequence': 1,
              'operation': 'shutdown',
            }),
          );
          await child.stdin.flush();
          expect((await reader.read())['status'], 'closed');
          expect(await child.exitCode.timeout(const Duration(seconds: 3)), 0);
        }
      } finally {
        child.kill();
        await child.exitCode;
        await reader.close();
        await errors;
      }
    }
  }, skip: skip);
}
