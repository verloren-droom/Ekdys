import 'dart:io';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:flutter/widgets.dart';

import 'theme_config.dart';
import '../local_image.dart';
import 'theme_package.dart';

/// Public appearance files only, separate from preferences and business storage.
final class ThemeAssetStore {
  const ThemeAssetStore(this.directory);
  final Directory directory;
  static const maxStoredBytes = 32 * 1024 * 1024;

  File file(String name) {
    if (!RegExp(r'^assets/[a-f0-9]{64}\.(png|jpg|jpeg)$').hasMatch(name)) {
      throw const FormatException('theme_stored_image_path');
    }
    return File('${directory.path}/${name.substring(7)}');
  }

  ResizeImage image(
    String name,
    double physicalSide, {
    required bool background,
  }) {
    // Resize events in the same band reuse a background. The fit policy also
    // bounds the long edge of portrait images without distorting their shape.
    final pixels = background
        ? (physicalSide / 512).ceil().clamp(1, 4) * 512
        : physicalSide.ceil().clamp(1, 128);
    return ResizeImage(
      FileImage(file(name)),
      width: pixels,
      height: pixels,
      policy: ResizeImagePolicy.fit,
    );
  }

  Future<ClientThemeConfig> install(ThemePackage package) async {
    if (package.images.isEmpty) return package.config;
    await directory.create(recursive: true);
    if (await FileSystemEntity.type(directory.path, followLinks: false) !=
        FileSystemEntityType.directory) {
      throw const FileSystemException('theme_asset_directory');
    }
    var stored = 0;
    await for (final entry in directory.list(followLinks: false)) {
      if (entry is File) stored += await entry.length();
    }
    final paths = <String, String>{};
    for (final entry in package.images.entries) {
      final digest = sha256.convert(entry.value).toString();
      final name = 'assets/$digest.${entry.key.split('.').last}';
      final target = file(name);
      if (await FileSystemEntity.type(target.path, followLinks: false) !=
          FileSystemEntityType.notFound) {
        await verify(name);
      } else {
        stored += entry.value.length;
        if (stored > maxStoredBytes) {
          throw const FormatException('theme_assets_storage_limit');
        }
        await target.writeAsBytes(entry.value, flush: true);
      }
      paths[entry.key] = name;
    }
    return ClientThemeConfig.read({
      ...package.config.toJson(),
      'images': {
        for (final entry in package.config.images.entries)
          entry.key: paths[entry.value],
      },
    });
  }

  Future<void> verify(String name) async {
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
    await validateThemeImage(name, bytes);
  }

  Future<void> removeUnused(Set<String> retained) async {
    if (!await directory.exists()) return;
    await for (final entry in directory.list(followLinks: false)) {
      final name = 'assets/${entry.uri.pathSegments.last}';
      if (entry is File &&
          RegExp(r'^assets/[a-f0-9]{64}\.(png|jpg|jpeg)$').hasMatch(name) &&
          !retained.contains(name)) {
        await entry.delete();
      }
    }
  }
}

class ThemeAssets extends InheritedWidget {
  const ThemeAssets({super.key, required this.store, required super.child});
  final ThemeAssetStore? store;

  static ThemeAssetStore? of(BuildContext context) =>
      context.dependOnInheritedWidgetOfExactType<ThemeAssets>()?.store;

  @override
  bool updateShouldNotify(ThemeAssets oldWidget) => store != oldWidget.store;
}

/// Images are decoded only when displayed, to a bounded display resolution.
class ThemeImage extends StatelessWidget {
  const ThemeImage({
    super.key,
    required this.path,
    this.size,
    this.background = false,
    this.fallback = const SizedBox.shrink(),
  });
  final String path;
  final double? size;
  final bool background;
  final Widget fallback;

  @override
  Widget build(BuildContext context) {
    final store = ThemeAssets.of(context);
    if (store == null) return fallback;
    final logicalSide = size ?? MediaQuery.sizeOf(context).longestSide;
    return ExcludeSemantics(
      child: Image(
        image: store.image(
          path,
          logicalSide * MediaQuery.devicePixelRatioOf(context),
          background: background,
        ),
        width: size,
        height: size,
        fit: background ? BoxFit.cover : BoxFit.contain,
        opacity: background ? const AlwaysStoppedAnimation(0.16) : null,
        gaplessPlayback: false,
        errorBuilder: (_, _, _) => fallback,
      ),
    );
  }
}
