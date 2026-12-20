import 'dart:math';

import 'package:file_selector/file_selector.dart';

import '../theme/theme_config.dart';
import '../theme/theme_files.dart';
import '../theme/theme_library.dart';
import '../theme/theme_package.dart';
import 'file_export.dart';
import 'selected_file.dart';

Future<ThemePicture?> selectThemeBackground({
  required bool Function() current,
}) async {
  if (!current()) return null;
  final bytes = await selectLocalImage();
  if (bytes == null) return null;
  try {
    if (!current()) return null;
    return await ThemePicture.read(bytes);
  } finally {
    bytes.fillRange(0, bytes.length, 0);
  }
}

Future<List<ThemePackage>> selectThemeFiles({
  ThemeLimits limits = const ThemeLimits(),
}) async {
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
  return readThemeFiles(files, limits: limits);
}

/// File selection and bounded parsing share the same manifest rules.
Future<List<ThemePackage>> readThemeFiles(
  List<XFile> files, {
  ThemeLimits limits = const ThemeLimits(),
}) async {
  if (files.length > limits.count) {
    throw const FormatException('theme_limit');
  }
  final sources = <ThemePackage>[];
  var total = 0;
  for (final file in files) {
    final type = ThemeFileType.fromName(file.name);
    final bytes = await readSelectedFile(
      file,
      limit: min(type.limit, limits.importBytes - total),
      error: 'theme_import_size',
    );
    try {
      final package = await type.parse(bytes, limits, consumed: total);
      total += max(bytes.length, package.imageBytes);
      sources.add(package);
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
  return sources;
}

Future<List<ThemePackage>> readThemePaths(
  List<String> paths, {
  ThemeLimits limits = const ThemeLimits(),
}) => readThemeFiles([for (final path in paths) XFile(path)], limits: limits);

Future<bool> exportSelectedTheme(
  ThemeLibrary library,
  bool Function() mounted,
) {
  final original = library.selected;
  final plain = original.config.images.isEmpty;
  return saveSelectedFile(
    plain ? 'theme.json' : 'theme.zip',
    current: () => mounted() && library.canExport(original),
    read: () => library.export(original),
    limit: plain ? maxThemeBytes : maxThemePackageBytes,
    error: 'theme_export_size',
  );
}
