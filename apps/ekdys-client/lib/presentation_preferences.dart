import 'dart:convert';

import 'package:material_ui/material_ui.dart' show ChangeNotifier, ThemeMode;

import 'l10n/messages.g.dart' show ClientLanguage, clientLanguagesByTag;
import 'navigation/navigation_folder.dart';
import 'polling.dart';
import 'preferences.dart';
import 'shortcuts.dart';
import 'theme/theme_config.dart';

/// Public client preferences, separate from plugin permissions and data.
class PresentationPreferences extends ChangeNotifier {
  PresentationPreferences({this.persist});
  final Future<void> Function(String key, Object value)? persist;
  static const _hiddenNavigationKey = 'appearance.hidden-navigation';
  static const _pluginStatusKey = 'appearance.hidden-plugin-status';
  static const _badgesKey = 'appearance.hidden-badges';
  static const _languageKey = 'appearance.locale-tag';
  static const _modeKey = 'appearance.theme-mode';
  static const _sidebarHiddenKey = 'appearance.sidebar-hidden';
  static const _sidebarKey = 'appearance.sidebar-width';
  static const _conversationsKey = 'appearance.conversation-list-width';
  static const _editorKey = 'appearance.conversation-editor-expansion';
  static const minConversationListWidth = 200.0;
  static const maxConversationListWidth = 420.0;
  static const maxConversationEditorHeight = 320.0;
  static const _screenPrivacyKey = 'appearance.screen-privacy';
  static const _pinnedKey = 'appearance.pinned-navigation';
  static const _foldersKey = 'appearance.navigation-folders';
  static const _orderKey = 'appearance.control-order';
  static const _keymapKey = 'keyboard.shortcuts';
  static const _pollingKey = 'sync.intervals';
  static const _maxOrders = 64;
  static const _maxItems = 64;
  static final _orderId = RegExp(r'^[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,159}$');

  Set<String> _hiddenPluginStatus = {};
  Set<String> _hiddenBadges = {};
  Set<String> _hiddenNavigation = {};
  ClientLanguage? _language;
  ThemeMode _themeMode = ThemeMode.system;
  bool _screenPrivacy = false;
  bool _sidebarHidden = false;
  double? _sidebarWidth;
  double? _conversationListWidth;
  double _conversationEditorExpansion = 0;
  Set<String> _pinned = {};
  bool get hasPinnedEntries => _pinned.isNotEmpty;
  bool isPinned(String id) => _pinned.contains(id);
  List<NavigationFolder> _folders = const [];
  List<NavigationFolder> get folders => _folders;
  Map<String, List<String>> _orders = {};
  ClientKeymap _keymap = const ClientKeymap();
  PollingSettings _polling = PollingSettings();
  PollingSettings get polling => _polling;
  ClientLanguage? get language => _language;
  ThemeMode get themeMode => _themeMode;
  bool get screenPrivacy => _screenPrivacy;
  bool get sidebarHidden => _sidebarHidden;
  double? get sidebarWidth => _sidebarWidth;
  double? get conversationListWidth => _conversationListWidth;
  double get conversationEditorExpansion => _conversationEditorExpansion;
  ClientKeymap get keymap => _keymap;
  Future<void>? _pending;
  bool get busy => _pending != null;
  bool _disposed = false;

