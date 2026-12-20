import 'dart:convert';
import 'dart:typed_data';

import 'theme_catalog.dart';
import 'theme_config.dart';
import 'theme_package.dart';

Future<ThemePackage> readThemeBytes(
  String name,
  Uint8List bytes, {
  ThemeLimits limits = const ThemeLimits(),
}) => ThemeFileType.fromName(name).parse(bytes, limits);

enum ThemeFileType {
  json(maxThemeBytes),
  zip(maxThemePackageBytes);

  const ThemeFileType(this.limit);
  final int limit;

  static ThemeFileType fromName(String name) {
    if (name.toLowerCase().endsWith('.json')) return json;
    if (name.toLowerCase().endsWith('.zip')) return zip;
    throw const FormatException('theme_manifest_name');
  }

  Future<ThemePackage> parse(
    Uint8List bytes,
    ThemeLimits limits, {
    int consumed = 0,
  }) async {
    final remaining = limits.importBytes - consumed;
    if (bytes.length > remaining) {
      throw const FormatException('theme_import_size');
    }
    if (bytes.isEmpty || bytes.length > limit) {
      throw const FormatException('theme_size');
    }
    if (this == json) return ThemePackage.json(utf8.decode(bytes));
    return ThemePackage.zip(
      bytes,
      imageBudget: limits.allowsImages ? remaining : 0,
    );
  }
}
