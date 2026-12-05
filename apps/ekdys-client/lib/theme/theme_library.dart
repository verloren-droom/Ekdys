import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'theme_config.dart';
import 'theme_assets.dart';
import 'theme_package.dart';

class SavedTheme {
  const SavedTheme(this.id, this.config);
  final int id;
  final ClientThemeConfig config;
}

/// Only non-secret appearance values are stored here, never business data.
class ThemeLibrary extends ChangeNotifier {
  ThemeLibrary({this.persist, this.assets});

  factory ThemeLibrary.restore(
    String source, {
    Future<void> Function(String)? persist,
    ThemeAssetStore? assets,
  }) {
    final library = ThemeLibrary(persist: persist, assets: assets);
    library._restore(source);
    return library;
  }

  static const maxThemes = 20;
  static const _storageKey = 'appearance.themes';
  final Future<void> Function(String)? persist;
  final ThemeAssetStore? assets;
  List<SavedTheme> _themes = const [SavedTheme(0, ClientThemeConfig())];
  int _active = 0;
  bool _busy = false;
  bool _importing = false;
  bool loadFailed = false;
  bool cleanupFailed = false;

  List<SavedTheme> get themes => _themes;
  int get activeId => _active;
  bool get busy => _busy || _importing;
  ClientThemeConfig get active =>
      _themes.firstWhere((theme) => theme.id == _active).config;
  bool canRemove(int id) => id != 0 && id != _active && !busy;

  static Future<ThemeLibrary> load({
    required ThemeAssetStore? assets,
    SharedPreferencesAsync? storage,
  }) async {
    final preferences = storage ?? SharedPreferencesAsync();
    final library = ThemeLibrary(
      persist: (value) => preferences.setString(_storageKey, value),
      assets: assets,
    );
    try {
      final source = await preferences.getString(_storageKey);
      if (source != null) library._restore(source);
    } catch (_) {
      library.loadFailed = true;
      return library;
    }
    try {
      await library._verifyImages(library.active);
    } catch (_) {
      library._active = 0;
      library.loadFailed = true;
    }
    return library;
  }

  Future<void> _verifyImages(ClientThemeConfig theme) async {
    final store = assets;
    if (theme.images.isEmpty) return;
    if (store == null) throw const FormatException('theme_asset_storage');
    for (final name in theme.images.values.toSet()) {
      await store.verify(name);
    }
  }

  void _restore(String source) {
    final value = decodeThemeObject(
      source,
      maxBytes: maxThemes * maxThemeBytes,
    );
    if (value.length != 2 ||
        value['active'] is! int ||
        value['themes'] is! List) {
      throw const FormatException('theme_library');
    }
    final saved = value['themes'] as List;
    if (saved.length > maxThemes) throw const FormatException('theme_library');
    final ids = {0};
    final themes = [const SavedTheme(0, ClientThemeConfig())];
    for (final entry in saved) {
      if (entry is! Map<String, dynamic> ||
          entry.length != 2 ||
          entry['id'] is! int ||
          entry['id'] <= 0 ||
          entry['id'] > 9007199254740991 ||
          !ids.add(entry['id'] as int) ||
          entry['theme'] is! Map<String, dynamic>) {
        throw const FormatException('theme_library');
      }
      themes.add(
        SavedTheme(
          entry['id'] as int,
          ClientThemeConfig.read(entry['theme'] as Map<String, dynamic>),
        ),
      );
    }
    if (!ids.contains(value['active'])) {
      throw const FormatException('theme_library');
    }
    _themes = List.unmodifiable(themes);
    _active = value['active'] as int;
  }

  Future<void> importPackages(List<ThemePackage> sources) async {
    if (sources.isEmpty) return;
    if (sources.length > maxThemes) throw const FormatException('theme_limit');
    if (busy) throw StateError('theme_busy');
    _importing = true;
    notifyListeners();
    try {
      final themes = [..._themes];
      final existing = themes
          .map((theme) => jsonEncode(theme.config.toJson()))
          .toSet();
      var nextId =
          themes.map((theme) => theme.id).reduce((a, b) => a > b ? a : b) + 1;
      for (final source in sources) {
        if (source.images.isNotEmpty && assets == null) {
          throw StateError('theme_asset_storage');
        }
        final config = source.images.isEmpty
            ? source.config
            : await assets!.install(source);
        if (!existing.add(jsonEncode(config.toJson()))) continue;
        if (themes.length > maxThemes || nextId > 9007199254740991) {
          throw const FormatException('theme_limit');
        }
        themes.add(SavedTheme(nextId++, config));
      }
      await _commit(themes, _active);
    } finally {
      _importing = false;
      notifyListeners();
    }
  }

  Future<void> apply(int id) async {
    if (busy) throw StateError('theme_busy');
    if (id == _active) return;
    final selected = _themes.where((theme) => theme.id == id).firstOrNull;
    if (selected == null) throw StateError('theme_missing');
    await _commit(_themes, id, checkTheme: selected.config);
  }

  Future<void> remove(int id) async {
    if (!canRemove(id)) throw StateError('theme_in_use');
    await _commit(_themes.where((theme) => theme.id != id).toList(), _active);
  }

  Future<void> _commit(
    List<SavedTheme> themes,
    int active, {
    ClientThemeConfig? checkTheme,
  }) async {
    if (_busy) throw StateError('theme_busy');
    _busy = true;
    notifyListeners();
    try {
      final changedThemes = !identical(themes, _themes);
      if (checkTheme != null) await _verifyImages(checkTheme);
      final source = jsonEncode({
        'active': active,
        'themes': [
          for (final theme in themes.where((theme) => theme.id != 0))
            {'id': theme.id, 'theme': theme.config.toJson()},
        ],
      });
      await persist?.call(source);
      if (changedThemes) _themes = List.unmodifiable(themes);
      _active = active;
      loadFailed = false;
      if (!changedThemes && !cleanupFailed) return;
      try {
        await assets?.removeUnused(_imageReferences(themes));
        cleanupFailed = false;
      } catch (_) {
        cleanupFailed = true;
      }
    } finally {
      _busy = false;
      notifyListeners();
    }
  }

  Set<String> _imageReferences(List<SavedTheme> themes) => {
    for (final theme in themes) ...theme.config.images.values,
  };
}
