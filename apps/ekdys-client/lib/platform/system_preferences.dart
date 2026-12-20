import 'package:shared_preferences/shared_preferences.dart';

import '../preferences.dart';

/// One lazy store per client, shared by the public account, theme and UI settings.
final class SystemPreferences
    implements AccountPreferences, DisplayPreferences {
  late final _storage = SharedPreferencesAsync();

  @override
  Future<Map<String, Object?>> read(Set<String> keys) =>
      _storage.getAll(allowList: keys);

  @override
  Future<void> write(String key, Object value) => switch (value) {
    final List<String> ids => setStringList(key, ids),
    final String text => setString(key, text),
    final bool enabled => setBool(key, enabled),
    final double width => _storage.setDouble(key, width),
    _ => throw ArgumentError.value(key),
  };

  @override
  Future<String?> getString(String key) => _storage.getString(key);
  @override
  Future<bool?> getBool(String key) => _storage.getBool(key);
  @override
  Future<List<String>?> getStringList(String key) =>
      _storage.getStringList(key);
  @override
  Future<void> setString(String key, String value) =>
      _storage.setString(key, value);
  @override
  Future<void> setBool(String key, bool value) => _storage.setBool(key, value);
  @override
  Future<void> setStringList(String key, List<String> value) =>
      _storage.setStringList(key, value);
  @override
  Future<void> remove(String key) => _storage.remove(key);
}
