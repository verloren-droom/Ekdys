import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:flutter/widgets.dart' show StringCharacters;

import 'theme_assets.dart';
import 'theme_catalog.dart';
import 'theme_config.dart';
import 'theme_package.dart';

export 'theme_catalog.dart' show SavedTheme, ThemeLimits, ThemeSelection;

class ThemeWriteUnconfirmed implements Exception {
  const ThemeWriteUnconfirmed();
}

/// Only the library changes the active choice and owns image lifetimes.
/// Writes are exclusive, including asset preparation and final cleanup.
final class ThemeLibrary extends ChangeNotifier {
  ThemeLibrary({
    this.persist,
    ThemeImageStore? assets,
    this.limits = const ThemeLimits(),
  }) : _store = assets;

  final Future<void> Function(String)? persist;
  final ThemeImageStore? _store;
  final ThemeLimits limits;
  // Disabling images still permits explicit removal of previously saved files.
  ThemeImageStore? get assets => limits.allowsImages ? _store : null;

  ThemeCatalog _catalog = ThemeCatalog.empty();
  Future<String?> Function()? _read;
  Completer<void>? _pending;
  bool _disposed = false;
  bool _reloadRequired = false;
  bool _loadFailed = false;
  final _unused = <String>{};

  List<SavedTheme> get themes => _catalog.items;
  ThemeSelection get selected => _catalog.selection;
  ThemeDocument get active => selected.config;
  int get activeId => selected.id;
  bool get busy => _pending != null;
  bool get loadFailed => _loadFailed;
  bool get reloadRequired => _reloadRequired;
  bool get cleanupFailed => !_reloadRequired && _unused.isNotEmpty;
  bool get canAdd => themes.length <= limits.count;
  bool canRemove(int id) =>
      id != 0 && id != activeId && !busy && !_reloadRequired;

  /// New themes and unchanged copies can be saved without a naming prompt.
  String availableName(String name) {
    final used = {for (final item in themes) item.name};
    if (!used.contains(name)) return name;
    final stem = name.replaceFirst(RegExp(r' \([0-9]+\)$'), '');
    for (var index = 2; ; index++) {
      final suffix = ' ($index)';
      final title = stem.characters.take(
        maxThemeNameCharacters - suffix.length,
      );
      final candidate = '${title.toString().trimRight()}$suffix';
      if (!used.contains(candidate)) return candidate;
    }
  }

  bool canExport(ThemeSelection original) =>
      !busy && !_disposed && !_reloadRequired && original == selected;

  Future<void> _verifyImages(ThemeDocument theme, {bool edited = false}) async {
    if (theme.images.isEmpty) return;
    final store = assets;
    if (store == null) throw const FormatException('theme_asset_storage');
    var bytes = 0;
    for (final name in theme.images.values.toSet()) {
      bytes += await store.verify(name);
    }
    // Imports were already checked for round-trip size. Only an edit can
    // change the manifest or the set of pictures in an existing package.
    if (edited) await verifyThemeSize(theme, bytes, store.read);
  }

  static Future<ThemeLibrary> load({
    required Future<String?> Function() read,
    required Future<void> Function(String) persist,
    required ThemeImageStore? assets,
    ThemeLimits limits = const ThemeLimits(),
  }) async {
    final library = ThemeLibrary(
      persist: persist,
      assets: assets,
      limits: limits,
    ).._read = read;
    try {
      await library._readCatalog();
    } catch (_) {
      library._reloadRequired = true;
      library._loadFailed = true;
    }
    return library;
  }

  Future<void> _readCatalog() async {
    final source = await _read!();
    var next = source == null
        ? ThemeCatalog.empty()
        : ThemeCatalog.decode(source, limits);
    try {
      await _verifyImages(next.selection.config);
      _loadFailed = false;
    } catch (_) {
      // Keep the indexed entries so a damaged theme can be removed or repaired.
      next = next.select(0);
      _loadFailed = true;
    }
    if (!_reloadRequired || _catalog.encode() != next.encode()) {
      _catalog = next;
    }
    _reloadRequired = false;
  }

