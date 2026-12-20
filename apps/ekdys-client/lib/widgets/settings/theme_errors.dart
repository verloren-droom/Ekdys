import '../../strings.dart';
import '../../theme/theme_library.dart';

String themeErrorMessage(ClientStrings s, Object error) => switch (error) {
  ThemeWriteUnconfirmed() => s.themeUnconfirmed,
  FormatException(message: 'theme_limit') => s.themeLimitReached,
  FormatException(message: 'theme_asset_storage') => s.themeImageUnavailable,
  FormatException(message: 'theme_assets_storage_limit') => s.themeImagesFull,
  FormatException(message: 'theme_import_size') => s.themeImportTooLarge,
  FormatException(
    message: 'theme_package_size' ||
        'theme_package_expanded_size' ||
        'theme_size' ||
        'json_size',
  ) =>
    s.themePackageTooLarge,
  FormatException(message: 'theme_duplicate') => s.themeDuplicate,
  FormatException() => s.themeInvalid,
  _ => s.themeSaveFailed,
};