  static Future<PresentationPreferences> load({
    required DisplayPreferences storage,
  }) async {
    final preferences = PresentationPreferences(persist: storage.write);
    try {
      final values = await storage.read({
        _badgesKey,
        _pluginStatusKey,
        _hiddenNavigationKey,
        _languageKey,
        _modeKey,
        _screenPrivacyKey,
        _sidebarKey,
        _sidebarHiddenKey,
        _conversationsKey,
        _editorKey,
        _orderKey,
        _foldersKey,
        _pinnedKey,
        _keymapKey,
        _pollingKey,
      });
      preferences._hiddenPluginStatus = _hiddenIds(values[_pluginStatusKey]);
      preferences._hiddenBadges = _hiddenIds(values[_badgesKey]);
      preferences._hiddenNavigation = _hiddenIds(values[_hiddenNavigationKey]);
      preferences._language = clientLanguagesByTag[values[_languageKey]];
      for (final mode in ThemeMode.values) {
        if (mode.name == values[_modeKey]) preferences._themeMode = mode;
      }
      preferences._screenPrivacy = values[_screenPrivacyKey] == true;
      preferences._sidebarHidden = values[_sidebarHiddenKey] == true;
      if (values[_sidebarKey] case final double width when _validWidth(width)) {
        preferences._sidebarWidth = width;
      }
      if (values[_conversationsKey] case final double width
          when _validConversationWidth(width)) {
        preferences._conversationListWidth = width;
      }
      if (values[_editorKey] case final double expansion
          when _validEditorExpansion(expansion)) {
        preferences._conversationEditorExpansion = expansion;
      }
      if (values[_keymapKey] case final String raw when raw.length <= 1024) {
        try {
          preferences._keymap = ClientKeymap.read(jsonDecode(raw));
        } on FormatException {
          // An invalid keymap uses the same defaults as an absent preference.
        }
      }
      if (values[_pollingKey] case final String raw) {
        try {
          preferences._polling = PollingSettings.read(jsonDecode(raw));
        } on FormatException {
          // A damaged interval setting must not affect unrelated preferences.
        }
      }
      if (values[_pinnedKey] case final List<Object?> ids
          when ids.length <= _maxItems && ids.every(_validOrderId)) {
        preferences._pinned = ids.cast<String>().toSet();
      }
      if (values[_foldersKey] case final String raw) {
        try {
          preferences._folders = NavigationFolder.decode(raw);
        } on FormatException {
          // Discard only the invalid display grouping.
        }
      }
      if (values[_orderKey] case final String raw when raw.length <= 700000) {
        if (jsonDecode(raw) case final Map<String, dynamic> orders
            when orders.length <= _maxOrders) {
          preferences._orders = {
            for (final order in orders.entries)
              if (_validOrderId(order.key) &&
                  order.value is List &&
                  _validOrder(order.value as List))
                order.key: List<String>.unmodifiable(order.value as List),
          };
        }
      }
    } catch (_) {
      // A failed public preference read leaves the built-in presentation usable.
    }
    return preferences;
  }

  Future<void> selectLanguage(ClientLanguage? language) => _save(
    _languageKey,
    language?.tag ?? 'system',
    () => _language = language,
  );

  Future<void> selectThemeMode(ThemeMode mode) =>
      _save(_modeKey, mode.name, () => _themeMode = mode);

  Future<void> setScreenPrivacy(
    bool enabled,
    Future<void> Function(bool) apply,
  ) => _save(
    _screenPrivacyKey,
    enabled,
    () => _screenPrivacy = enabled,
    beforePersist: () => apply(enabled),
    restore: () => apply(_screenPrivacy),
  );

  static bool _validWidth(double value) =>
      value >= NavigationAppearance.minSidebarWidth &&
      value <= NavigationAppearance.maxSidebarWidth;

  Future<void> setSidebarHidden(bool hidden) =>
      _save(_sidebarHiddenKey, hidden, () => _sidebarHidden = hidden);

  Future<void> saveSidebarWidth(double width) {
    if (!_validWidth(width)) {
      throw const FormatException('invalid_sidebar_width');
    }
    return _save(_sidebarKey, width, () => _sidebarWidth = width);
  }

  static bool _validConversationWidth(double width) =>
      width >= minConversationListWidth && width <= maxConversationListWidth;

  Future<void> saveConversationListWidth(double width) {
    if (!_validConversationWidth(width)) {
      throw const FormatException('invalid_conversation_list_width');
    }
    return _save(
      _conversationsKey,
      width,
      () => _conversationListWidth = width,
    );
  }

  static bool _validEditorExpansion(double value) =>
      value >= 0 && value <= maxConversationEditorHeight;

  Future<void> saveConversationEditorExpansion(double expansion) {
    if (!_validEditorExpansion(expansion)) {
      throw const FormatException('invalid_conversation_editor_expansion');
    }
    return _save(
      _editorKey,
      expansion,
      () => _conversationEditorExpansion = expansion,
    );
  }

  Future<void> saveKeymap(ClientKeymap keymap) =>
      _save(_keymapKey, jsonEncode(keymap.toJson()), () => _keymap = keymap);

  Future<void> savePolling(PollingSettings settings) =>
      _save(_pollingKey, jsonEncode(settings), () => _polling = settings);

