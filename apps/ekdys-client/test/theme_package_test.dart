import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';
import 'dart:ui' as ui;

import 'package:archive/archive.dart';
import 'package:ekdys_client/theme/theme_assets.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/local_image.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/theme/theme_files.dart';
import 'package:file_selector/file_selector.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:shared_preferences/shared_preferences.dart';

class _ThemePreferences implements SharedPreferencesAsync {
  final _values = <String, String>{};
  String? get source => _values['appearance.themes'];

  @override
  Future<String?> getString(String key) async => _values[key];

  @override
  Future<void> setString(String key, String value) async =>
      _values[key] = value;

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
    'theme images bound both decoded axes and reuse nearby window sizes',
    () async {
      final directory = Directory.systemTemp.createTempSync(
        'ekdys-theme-decode-',
      );
      addTearDown(() => directory.deleteSync(recursive: true));
      final store = ThemeAssetStore(directory);
      final path = 'assets/${'a' * 64}.png';
      final recorder = ui.PictureRecorder();
      ui.Canvas(recorder)
          .drawColor(const ui.Color(0xff112233), ui.BlendMode.src);
      final picture = recorder.endRecording();
      final image = await picture.toImage(512, 4096);
      picture.dispose();
      final png = await image.toByteData(format: ui.ImageByteFormat.png);
      image.dispose();
      store.file(path).writeAsBytesSync(png!.buffer.asUint8List());
      final background = store.image(path, 800, background: true);
      final resized = store.image(path, 1000, background: true);
      const config = ImageConfiguration.empty;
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
      expect(
        await decode(ResizeImage(FileImage(store.file(path)), width: 64)),
        const Size(64, 512),
      );
    },
  );

  test('standalone file import requires theme.json and keeps every appearance section together', () async {
    for (final name in ['forest.json', 'Theme.json', 'shortcuts.json']) {
      await expectLater(
        readThemeFiles([XFile.fromData(Uint8List(0), path: name)]),
        throwsFormatException,
      );
    }
    final file = File('themes/forest/theme.json');
    final themes = await readThemeFiles([XFile(file.path, name: 'theme.json')]);
    final config = themes.single.config;
    expect(config.name, 'Forest');
    expect(config.controls.isEmpty, isFalse);
    expect(config.badges.maxCount, 99);
    expect(config.icon('settings'), isNotNull);
    final memoryBacked = XFile.fromData(
      file.readAsBytesSync(),
      path: file.path,
    );
    final loaded = await readThemeFiles([memoryBacked]);
    expect(loaded.single.config.toJson(), config.toJson());
  });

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
    final restored = ThemeLibrary.restore(saved, assets: store);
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

  test('saved themes validate their images when selected', () async {
    final directory = await Directory.systemTemp.createTemp(
      'ekdys-theme-start-',
    );
    addTearDown(() => directory.delete(recursive: true));
    final store = ThemeAssetStore(directory);
    final preferences = _ThemePreferences();
    final installed = ThemeLibrary(
      assets: store,
      persist: (value) => preferences.setString('appearance.themes', value),
    );
    addTearDown(installed.dispose);
    await installed.importPackages([
      await ThemePackage.zip(bundle(source, {'assets/paper.png': image})),
    ]);
    final picture = installed.themes.last;
    final file = store.file(picture.config.images['background']!);
    await file.writeAsBytes([1, 2, 3]);

    final restored = await ThemeLibrary.load(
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
    final recovered = await ThemeLibrary.load(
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
