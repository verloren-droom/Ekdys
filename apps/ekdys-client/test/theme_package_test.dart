import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:archive/archive.dart';
import 'package:ekdys_client/platform/theme_asset_store.dart';
import 'package:ekdys_client/platform/theme_picker.dart';
import 'package:ekdys_client/platform/theme_preferences.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/local_image.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/theme/theme_files.dart';
import 'package:file_selector/file_selector.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'support/client_theme.dart';

class _PreferenceIO {
  int writes = 0;
  bool failRead = false;
  bool failWrite = false;
  bool failReply = false;
}

class _ThemePreferences implements SharedPreferencesAsync {
  final _values = <String, String>{};
  final io = _PreferenceIO();
  String? get source => _values[themeCatalogKey];

  @override
  Future<String?> getString(String key) async {
    if (io.failRead) throw StateError('read_unavailable');
    return _values[key];
  }

  @override
  Future<void> setString(String key, String value) async {
    io.writes++;
    if (io.failWrite) throw StateError('write_failed');
    _values[key] = value;
    if (io.failReply) throw StateError('reply_lost');
  }

  @override
  dynamic noSuchMethod(Invocation invocation) => super.noSuchMethod(invocation);
}

Uint8List bundle(String manifest, Map<String, List<int>> files) {
  final archive = Archive()..add(ArchiveFile.string('theme.json', manifest));
  for (final entry in files.entries) {
    archive.add(ArchiveFile(entry.key, entry.value.length, entry.value));
  }
  return Uint8List.fromList(ZipEncoder().encode(archive));
}

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  final image = File('../../tests/fixtures/client-ui/swatch.png')
      .readAsBytesSync();
  const source =
      '{"name":"Picture","images":{"background":"assets/paper.png","settings":"assets/paper.png"}}';

  test(
    'documented theme examples import and Paper matches its sources',
    () async {
      final guide = File('themes/FORMAT.md').readAsStringSync();
      final examples = RegExp(r'```json\s+([\s\S]*?)```').allMatches(guide);
      expect(examples, isNotEmpty);
      final paper = File('themes/paper.zip').readAsBytesSync();
      final archive = ZipDecoder().decodeBytes(paper);
      for (final path in ['theme.json', 'assets/paper.png']) {
        expect(
          archive.findFile(path)?.content,
          File('themes/paper/$path').readAsBytesSync(),
        );
      }
      final manifest = jsonDecode(
        File('themes/paper/theme.json').readAsStringSync(),
      );
      final packaged = await ThemePackage.zip(paper);
      expect(packaged.config.name, manifest['name']);
      expect(packaged.images, isNotEmpty);
      for (final example in examples) {
        final source = example.group(1)!;
        final config = jsonDecode(source) as Map<String, dynamic>;
        if (config.containsKey('images')) {
          expect(config, manifest);
        } else {
          expect(ThemePackage.json(source).config.name, config['name']);
        }
      }
      for (final path in ['themes/forest/theme.json', 'themes/tidal.json']) {
        expect(
          ThemePackage.json(File(path).readAsStringSync()).config.name,
          isNotEmpty,
        );
      }
    },
  );

  test(
    'theme images bound both decoded axes and reuse nearby window sizes',
    () async {
      final directory = Directory.systemTemp.createTempSync(
        'ekdys-theme-decode-',
      );
      addTearDown(() => directory.deleteSync(recursive: true));
      final store = ThemeAssetStore(directory);

      final recorder = ui.PictureRecorder();
      ui.Canvas(recorder)
          .drawColor(const ui.Color(0xff112233), ui.BlendMode.src);
      final picture = recorder.endRecording();
      final image = await picture.toImage(512, 4096);
      picture.dispose();
      final png = await image.toByteData(format: ui.ImageByteFormat.png);
      image.dispose();
      final bytes = png!.buffer.asUint8List();
      final path = (await ThemePicture.read(bytes)).name;
      store.file(path).writeAsBytesSync(bytes);
      final background = store.image(path, 800, background: true);
      final resized = store.image(path, 1000, background: true);
      const config = ImageConfiguration.empty;
      expect(background, resized);
      expect(background.hashCode, resized.hashCode);
      expect(
        await background.obtainKey(config),
        await resized.obtainKey(config),
      );
      final icon = store.image(path, 64, background: false);
      Future<Size> decode(ImageProvider provider) async {
        final stream = provider.resolve(config);
        final result = Completer<Size>();
        final listener = ImageStreamListener((info, _) {
          result.complete(
            Size(info.image.width.toDouble(), info.image.height.toDouble()),
          );
          info.dispose();
        }, onError: result.completeError);
        stream.addListener(listener);
        try {
          return await result.future;
        } finally {
          stream.removeListener(listener);
        }
      }

      expect(await decode(icon), const Size(8, 64));
      final key = await icon.obtainKey(config);
      expect(imageCache.statusForKey(key).untracked, isTrue);
      // A failed lookup should not keep a stale pending stream after repair.
      store.file(path).writeAsBytesSync([0]);
      await expectLater(decode(icon), throwsFormatException);
      expect(imageCache.statusForKey(key).untracked, isTrue);
      store.file(path).writeAsBytesSync(bytes);
      expect(await decode(icon), const Size(8, 64));
      expect(
        await decode(ResizeImage(FileImage(store.file(path)), width: 64)),
        const Size(64, 512),
      );
    },
  );

  test('standalone JSON can be renamed and keeps every appearance section together', () async {
    for (final name in ['forest.txt', 'theme.json.bak', 'shortcuts']) {
      await expectLater(
        readThemeFiles([XFile.fromData(Uint8List(0), path: name)]),
        throwsFormatException,
      );
    }
    final file = File('themes/forest/theme.json');
    final themes = await readThemeFiles([XFile(file.path, name: 'theme.json')]);
    final config = themes.single.config;
    expect(config.name, 'Forest');
    final appearance = config.resolve(Brightness.light);
    expect(appearance.controls.isEmpty, isFalse);
    expect(appearance.badges.maxCount, 99);
    expect(appearance.icon('settings'), isNotNull);
    final memoryBacked = XFile.fromData(
      file.readAsBytesSync(),
      path: file.path,
    );
    final loaded = await readThemeFiles([memoryBacked]);
    expect(loaded.single.config.toJson(), config.toJson());
  });

  test('batch reads and retained image budgets are independent', () async {
    final plain = utf8.encode('{"name":"Plain"}');
    XFile file() => XFile.fromData(plain, path: 'Blue.json');
    final limits = ThemeLimits(importBytes: plain.length, imageBytes: 0);
    final packages = await readThemeFiles([file()], limits: limits);
    await expectLater(
      readThemeBytes(
        'Blue.json',
        plain,
        limits: ThemeLimits(importBytes: plain.length - 1),
      ),
      throwsFormatException,
    );
    final library = ThemeLibrary(limits: limits);
    addTearDown(library.dispose);
    await library.importPackages(packages);
    expect(library.themes.last.name, 'Plain');
    await expectLater(
      readThemeFiles([file(), file()], limits: limits),
      throwsFormatException,
    );
  });

  test(
    'a zero image budget preserves prior themes and accepts plain ZIPs',
    () async {
      const disabled = ThemeLimits(imageBytes: 0);
      final directory = await Directory.systemTemp.createTemp('ekdys-plain-');
      addTearDown(() => directory.delete(recursive: true));
      final store = ThemeAssetStore(directory);
      final preferences = _ThemePreferences();
      final original = await loadThemeLibrary(
        storage: preferences,
        assets: store,
      );
      addTearDown(original.dispose);
      final bytes = bundle(source, {'assets/paper.png': image});
      final picture = await ThemePackage.zip(bytes);
      await original.importPackages([picture]);
      await original.apply(1);
      final saved = preferences.source!;
      final previous = directory.listSync().single as File;
      final plain = await loadThemeLibrary(
        storage: preferences,
        assets: store,
        limits: disabled,
      );
      addTearDown(plain.dispose);
      expect(plain.activeId, 0);
      expect(plain.assets, isNull);
      expect(plain.loadFailed, isTrue);
      expect(plain.themes.last.name, 'Picture');
      expect(preferences.source, saved);
      expect(previous.readAsBytesSync(), image);
      await expectLater(plain.apply(1), throwsFormatException);
      await expectLater(
        readThemeBytes('paper.zip', bytes, limits: disabled),
        throwsA(
          isA<FormatException>().having(
            (e) => e.message,
            'reason',
            'theme_asset_storage',
          ),
        ),
      );
      await expectLater(
        ThemePackage.zip(bytes, imageBudget: image.length - 1),
        throwsA(
          isA<FormatException>().having(
            (e) => e.message,
            'reason',
            'theme_import_size',
          ),
        ),
      );
      expect(preferences.source, saved);
      await plain.importPackages([
        await readThemeBytes(
          'plain.zip',
          bundle('{"name":"Sky"}', {}),
          limits: disabled,
        ),
      ]);
      await plain.apply(2);
      expect(plain.active.name, 'Sky');
      expect(previous.readAsBytesSync(), image);
      await plain.remove(1);
      expect(directory.listSync(), isEmpty);
      await expectLater(plain.importPackages([picture]), throwsFormatException);
      expect(directory.listSync(), isEmpty);
    },
  );

  test(
    'a partial install rolls back newly staged images and keeps prior files',
    () async {
      final directory = await Directory.systemTemp.createTemp('ekdys-partial-');
      addTearDown(() => directory.delete(recursive: true));
      final store = ThemeAssetStore(directory);
      final paper = await ThemePackage.zip(
        await File('themes/paper.zip').readAsBytes(),
      );
      final second = await ThemePackage.zip(
        bundle(source, {'assets/paper.png': image}),
      );
      expect(paper.images, isNot(contains(second.images.keys.single)));
      final previous = File.fromUri(directory.uri.resolve('retained'))
        ..writeAsStringSync('local');
      final bytes = paper.images.values.fold(
        0,
        (sum, data) => sum + data.length,
      );
      final library = ThemeLibrary(
        assets: store,
        limits: ThemeLimits(imageBytes: bytes + previous.lengthSync()),
        persist: (_) async => fail('partial install must not be committed'),
      );
      addTearDown(library.dispose);
      await expectLater(
        library.importPackages([paper, second]),
        throwsFormatException,
      );
      expect(library.themes, hasLength(1));
      expect(library.cleanupFailed, isFalse);
      expect(directory.listSync().single.path, previous.path);
      expect(previous.readAsStringSync(), 'local');
    },
  );

  test('ZIP requires exactly named theme.json at root and accepts a resource-free manifest', () async {
    for (final path in [
      'Theme.json',
      'nested/theme.json',
      'assets/theme.json',
      'other.json',
    ]) {
      final archive = Archive()
        ..add(ArchiveFile.string(path, '{"name":"Wrong"}'));
      await expectLater(
        ThemePackage.zip(Uint8List.fromList(ZipEncoder().encode(archive))),
        throwsFormatException,
      );
    }
    final empty = Uint8List.fromList(ZipEncoder().encode(Archive()));
    await expectLater(ThemePackage.zip(empty), throwsFormatException);
    final valid = await ThemePackage.zip(bundle('{"name":"Minimal"}', {}));
    expect(valid.config.name, 'Minimal');
    expect(valid.images, isEmpty);
    final pictured = await ThemePackage.zip(
      bundle(source, {'assets/paper.png': image}),
    );
    expect(() => pictured.images.values.single[0] = 0, throwsUnsupportedError);
  });

  test('resource packages retain shared images until the last inactive theme is removed', () async {
    final directory = await Directory.systemTemp.createTemp(
      'ekdys-theme-test-',
    );
    addTearDown(() => directory.delete(recursive: true));
    final store = ThemeAssetStore(directory);
    var saved = '';
    var fail = false;
    final library = ThemeLibrary(
      assets: store,
      persist: (value) async {
        if (fail) throw StateError('save_failed');
        saved = value;
      },
    );
    addTearDown(library.dispose);
    final package = await ThemePackage.zip(
      bundle(source, {'assets/paper.png': image}),
    );
    await library.importPackages([package]);
    await library.apply(1);
    final path = library.active.images['background']!;
    await store.verify(path);
    expect(directory.listSync().length, 1);
    final restored = await loadTestThemes(saved, assets: store);
    addTearDown(restored.dispose);
    expect(restored.active.images['settings'], path);
    await expectLater(library.remove(1), throwsStateError);
    await library.importPackages([
      await ThemePackage.zip(
        bundle(source.replaceFirst('Picture', 'Second'), {
          'assets/paper.png': image,
        }),
      ),
    ]);
    expect(directory.listSync().length, 1);
    fail = true;
    await expectLater(library.apply(2), throwsStateError);
    expect(library.activeId, 1);
    expect(await store.file(path).exists(), isTrue);
    fail = false;
    await library.apply(0);
    await library.remove(1);
    expect(await store.file(path).exists(), isTrue);
    await library.remove(2);
    expect(await store.file(path).exists(), isFalse);
  });

  test(
    'Paper ZIP exports one verified copy per digest and reimports intact',
    () async {
      final directory = await Directory.systemTemp.createTemp('ekdys-paper-');
      addTearDown(() => directory.delete(recursive: true));
      final store = ThemeAssetStore(directory);
      final library = ThemeLibrary(assets: store);
      addTearDown(library.dispose);
      final paper = await ThemePackage.zip(
        await File('themes/paper.zip').readAsBytes(),
      );
      await library.importPackages([paper]);
      await library.apply(1);
      final first = library.selected;
      final path = first.config.images['background']!;
      final shared = first.config.withImages({
        'settings': path,
        'background': path,
      });
      await library.save(first, ThemePackage.edited(shared));
      final exported = await library.export(library.selected);
      final restored = await readThemeBytes('Share.ZIP', exported);
      expect(restored.config.toJson(), shared.toJson());
      expect(restored.images.keys, [path]);
      expect(restored.images[path], paper.images[path]);
      expect(directory.listSync(), hasLength(1));
      final config = restored.config.withImages({});
      await library.save(library.selected, ThemePackage.edited(config));
      expect(directory.listSync(), isEmpty);
      expect(
        ThemePackage.json(utf8.decode(await library.export(library.selected)))
            .config
            .images,
        isEmpty,
      );
    },
  );

  test('uncertain preference commits keep both sets of assets until reconciliation', () async {
    final directory = await Directory.systemTemp.createTemp('ekdys-uncertain-');
    addTearDown(() => directory.delete(recursive: true));
    final store = ThemeAssetStore(directory);
    final preferences = _ThemePreferences();
    final library = await loadThemeLibrary(storage: preferences, assets: store);
    addTearDown(library.dispose);
    final packaged = await ThemePackage.zip(
      bundle(source, {'assets/paper.png': image}),
    );
    final path = packaged.images.keys.single;
    preferences.io.failWrite = true;
    await expectLater(library.importPackages([packaged]), throwsStateError);
    expect(directory.listSync(), isEmpty);
    expect(library.reloadRequired, isFalse);
    preferences.io
      ..failWrite = false
      ..failReply = true;
    await library.importPackages([packaged]);
    expect(library.themes.length, 2);
    expect(preferences.io.writes, 2);
    expect(store.file(path).existsSync(), isTrue);
    preferences.io.failRead = true;
    await expectLater(library.remove(1), throwsA(isA<ThemeWriteUnconfirmed>()));
    expect(library.reloadRequired, isTrue);
    expect(library.themes, hasLength(2));
    expect(store.file(path).existsSync(), isTrue);
    await expectLater(library.apply(1), throwsA(isA<ThemeWriteUnconfirmed>()));
    await expectLater(library.apply(0), throwsA(isA<ThemeWriteUnconfirmed>()));
    await expectLater(
      library.importPackages([packaged]),
      throwsA(isA<ThemeWriteUnconfirmed>()),
    );
    expect(library.canExport(library.selected), isFalse);
    await expectLater(library.reload(), throwsStateError);
    expect(preferences.io.writes, 3);
    preferences.io.failRead = false;
    await library.reload();
    expect(library.reloadRequired, isFalse);
    expect(library.themes, hasLength(1));
    expect(store.file(path).existsSync(), isFalse);
    preferences.io.failRead = true;
    await expectLater(
      library.importPackages([packaged]),
      throwsA(isA<ThemeWriteUnconfirmed>()),
    );
    expect(store.file(path).existsSync(), isTrue);
    expect(library.themes, hasLength(1));
    preferences.io.failRead = false;
    await library.reload();
    expect(store.file(path).existsSync(), isTrue);
    expect(library.themes, hasLength(2));
    expect(preferences.io.writes, 4);
  });

  test('failed reads cannot overwrite a catalog and a small asset budget is atomic', () async {
    final directory = await Directory.systemTemp.createTemp('ekdys-limits-');
    addTearDown(() => directory.delete(recursive: true));
    final store = ThemeAssetStore(directory);
    final preferences = _ThemePreferences();
    preferences.io.failRead = true;
    final library = await loadThemeLibrary(
      storage: preferences,
      assets: store,
      limits: ThemeLimits(imageBytes: image.length - 1),
    );
    addTearDown(library.dispose);
    expect(library.reloadRequired, isTrue);
    final plain = ThemePackage.json('{"name":"Ink"}');
    await expectLater(
      library.importPackages([plain]),
      throwsA(isA<ThemeWriteUnconfirmed>()),
    );
    expect(preferences.io.writes, 0);
    preferences.io.failRead = false;
    await library.reload();
    final packaged = await ThemePackage.zip(
      bundle(source, {'assets/paper.png': image}),
    );
    await expectLater(
      library.importPackages([plain, packaged]),
      throwsFormatException,
    );
    expect(library.themes, hasLength(1));
    expect(preferences.io.writes, 0);
    expect(directory.listSync(), isEmpty);
    await library.importPackages([plain]);
    expect(preferences.io.writes, 1);
  });

  test('saved themes validate their images when selected', () async {
    final directory = await Directory.systemTemp.createTemp(
      'ekdys-theme-start-',
    );
    addTearDown(() => directory.delete(recursive: true));
    final store = ThemeAssetStore(directory);
    final preferences = _ThemePreferences();
    final installed = ThemeLibrary(
      assets: store,
      persist: (value) => preferences.setString(themeCatalogKey, value),
    );
    addTearDown(installed.dispose);
    await installed.importPackages([
      await ThemePackage.zip(bundle(source, {'assets/paper.png': image})),
    ]);
    final picture = installed.themes.last;
    final file = store.file(picture.config.images['background']!);
    await file.writeAsBytes([1, 2, 3]);

    final restored = await loadThemeLibrary(
      assets: store,
      storage: preferences,
    );
    addTearDown(restored.dispose);
    expect(restored.activeId, 0);
    expect(restored.loadFailed, isFalse);
    expect(restored.themes, hasLength(2));
    final saved = preferences.source;
    await expectLater(restored.apply(picture.id), throwsFormatException);
    expect(restored.activeId, 0);
    expect(preferences.source, saved);

    await file.writeAsBytes(image);
    await restored.apply(picture.id);
    final selected = preferences.source;
    await file.writeAsBytes([1, 2, 3]);
    final recovered = await loadThemeLibrary(
      assets: store,
      storage: preferences,
    );
    addTearDown(recovered.dispose);
    expect(recovered.activeId, 0);
    expect(recovered.loadFailed, isTrue);
    expect(recovered.themes, hasLength(2));
    expect(preferences.source, selected);
  });

  test('resource import rejects traversal, links, mismatches and expansion before recovery', () async {
    for (final file in [
      '../paper.png',
      '/paper.png',
      'assets/../paper.png',
      'assets/paper.svg',
    ]) {
      await expectLater(
        ThemePackage.zip(bundle(source, {file: image})),
        throwsFormatException,
      );
    }
    await expectLater(
      ThemePackage.zip(bundle(source, {})),
      throwsFormatException,
    );
    await expectLater(
      ThemePackage.zip(
        bundle('{"name":"Plain"}', {'assets/unused.png': image}),
      ),
      throwsFormatException,
    );
    await expectLater(
      ThemePackage.zip(
        bundle(source, {'assets/paper.png': utf8.encode('<svg/>')}),
      ),
      throwsFormatException,
    );
    await expectLater(
      ThemePackage.zip(
        bundle(source, {'assets/paper.png': Uint8List(maxLocalImageBytes + 1)}),
      ),
      throwsFormatException,
    );
    final linked = Archive()
      ..add(ArchiveFile.string('theme.json', source))
      ..add(ArchiveFile.symlink('assets/paper.png', '/private/data'));
    await expectLater(
      ThemePackage.zip(Uint8List.fromList(ZipEncoder().encode(linked))),
      throwsFormatException,
    );
    expect(() => ThemePackage.json(source), throwsFormatException);
    expect(
      (await ThemePackage.zip(bundle(source, {'assets/paper.png': image})))
          .config
          .name,
      'Picture',
    );
  });
}
