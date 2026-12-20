part of 'theme_config.dart';

/// Editing shares immutable branches until a field changes. The active theme
/// is never modified. A full check runs before a draft becomes a document.
final class ThemeDraft {
  ThemeDraft(this.original)
    : _source = original._source,
      images = original.images;

  final ThemeDocument original;
  ThemeMap _source;
  Map<String, String> images;
  String? layer;

  ThemeDocument build(String name) {
    final definition = {..._source, 'name': name}..remove('images');
    if (images.isNotEmpty) definition['images'] = images;
    return ThemeDocument.read(definition);
  }

  ThemeAppearance preview(Brightness brightness) =>
      ThemeDocument._(original.name, images, _source).resolve(
        brightness,
        compact: layer == 'compact',
        highContrast: layer == 'highContrast',
      );

  Object? _at(List<String> path) {
    Object? current = _source;
    for (final key in path) {
      if (current is! ThemeMap) return null;
      current = current[key];
    }
    return current;
  }

  Object? value(String field) => _at([?layer, ...field.split('.')]);

  // When an imported theme already has an override in this mode, edit the
  // visible value instead of writing to a lower-priority layer.
  String field(String path, Brightness brightness) {
    if (path.startsWith('light.') || path.startsWith('dark.')) return path;
    final variant = '${brightness.name}.$path';
    return value(variant) == null ? path : variant;
  }

  void set(String field, Object? value) {
    final next = _updated([
      ?layer,
      ...field.split('.'),
    ], freezeThemeValue(value));
    // A reset can uncover a previously masked value or reference. Keep the
    // original draft intact if any mode would become invalid.
    if (value == null || value is List) {
      ThemeDocument._(original.name, images, next).validateVariants();
    }
    _source = next;
  }

  /// Keep unresolved references when copying a gradient from a parent.
  List<Object?> gradientStops(Brightness brightness) {
    for (final scope in [if (layer != null) layer, null]) {
      for (final mode in [brightness.name, null]) {
        final current = _at([?scope, ?mode, 'backdrop', 'gradient']);
        if (current is List) return List<Object?>.of(current);
      }
    }
    throw StateError('theme_gradient_missing');
  }

  /// Variable names may contain dots. A variable affects multiple styles
  /// and modes, so validate the candidate before exposing it to the editor.
  ThemeDraft withVariable(String name, Object value, Brightness brightness) {
    final variant = [?layer, brightness.name, 'tokens', name];
    final path = _at(variant) == null ? [?layer, 'tokens', name] : variant;
    final updated = _updated(path, value);
    ThemeDocument._(original.name, images, updated).validateVariants();
    return ThemeDraft(original)
      .._source = updated
      ..layer = layer
      ..images = images;
  }

  ThemeMap _updated(List<String> path, Object? value) {
    ThemeMap update(ThemeMap object, int index) {
      final key = path[index];
      final next = index == path.length - 1
          ? value
          : update(themeObject(object[key]), index + 1);
      final result = {...object};
      if (next == null || (next is Map && next.isEmpty)) {
        result.remove(key);
      } else {
        result[key] = next;
      }
      return Map<String, dynamic>.unmodifiable(result);
    }

    return update(_source, 0);
  }
}
