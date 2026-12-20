import 'package:ekdys_client/theme/theme.dart';
import 'package:ekdys_client/theme/theme_assets.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:material_ui/material_ui.dart';

/// Tests using a bare MaterialApp have the default English locale.
ThemeData clientTheme(
  Brightness brightness, [
  ThemeDocument document = ThemeDocument.standard,
]) => ThemeRenderer(
  document.resolve(brightness),
  brightness,
).forScript(ScriptCategory.englishLike);

/// Reopen a stored catalog through the same lazy checks as the application.
Future<ThemeLibrary> loadTestThemes(
  String? source, {
  ThemeImageStore? assets,
}) => ThemeLibrary.load(
  read: () async => source,
  persist: (value) async {
    source = value;
  },
  assets: assets,
);
