import '../preferences.dart';
import 'theme_assets.dart';
import 'theme_library.dart';

const themeCatalogKey = 'appearance.theme-catalog';

Future<ThemeLibrary> loadThemeLibrary({
  required ThemeImageStore? assets,
  required TextPreferences storage,
  ThemeLimits limits = const ThemeLimits(),
}) {
  String? confirmed;
  Future<String?> read() async =>
      confirmed = await storage.getString(themeCatalogKey);
  return ThemeLibrary.load(
    assets: assets,
    limits: limits,
    read: read,
    persist: (value) async {
      try {
        await storage.setString(themeCatalogKey, value);
        confirmed = value;
      } catch (_) {
        // A failed reply can follow a completed write. Read once, never replay.
        final String? saved;
        try {
          saved = await storage.getString(themeCatalogKey);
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
