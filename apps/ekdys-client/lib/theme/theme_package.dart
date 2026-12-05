import 'dart:convert';
import 'dart:isolate';
import 'dart:typed_data';

import 'package:archive/archive.dart';

import '../local_image.dart';
import 'theme_config.dart';

const maxThemePackageBytes = 4 * 1024 * 1024;

final class ThemePackage {
  const ThemePackage._(this.config, [this.images = const {}]);
  final ClientThemeConfig config;
  final Map<String, Uint8List> images;

  factory ThemePackage.json(String source) {
    final config = ClientThemeConfig.read(decodeThemeObject(source));
    if (config.images.isNotEmpty) {
      throw const FormatException('theme_images_require_package');
    }
    return ThemePackage._(config);
  }

  static Future<ThemePackage> zip(Uint8List bytes) async {
    final files = await Isolate.run(() => _unpack(bytes));
    final config = ClientThemeConfig.read(
      decodeThemeObject(utf8.decode(files.remove('theme.json')!)),
    );
    if (config.images.values.toSet().length != files.length ||
        config.images.values.any((name) => !files.containsKey(name))) {
      throw const FormatException('theme_image_references');
    }
    for (final entry in files.entries) {
      await validateThemeImage(entry.key, entry.value);
    }
    return ThemePackage._(
      config,
      Map.unmodifiable({
        for (final entry in files.entries)
          entry.key: entry.value.asUnmodifiableView(),
      }),
    );
  }
}

Map<String, Uint8List> _unpack(Uint8List bytes) {
  if (bytes.length > maxThemePackageBytes) {
    throw const FormatException('theme_package_size');
  }
  final directory = ZipDirectory();
  final names = <String>{};
  var total = 0;
  for (final header in directory.headers(
    InputMemoryStream(bytes),
    verify: true,
    files: false,
  )) {
    final name = header.filename;
    final mode = (header.externalFileAttributes >> 16) & 0xf000;
    final folder = name == 'assets/';
    if (!names.add(name) ||
        names.length > 10 ||
        (mode != 0 && mode != (folder ? 0x4000 : 0x8000)) ||
        header.generalPurposeBitFlag & 1 != 0 ||
        (header.compressionMethod != 0 && header.compressionMethod != 8) ||
        (!folder &&
            name != 'theme.json' &&
            !RegExp(r'^assets/[a-zA-Z0-9_-]{1,80}\.(png|jpg|jpeg)$')
                .hasMatch(name)) ||
        header.uncompressedSize >
            (folder
                ? 0
                : name == 'theme.json'
                ? maxThemeBytes
                : maxLocalImageBytes)) {
      throw const FormatException('theme_package_entry');
    }
    total += header.uncompressedSize;
    if (total > maxThemePackageBytes) {
      throw const FormatException('theme_package_expanded_size');
    }
  }
  if (directory.filePosition < 0 || !names.contains('theme.json')) {
    throw const FormatException('theme_package_manifest');
  }
  final archive = ZipDecoder().decodeBytes(bytes, verify: true);
  final files = <String, Uint8List>{};
  for (final file in archive) {
    if (!file.isFile) continue;
    final content = file.readBytes()!;
    if (content.length != file.size) {
      throw const FormatException('theme_package_entry_size');
    }
    files[file.name] = content;
  }
  return files;
}

Future<void> validateThemeImage(String path, Uint8List bytes) async {
  await withLocalImageCodec(
    bytes,
    side: 1,
    formats: {
      path.endsWith('.png') ? LocalImageFormat.png : LocalImageFormat.jpeg,
    },
    use: (codec, _) async => (await codec.getNextFrame()).image.dispose(),
  );
}
