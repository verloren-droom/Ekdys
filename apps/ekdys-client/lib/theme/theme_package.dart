import 'dart:convert';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:archive/archive.dart';
import 'package:crypto/crypto.dart';

import '../local_image.dart';
import 'theme_config.dart';

const maxThemePackageBytes = 4 * 1024 * 1024;

final class ThemePackage {
  const ThemePackage._(this.config, [this.images = const {}]);
  final ThemeDocument config;
  final Map<String, Uint8List> images;
  int get imageBytes =>
      images.values.fold(0, (size, bytes) => size + bytes.length);

  factory ThemePackage.json(String source) {
    final config = ThemeDocument.read(decodeThemeObject(source));
    if (config.images.isNotEmpty) {
      throw const FormatException('theme_images_require_package');
    }
    return ThemePackage._(config);
  }

  static Future<ThemePackage> zip(
    Uint8List bytes, {
    int imageBudget = maxThemePackageBytes,
  }) async {
    if (bytes.length > maxThemePackageBytes) {
      throw const FormatException('theme_package_size');
    }
    final files = await Isolate.run(() => _unpack(bytes, imageBudget));
    final config = ThemeDocument.read(
      decodeThemeObject(utf8.decode(files.remove('theme.json')!)),
    );
    if (config.images.values.toSet().length != files.length ||
        config.images.values.any((name) => !files.containsKey(name))) {
      throw const FormatException('theme_image_references');
    }
    final paths = <String, String>{};
    final images = <String, Uint8List>{};
    for (final entry in files.entries) {
      final picture = await ThemePicture.read(entry.value);
      if (entry.key.endsWith('.png') != picture.name.endsWith('.png')) {
        throw const FormatException('theme_image_type');
      }
      paths[entry.key] = picture.name;
      images[picture.name] = picture.bytes;
    }
    if (images.isEmpty) return ThemePackage._(config);
    final document = config.withImages({
      for (final entry in config.images.entries) entry.key: paths[entry.value]!,
    });
    final package = ThemePackage._(document, Map.unmodifiable(images));
    await verifyThemeSize(
      document,
      package.imageBytes,
      (name) async => images[name]!,
    );
    return package;
  }

  /// The editor only adds pictures that have passed the same checks as ZIP imports.
  factory ThemePackage.edited(
    ThemeDocument config, {
    ThemePicture? background,
  }) {
    if (background == null) return ThemePackage._(config);
    return ThemePackage._(
      config.withImages({...config.images, 'background': background.name}),
      Map.unmodifiable({background.name: background.bytes}),
    );
  }
}

Map<String, Uint8List> _unpack(Uint8List bytes, int imageBudget) {
  final directory = ZipDirectory();
  final expected = <String, int>{};
  var total = 0;
  var imageBytes = 0;
  for (final header in directory.headers(
    InputMemoryStream(bytes),
    verify: true,
    files: false,
  )) {
    final name = header.filename;
    final mode = (header.externalFileAttributes >> 16) & 0xf000;
    final folder = name == 'assets/';
    if (expected.containsKey(name) ||
        expected.length >= 6 ||
        (mode != 0 && mode != (folder ? 0x4000 : 0x8000)) ||
        header.generalPurposeBitFlag & 1 != 0 ||
        (header.compressionMethod != 0 && header.compressionMethod != 8) ||
        (!folder && name != 'theme.json' && !themeImagePath.hasMatch(name)) ||
        header.uncompressedSize >
            (folder
                ? 0
                : name == 'theme.json'
                ? maxThemeBytes
                : maxLocalImageBytes)) {
      throw const FormatException('theme_package_entry');
    }
    expected[name] = header.uncompressedSize;
    total += header.uncompressedSize;
    if (total > maxThemePackageBytes) {
      throw const FormatException('theme_package_expanded_size');
    }
    if (!folder && name != 'theme.json') {
      // Enforce the batch's remaining read budget before opening any entry.
      if (imageBudget == 0) throw const FormatException('theme_asset_storage');
      imageBytes += header.uncompressedSize;
      if (imageBytes > imageBudget) {
        throw const FormatException('theme_import_size');
      }
    }
  }
  if (directory.filePosition < 0 || !expected.containsKey('theme.json')) {
    throw const FormatException('theme_package_manifest');
  }
  final archive = ZipDecoder().decodeBytes(bytes, verify: true);
  final files = <String, Uint8List>{};
  for (final file in archive) {
    if (!file.isFile && file.name == 'assets/') continue;
    if (!file.isFile ||
        file.isSymbolicLink ||
        expected.remove(file.name) != file.size) {
      throw const FormatException('theme_package_entry');
    }
    final content = file.readBytes();
    if (content == null || content.length != file.size) {
      throw const FormatException('theme_package_entry_size');
    }
    files[file.name] = content;
  }
  expected.remove('assets/');
  if (expected.isNotEmpty) throw const FormatException('theme_package_entry');
  return files;
}

LocalImageFormat themeImageFormat(String path) =>
    path.endsWith('.png') ? LocalImageFormat.png : LocalImageFormat.jpeg;

Future<void> validateThemeImage(String path, Uint8List bytes) async {
  await withLocalImageCodec(
    bytes,
    side: 1,
    formats: {themeImageFormat(path)},
    use: (codec, _) async => (await codec.getNextFrame()).image.dispose(),
  );
}

/// Encoded bytes are detached from the input before the first asynchronous read.
final class ThemePicture {
  const ThemePicture._(this.name, this.bytes);
  final String name;
  final Uint8List bytes;

  static Future<ThemePicture> read(Uint8List source) async {
    if (source.length > maxLocalImageBytes) {
      throw const FormatException('local_image_size');
    }
    final bytes = Uint8List.fromList(source).asUnmodifiableView();
    final extension = LocalImageFormat.png.matches(bytes) ? 'png' : 'jpg';
    final name = 'assets/${sha256.convert(bytes)}.$extension';
    await validateThemeImage(name, bytes);
    return ThemePicture._(name, bytes);
  }
}

/// With at most four images, ZIP headers and paths fit within one manifest
/// budget. Only a near-limit package needs an exact encoding to check it.
Future<void> verifyThemeSize(
  ThemeDocument document,
  int imageBytes,
  Future<Uint8List> Function(String) read,
) async {
  if (imageBytes + 2 * maxThemeBytes <= maxThemePackageBytes) return;
  await encodeThemePackage(document, read);
}

Future<Uint8List> encodeThemePackage(
  ThemeDocument document,
  Future<Uint8List> Function(String) read,
) async {
  final manifest = utf8.encode(jsonEncode(document));
  if (document.images.isEmpty) return manifest;
  final images = <String, Uint8List>{};
  var size = manifest.length;
  for (final name in document.images.values.toSet()) {
    final bytes = await read(name);
    size += bytes.length;
    if (size > maxThemePackageBytes) {
      throw const FormatException('theme_package_size');
    }
    images[name] = bytes;
  }
  return Isolate.run(() => _pack(manifest, images));
}

Uint8List _pack(Uint8List manifest, Map<String, Uint8List> images) {
  final archive = Archive()..add(ArchiveFile.bytes('theme.json', manifest));
  for (final entry in images.entries) {
    // PNG and JPEG are already compressed.
    archive.add(
      ArchiveFile.bytes(entry.key, entry.value)
        ..compression = CompressionType.none,
    );
  }
  final bytes = ZipEncoder().encodeBytes(archive);
  if (bytes.length > maxThemePackageBytes) {
    throw const FormatException('theme_package_size');
  }
  return bytes;
}
