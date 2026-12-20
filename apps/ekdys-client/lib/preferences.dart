/// Public settings only. Account credentials stay with the native session owner.
abstract interface class TextPreferences {
  Future<String?> getString(String key);
  Future<void> setString(String key, String value);
}

abstract interface class AccountPreferences implements TextPreferences {
  Future<bool?> getBool(String key);
  Future<List<String>?> getStringList(String key);
  Future<void> setBool(String key, bool value);
  Future<void> setStringList(String key, List<String> value);
  Future<void> remove(String key);
}

abstract interface class DisplayPreferences {
  Future<Map<String, Object?>> read(Set<String> keys);
  Future<void> write(String key, Object value);
}
