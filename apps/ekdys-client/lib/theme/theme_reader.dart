import 'package:material_ui/material_ui.dart' show Color;

import '../display_text.dart';

typedef ThemeMap = Map<String, dynamic>;

ThemeMap themeObject(Object? value) {
  if (emptyThemeValue(value) || (value is Map && value.isEmpty)) {
    return const {};
  }
  if (value is ThemeMap) return value;
  throw const FormatException('theme_object');
}

class ThemeReader {
  ThemeReader(Object? value, Set<String> fields) : values = themeObject(value) {
    if (values.keys.any((key) => !fields.contains(key))) {
      throw const FormatException('theme_field');
    }
  }

  final Map<String, dynamic> values;

  bool? boolean(String key) {
    final value = values[key];
    if (emptyThemeValue(value)) return null;
    if (value is! bool) throw const FormatException('theme_boolean');
    return value;
  }

  Color? color(String key) {
    if (emptyThemeValue(values[key])) return null;
    final value = values[key];
    return themeColor(value);
  }

  double? number(String key, double min, double max) {
    if (emptyThemeValue(values[key])) return null;
    final value = values[key];
    if (value is! num || !value.isFinite || value < min || value > max) {
      throw const FormatException('theme_number');
    }
    return value.toDouble();
  }

  int? integer(String key, int min, int max) {
    final value = number(key, min.toDouble(), max.toDouble());
    if (value == null) return null;
    if (value != value.roundToDouble()) {
      throw const FormatException('theme_integer');
    }
    return value.toInt();
  }

  String? text(String key, int max) {
    if (emptyThemeValue(values[key])) return null;
    final value = values[key];
    if (value is! String) {
      throw const FormatException('theme_text');
    }
    return displayTitle(value, maxCharacters: max);
  }
}

bool emptyThemeValue(Object? value) =>
    value == null || (value is String && value.trim().isEmpty);

final _hex = RegExp(r'^#[0-9a-fA-F]{6}$');

Color themeColor(Object? value) {
  if (value is! String || !_hex.hasMatch(value)) {
    throw const FormatException('theme_color');
  }
  return Color(0xff000000 | int.parse(value.substring(1), radix: 16));
}

String colorHex(Color color) =>
    '#${(color.toARGB32() & 0xffffff).toRadixString(16).padLeft(6, '0').toUpperCase()}';
