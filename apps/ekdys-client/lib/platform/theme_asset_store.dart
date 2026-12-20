import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';

import '../local_image.dart';
import '../theme/theme_assets.dart';

/// Only content-addressed files in the application's appearance directory.
final class ThemeAssetStore extends ThemeImageStore {
  const ThemeAssetStore(this.directory);
  final Directory directory;

  File file(String name) {
    if (!storedThemeImage.hasMatch(name)) {
      throw const FormatException('theme_stored_image_path');
    }
    return File.fromUri(directory.uri.resolve(name.substring(7)));
  }

  Future<void> _checkDirectory() async {
    if (await FileSystemEntity.type(directory.path, followLinks: false) !=
        FileSystemEntityType.directory) {
      throw const FileSystemException('theme_asset_directory');
    }
  }

  @override
  Future<void> install(
    Map<String, Uint8List> pictures, {
    required int limit,
    required Set<String> created,
  }) async {
    await directory.create(recursive: true);
    await _checkDirectory();
    var stored = 0;
    await for (final entry in directory.list(followLinks: false)) {
      if (entry is File) stored += await entry.length();
    }
    for (final MapEntry(:key, :value) in pictures.entries) {
      final target = file(key);
      if (await FileSystemEntity.type(target.path, followLinks: false) !=
          FileSystemEntityType.notFound) {
        await read(key);
        continue;
      }
      stored += value.length;
      if (stored > limit) {
        throw const FormatException('theme_assets_storage_limit');
      }
      // Readers should never observe a partially written digest. The library
      // serializes installs, and staging stays on the target filesystem.
      final staging = await directory.createTemp('.incoming-');
      try {
        final prepared = File.fromUri(staging.uri.resolve('image'));
        await prepared.writeAsBytes(value, flush: true);
        if (await FileSystemEntity.type(target.path, followLinks: false) !=
            FileSystemEntityType.notFound) {
          await read(key);
          continue;
        }
        await prepared.rename(target.path);
        created.add(key);
      } finally {
        await staging.delete(recursive: true);
      }
    }
  }

  @override
  Future<Uint8List> read(String name) async {
    await _checkDirectory();
    final target = file(name);
    if (await FileSystemEntity.type(target.path, followLinks: false) !=
        FileSystemEntityType.file) {
      throw const FormatException('theme_stored_image');
    }
    final input = await target.open();
    late final Uint8List bytes;
    try {
      final length = await input.length();
      if (length < 1 || length > maxLocalImageBytes) {
        throw const FormatException('theme_stored_image');
      }
      bytes = await input.read(length);
      if (bytes.length != length || await input.readByte() != -1) {
        throw const FormatException('theme_stored_image');
      }
    } finally {
      await input.close();
    }
    if (!name.startsWith('assets/${sha256.convert(bytes)}.')) {
      throw const FormatException('theme_stored_image_digest');
    }
    return bytes;
  }

  @override
  Future<void> remove(String name) async {
    await _checkDirectory();
    final target = file(name);
    final type = await FileSystemEntity.type(target.path, followLinks: false);
    if (type == FileSystemEntityType.notFound) return;
    if (type != FileSystemEntityType.file) {
      throw const FormatException('theme_stored_image');
    }
    await target.delete();
  }
}
