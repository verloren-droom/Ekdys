import 'dart:convert';

import '../bounded_json.dart';
import 'theme_assets.dart';
import 'theme_config.dart';

/// Host policy is independent of imported files and the current viewport.
final class ThemeLimits {
  const ThemeLimits({
    this.count = 20,
    this.importBytes = 32 * 1024 * 1024,
    this.imageBytes = 32 * 1024 * 1024,
  }) : assert(count > 0),
       assert(importBytes > 0),
       assert(imageBytes >= 0);

  final int count;
  // Reading a batch and keeping its deduplicated assets have different costs.
  final int importBytes;
  final int imageBytes;

  bool get allowsImages => imageBytes > 0;
}

final class SavedTheme {
  SavedTheme(this.id, ThemeDocument document)
    : _document = document,
      _indexed = false;

  SavedTheme._indexed(this.id, this._document) : _indexed = true;

  final int id;
  final ThemeDocument _document;
  final bool _indexed;
  String get name => _document.name;
  Iterable<String> get images => _document.images.values;

  // Menu labels and duplicate checks do not resolve unused variants.
  late final String encoding = jsonEncode(_document);
  late final ThemeDocument config = _validated();

  ThemeDocument _validated() {
    if (_indexed) _document.validateVariants();
    return _document;
  }
}

/// Identity changes on every selection, even when returning to the same item.
final class ThemeSelection {
  ThemeSelection(this.item);
  final SavedTheme item;
  int get id => item.id;
  ThemeDocument get config => item.config;
}

final class ThemeCatalog {
  ThemeCatalog._(this.items, this.selection);

  static final standard = SavedTheme(0, ThemeDocument.standard);
  static const _maxId = 9007199254740991;

  factory ThemeCatalog.empty() =>
      ThemeCatalog._(List.unmodifiable([standard]), ThemeSelection(standard));

  final List<SavedTheme> items;
  final ThemeSelection selection;

  Set<String> get references => {for (final item in items) ...item.images};

  factory ThemeCatalog.decode(String source, ThemeLimits limits) {
    // A root, an array and an entry wrap each theme definition.
    final value = decodeBoundedObject(
      source,
      maxBytes: limits.count * (maxThemeBytes + 64) + 64,
      maxDepth: maxThemeDepth + 3,
    );
    if (value.length != 2 ||
        value['active'] is! int ||
        value['themes'] is! List) {
      throw const FormatException('theme_library');
    }
    final saved = value['themes'] as List;
    if (saved.length > limits.count) {
      throw const FormatException('theme_library');
    }
    final byId = {0: standard};
    for (final entry in saved) {
      if (entry
          case {'id': final int id, 'theme': final Map<String, dynamic> source}
          when entry.length == 2 &&
              id > 0 &&
              id <= _maxId &&
              !byId.containsKey(id)) {
        final document = ThemeDocument.index(source);
        if (!document.images.values.every(storedThemeImage.hasMatch)) {
          throw const FormatException('theme_stored_image_path');
        }
        byId[id] = SavedTheme._indexed(id, document);
      } else {
        throw const FormatException('theme_library');
      }
    }
    final item =
        byId[value['active']] ?? (throw const FormatException('theme_library'));
    return ThemeCatalog._(List.unmodifiable(byId.values), ThemeSelection(item));
  }

  String encode() => jsonEncode({
    'active': selection.id,
    'themes': [
      for (final item in items)
        if (item.id != 0) {'id': item.id, 'theme': item._document},
    ],
  });

  ThemeCatalog select(int id) {
    final next = items.where((item) => item.id == id).firstOrNull;
    if (next == null) throw StateError('theme_missing');
    return ThemeCatalog._(items, ThemeSelection(next));
  }

  ThemeCatalog without(int id) {
    if (!items.any((item) => item.id == id)) throw StateError('theme_missing');
    return ThemeCatalog._(
      List.unmodifiable(items.where((item) => item.id != id)),
      selection,
    );
  }

  ThemeCatalog withImports(List<SavedTheme> additions) =>
      ThemeCatalog._(List.unmodifiable([...items, ...additions]), selection);

  int nextId(ThemeLimits limits, {int added = 0}) {
    final id =
        items.map((item) => item.id).reduce((a, b) => a > b ? a : b) +
        added +
        1;
    if (items.length + added > limits.count || id > _maxId) {
      throw const FormatException('theme_limit');
    }
    return id;
  }

  ThemeCatalog edited(
    ThemeDocument document,
    ThemeLimits limits, {
    required bool asCopy,
  }) {
    final original = selection.item;
    final copy = asCopy || original.id == 0;
    final encoding = jsonEncode(document);
    for (final item in items) {
      if (item.encoding != encoding) continue;
      if (!copy && item == original) return this;
      throw const FormatException('theme_duplicate');
    }
    final saved = SavedTheme(copy ? nextId(limits) : original.id, document);
    return ThemeCatalog._(
      List.unmodifiable([
        for (final item in items)
          if (copy || item != original) item else saved,
        if (copy) saved,
      ]),
      ThemeSelection(saved),
    );
  }
}
