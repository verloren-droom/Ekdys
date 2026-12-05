/// Resolve local color and numeric aliases once, when importing a theme.
/// References occupy a complete value. They cannot introduce keys or objects.
Map<String, dynamic> resolveThemeTokens(Map<String, dynamic> source) {
  if (!source.containsKey('tokens')) return source;
  final definitions = source['tokens'];
  if (definitions is! Map<String, dynamic> || definitions.length > 128) {
    throw const FormatException('theme_tokens');
  }
  final name = RegExp(r'^[A-Za-z][A-Za-z0-9_-]*(\.[A-Za-z][A-Za-z0-9_-]*)*$');
  final reference = RegExp(r'^\{([^{}]+)\}$');
  final color = RegExp(r'^#[a-fA-F0-9]{6}$');
  final resolved = <String, Object>{};
  final visiting = <String>{};

  Object resolve(String key) {
    final known = resolved[key];
    if (known != null) return known;
    if (!definitions.containsKey(key)) {
      throw const FormatException('theme_token_missing');
    }
    if (!visiting.add(key)) throw const FormatException('theme_token_cycle');
    final value = definitions[key];
    final Object result;
    if (value is String && reference.hasMatch(value)) {
      result = resolve(value.substring(1, value.length - 1));
    } else if (value is num && value.isFinite) {
      result = value;
    } else if (value is String && color.hasMatch(value)) {
      result = value;
    } else {
      throw const FormatException('theme_token_value');
    }
    visiting.remove(key);
    return resolved[key] = result;
  }

  for (final key in definitions.keys) {
    if (key.length > 64 || !name.hasMatch(key)) {
      throw const FormatException('theme_token_name');
    }
    resolve(key);
  }
  Object? substitute(Object? value) {
    if (value is Map<String, dynamic>) {
      return value.map((k, v) => MapEntry(k, substitute(v)));
    }
    if (value is List) return value.map(substitute).toList(growable: false);
    if (value is String && reference.hasMatch(value)) {
      return resolve(value.substring(1, value.length - 1));
    }
    return value;
  }

  return {
    for (final entry in source.entries)
      if (entry.key != 'tokens')
        entry.key: entry.key == 'name' ? entry.value : substitute(entry.value),
  };
}
