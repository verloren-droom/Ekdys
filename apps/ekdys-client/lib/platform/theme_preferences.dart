import 'package:shared_preferences/shared_preferences.dart';

import '../theme/theme_assets.dart';
import '../theme/theme_library.dart';

const themeCatalogKey = 'appearance.theme-catalog';

Future<ThemeLibrary> loadThemeLibrary({
  required ThemeImageStore? assets,
  SharedPreferencesAsync? storage,
  ThemeLimits limits = const ThemeLimits(),
}) {
  final preferences = storage ?? SharedPreferencesAsync();
  String? confirmed;
  Future<String?> read() async =>
      confirmed = await preferences.getString(themeCatalogKey);
  return ThemeLibrary.load(
    assets: assets,
    limits: limits,
    read: read,
    persist: (value) async {
      try {
        await preferences.setString(themeCatalogKey, value);
        confirmed = value;
      } catch (_) {
        // A failed reply can follow a completed write. Read once, never replay.
        final String? saved;
        try {
          saved = await preferences.getString(themeCatalogKey);
        } catch (_) {
          throw const ThemeWriteUnconfirmed();
        }
        if (saved == value) {
          confirmed = value;
        } else if (saved == confirmed) {
          rethrow;
        } else {
          throw const ThemeWriteUnconfirmed();
        }
      }
    },
  );
}
