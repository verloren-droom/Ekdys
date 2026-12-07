import 'dart:convert';
import 'dart:math';
import 'dart:typed_data';

import 'package:file_selector/file_selector.dart';

import '../selected_file.dart';
import 'theme_assets.dart';
import 'theme_config.dart';
import 'theme_library.dart';
import 'theme_package.dart';

Future<List<ThemePackage>> selectThemeFiles() async {
  final files = await openFiles(
    acceptedTypeGroups: const [
      XTypeGroup(
        label: 'JSON / ZIP',
        extensions: ['json', 'zip'],
        mimeTypes: ['application/json', 'application/zip'],
        uniformTypeIdentifiers: ['public.json', 'public.zip-archive'],
      ),
    ],
  );
  return readThemeFiles(files);
}

/// File selection and bounded parsing share the same manifest rules.
Future<List<ThemePackage>> readThemeFiles(List<XFile> files) async {
  if (files.length > ThemeLibrary.maxThemes) {
    throw const FormatException('theme_limit');
  }
  final sources = <ThemePackage>[];
  var total = 0;
  for (final file in files) {
    final type = _ThemeFileType.fromName(file.name);
    final bytes = await readSelectedFile(
      file,
      limit: min(type.limit, ThemeAssetStore.maxStoredBytes - total),
      error: 'theme_size',
    );
    total += bytes.length;
    sources.add(await type.parse(bytes));
  }
  return sources;
}

Future<List<ThemePackage>> readThemePaths(List<String> paths) =>
    readThemeFiles([for (final path in paths) XFile(path)]);

Future<ThemePackage> readThemeBytes(String name, Uint8List bytes) =>
    _ThemeFileType.fromName(name).parse(bytes);

enum _ThemeFileType {
  json(maxThemeBytes),
  zip(maxThemePackageBytes);

  const _ThemeFileType(this.limit);
  final int limit;

  static _ThemeFileType fromName(String name) {
    if (name == 'theme.json') return json;
    if (name.toLowerCase().endsWith('.zip')) return zip;
    throw const FormatException('theme_manifest_name');
  }

  Future<ThemePackage> parse(Uint8List bytes) async {
    if (bytes.isEmpty || bytes.length > limit) {
      throw const FormatException('theme_size');
    }
    return switch (this) {
      json => ThemePackage.json(utf8.decode(bytes)),
      zip => ThemePackage.zip(bytes),
    };
  }
}