  /// Read back the actual catalog without repeating a possibly committed write.
  Future<void> reload() async {
    if (!_reloadRequired) return;
    if (_read == null) throw const ThemeWriteUnconfirmed();
    await _exclusive(_readCatalog);
  }

  void _requireWritable() {
    if (_disposed || busy) throw StateError('theme_busy');
    if (_reloadRequired) throw const ThemeWriteUnconfirmed();
  }

  Future<void> importPackages(List<ThemePackage> sources) async {
    _requireWritable();
    if (sources.isEmpty) return;
    if (sources.length > limits.count) {
      throw const FormatException('theme_limit');
    }
    final existing = themes.map((theme) => theme.encoding).toSet();
    final added = <SavedTheme>[];
    final pictures = <String, Uint8List>{};
    for (final package in sources) {
      if (!existing.add(jsonEncode(package.config))) continue;
      if (!package.config.images.values.every(package.images.containsKey)) {
        throw const FormatException('theme_image_references');
      }
      pictures.addAll(package.images);
      added.add(
        SavedTheme(
          _catalog.nextId(limits, added: added.length),
          package.config,
        ),
      );
    }
    if (added.isEmpty) return;
    await _commit(_catalog.withImports(added), pictures: pictures);
  }

  Future<void> save(
    ThemeSelection original,
    ThemePackage draft, {
    bool asCopy = false,
  }) async {
    _requireWritable();
    if (selected != original) throw StateError('theme_changed');
    final config = draft.config;
    final permitted = {...original.config.images.values, ...draft.images.keys};
    if (!config.images.values.every(permitted.contains)) {
      throw const FormatException('theme_image_references');
    }
    final next = _catalog.edited(config, limits, asCopy: asCopy);
    if (next == _catalog) return;
    await _commit(next, pictures: draft.images, edited: true);
  }

  Future<void> apply(int id) async {
    _requireWritable();
    if (id != activeId) await _commit(_catalog.select(id));
  }

  Future<void> remove(int id) async {
    _requireWritable();
    if (!canRemove(id)) throw StateError('theme_in_use');
    await _commit(_catalog.without(id));
  }

  Future<Uint8List> export(ThemeSelection original) async {
    if (!canExport(original)) throw StateError('theme_changed');
    final bytes = await encodeThemePackage(original.config, (name) async {
      final store = assets;
      if (store == null) throw const FormatException('theme_asset_storage');
      return store.read(name);
    });
    if (!canExport(original)) throw StateError('theme_changed');
    return bytes;
  }

  Future<void> _commit(
    ThemeCatalog next, {
    Map<String, Uint8List> pictures = const {},
    bool edited = false,
  }) => _exclusive(() async {
    final created = <String>{};
    try {
      if (pictures.isNotEmpty) {
        final store = assets;
        if (store == null) throw const FormatException('theme_asset_storage');
        await store.install(
          pictures,
          limit: limits.imageBytes,
          created: created,
        );
      }
      if (selected != next.selection) {
        await _verifyImages(next.selection.config, edited: edited);
      }
      await persist?.call(next.encode());
      _unused.addAll(_catalog.references.difference(next.references));
      _catalog = next;
      _loadFailed = false;
    } on ThemeWriteUnconfirmed {
      // Until a fresh read succeeds, both catalogs might own these files.
      _unused.addAll(created);
      _unused.addAll(_catalog.references.difference(next.references));
      _reloadRequired = true;
      rethrow;
    } catch (_) {
      _unused.addAll(created);
      rethrow;
    }
  });

  Future<void> _exclusive(Future<void> Function() operation) async {
    if (_disposed || busy) throw StateError('theme_busy');
    final done = _pending = Completer<void>();
    notifyListeners();
    try {
      await operation();
    } finally {
      if (!_reloadRequired && _unused.isNotEmpty) await _cleanup();
      _pending = null;
      done.complete();
      if (!_disposed) notifyListeners();
    }
  }

  Future<void> _cleanup() async {
    _unused.removeAll(_catalog.references);
    if (_store == null) return;
    for (final name in _unused.toList()) {
      try {
        await _store.remove(name);
        _unused.remove(name);
      } catch (_) {
        // Retry only files owned by this library after the next operation.
      }
    }
  }

  Future<void> flush() async => _pending?.future;

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}