  Future<void> editFolder(
    NavigationFolder? previous,
    NavigationFolder? replacement, {
    required Set<String> registered,
  }) {
    if (busy || (previous != null && !_folders.contains(previous))) {
      throw StateError('navigation_folder_changed');
    }
    // Only the current plugin catalogue can supply new members. A hidden
    // shortcut is still registered and keeps its place.
    if (replacement != null) {
      final kept = replacement.members.where(registered.contains).toList();
      if (kept.isEmpty ||
          replacement.members.any(
            (id) =>
                !registered.contains(id) &&
                previous?.members.contains(id) != true,
          )) {
        throw StateError('navigation_registration_changed');
      }
      if (kept.length != replacement.members.length) {
        replacement = NavigationFolder(replacement.name, kept);
      }
    }
    final next = <NavigationFolder>[];
    for (final folder in _folders) {
      if (identical(previous, folder)) continue;
      final remaining = folder.members.where(registered.contains).toList();
      if (remaining.isNotEmpty) {
        next.add(
          remaining.length == folder.members.length
              ? folder
              : NavigationFolder(folder.name, remaining),
        );
      }
    }
    if (replacement != null) next.add(replacement);
    final checked = NavigationFolder.checked(next);
    return _save(_foldersKey, jsonEncode(checked), () => _folders = checked);
  }

  Future<void> pinNavigation(String id, bool pinned) async {
    if (!_validOrderId(id)) throw const FormatException('invalid_control_id');
    final next = {..._pinned};
    pinned ? next.add(id) : next.remove(id);
    if (next.length > _maxItems) {
      throw const FormatException('navigation_pins_limit');
    }
    await _save(_pinnedKey, next.toList(), () => _pinned = next);
  }

  List<String> order(String group) => _orders[group] ?? const [];

  Future<void> saveOrder(String group, List<String> itemIds) async {
    if (!_validOrderId(group) || !_validOrder(itemIds)) {
      throw const FormatException('invalid_control_order');
    }
    final next = {..._orders}..remove(group);
    next[group] = List.unmodifiable(itemIds);
    if (next.length > _maxOrders) next.remove(next.keys.first);
    await _save(_orderKey, jsonEncode(next), () => _orders = next);
  }

  static bool _validOrderId(Object? value) =>
      value is String && _orderId.hasMatch(value);

  static bool _validOrder(List<Object?> values) =>
      values.isNotEmpty &&
      values.length <= _maxItems &&
      values.every(_validOrderId) &&
      values.toSet().length == values.length;

  bool hidesPluginStatus(String plugin) => _hiddenPluginStatus.contains(plugin);
  bool hidesBadge(String plugin) => _hiddenBadges.contains(plugin);
  bool hidesNavigation(String plugin) => _hiddenNavigation.contains(plugin);

  static bool _validPluginId(Object? id) =>
      id is String && id.isNotEmpty && id.length <= 128;

  static Set<String> _hiddenIds(Object? raw) {
    if (raw is List && raw.length <= 256 && raw.every(_validPluginId)) {
      return raw.cast<String>().toSet();
    }
    return {};
  }

  Future<void> hidePluginStatus(String plugin, bool hidden) => _saveHidden(
    _pluginStatusKey,
    _hiddenPluginStatus,
    plugin,
    hidden,
    (ids) => _hiddenPluginStatus = ids,
  );

  Future<void> hideBadge(String plugin, bool hidden) => _saveHidden(
    _badgesKey,
    _hiddenBadges,
    plugin,
    hidden,
    (ids) => _hiddenBadges = ids,
  );

  Future<void> hideNavigation(String plugin, bool hidden) => _saveHidden(
    _hiddenNavigationKey,
    _hiddenNavigation,
    plugin,
    hidden,
    (ids) => _hiddenNavigation = ids,
  );

  Future<void> _saveHidden(
    String key,
    Set<String> current,
    String plugin,
    bool hidden,
    void Function(Set<String>) apply,
  ) async {
    if (!_validPluginId(plugin)) {
      throw const FormatException('plugin_preferences_invalid');
    }
    final next = {...current};
    hidden ? next.add(plugin) : next.remove(plugin);
    if (next.length > 256) throw StateError('plugin_preferences_limit');
    await _save(key, next.toList()..sort(), () => apply(next));
  }

  Future<void> _save(
    String key,
    Object value,
    void Function() apply, {
    Future<void> Function()? beforePersist,
    Future<void> Function()? restore,
  }) async {
    if (busy || _disposed) return;
    // Publish the pending write before an injected persistence callback can
    // reenter this notifier and start a conflicting edit.
    final pending = Future<void>.microtask(() async {
      if (beforePersist != null) await beforePersist();
      try {
        await persist?.call(key, value);
      } catch (_) {
        if (restore != null) await restore();
        rethrow;
      }
      apply();
    });
    _pending = pending;
    notifyListeners();
    try {
      await pending;
    } finally {
      _pending = null;
      if (!_disposed) notifyListeners();
    }
  }

  Future<void> flush() async {
    try {
      await _pending;
    } catch (_) {
      // A failed write leaves the last saved choice in place.
    }
  }

  @override
  void dispose() {
    _disposed = true;
    super.dispose();
  }
}
