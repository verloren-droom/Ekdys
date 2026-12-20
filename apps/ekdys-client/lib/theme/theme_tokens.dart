/// A theme only contains data. The original references survive editing,
/// persistence and export. Sorting keys gives duplicate detection a stable key.
Object? freezeThemeValue(Object? value) => switch (value) {
  Map<String, dynamic> object => freezeTheme(object),
  Map object when object.isEmpty => const <String, dynamic>{},
  List list => List.unmodifiable(list.map(freezeThemeValue)),
  num number when number.isFinite => number,
  String() || bool() || null => value,
  _ => throw const FormatException('theme_value'),
};

Map<String, dynamic> freezeTheme(Map<String, dynamic> source) =>
    Map<String, dynamic>.unmodifiable({
      for (final key in source.keys.toList()..sort())
        key: freezeThemeValue(source[key]),
    });

/// Layers override individual fields. Lists (gradient stops, motion curves,
/// ordered presets) are single values, never merged by position.
Map<String, dynamic> mergeTheme(
  Map<String, dynamic> base,
  Map<String, dynamic> override,
) {
  final result = {...base};
  for (final MapEntry(:key, :value) in override.entries) {
    if (value == null || (value is String && value.trim().isEmpty)) continue;
    final current = base[key];
    result[key] =
        current is Map<String, dynamic> && value is Map<String, dynamic>
        ? mergeTheme(current, value)
        : value;
  }
  return result;
}

final _name = RegExp(r'^[A-Za-z][A-Za-z0-9_-]*(\.[A-Za-z][A-Za-z0-9_-]*)*$');
final _reference = RegExp(r'^\{([^{}]+)\}$');
final _color = RegExp(r'^#[a-fA-F0-9]{6}$');

/// Resolve after combining environment overrides, so aliases and presets see
/// the final value. References cannot introduce fields or structured values.
final class ThemeTokens {
  ThemeTokens(this._definitions) {
    if (_definitions.length > 128) throw const FormatException('theme_tokens');
    for (final key in _definitions.keys) {
      if (key.length > 64 || !_name.hasMatch(key)) {
        throw const FormatException('theme_token_name');
      }
      _resolve(key);
    }
  }

  final Map<String, dynamic> _definitions;
  final _resolved = <String, Object>{};
  final _visiting = <String>{};

  Map<String, Object> get values => Map.unmodifiable(_resolved);

  Object _resolve(String key) {
    final known = _resolved[key];
    if (known != null) return known;
    if (!_definitions.containsKey(key)) {
      throw const FormatException('theme_token_missing');
    }
    if (!_visiting.add(key)) throw const FormatException('theme_token_cycle');
    final value = _definitions[key];
    final Object result;
    if (value is String && _reference.hasMatch(value)) {
      result = _resolve(value.substring(1, value.length - 1));
    } else if (value is num && value.isFinite) {
      result = value;
    } else if (value is String && _color.hasMatch(value)) {
      result = value;
    } else {
      throw const FormatException('theme_token_value');
    }
    _visiting.remove(key);
    return _resolved[key] = result;
  }

  Object? substitute(Object? value) {
    if (value is Map<String, dynamic>) {
      return value.map(
        (k, v) => MapEntry(k, k == 'fontFamily' ? v : substitute(v)),
      );
    }
    if (value is List) return value.map(substitute).toList(growable: false);
    if (value is String && _reference.hasMatch(value)) {
      return _resolve(value.substring(1, value.length - 1));
    }
    return value;
  }
}
