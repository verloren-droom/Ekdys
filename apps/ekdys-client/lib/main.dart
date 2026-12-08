import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:path_provider/path_provider.dart';

import 'app.dart';
import 'bridge/account_connection.dart';
import 'bridge/cli_connection.dart';
import 'bridge/client_bridge.dart';
import 'theme/theme_assets.dart';
import 'theme/theme_library.dart';
import 'strings.dart';
import 'presentation_preferences.dart';
import 'screen_privacy.dart';

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final languages = loadClientLanguages();
  final support = _applicationSupport();
  final themes = support.then(
    (directory) => ThemeLibrary.load(
      assets: directory == null
          ? null
          : ThemeAssetStore(Directory('${directory.path}/appearance/images')),
    ),
  );
  final preferences = PresentationPreferences.load(languagesReady: languages)
      .then((settings) async {
        if (ScreenPrivacy.supported && settings.screenPrivacy) {
          await ScreenPrivacy.apply(true);
        }
        return settings;
      });
  final (
    _,
    library,
    settings,
    executable,
    pluginDirectory,
    accountAvailable,
  ) = await (
    languages,
    themes,
    preferences,
    _nativeExecutable(),
    support.then(_pluginDirectory),
    AccountConnection.nativeAvailable(),
  ).wait;
  final bridge = ClientBridge(
    connection: CliConnection(
      pluginDirectory: pluginDirectory,
      systemCustody: Platform.isMacOS || Platform.isAndroid,
      executable: executable,
    ),
  );
  runApp(
    EkdysClient(
      bridge: bridge,
      themes: library,
      preferences: settings,
      startRuntime: true,
      accountAvailable: accountAvailable,
    ),
  );
}

Future<Directory?> _applicationSupport() async {
  try {
    return await getApplicationSupportDirectory();
  } on Exception {
    // Plain themes and settings remain usable without an application directory.
    return null;
  }
}

Future<String?> _nativeExecutable() async {
  try {
    return await const MethodChannel('app.ekdys/client')
        .invokeMethod<String>('cliExecutable');
  } on PlatformException {
    return null;
  } on MissingPluginException {
    return null;
  }
}

Future<String?> _pluginDirectory(Directory? support) async {
  if (!CliConnection.supported || support == null) return null;
  try {
    await support.create(recursive: true);
    return '${support.path}${Platform.pathSeparator}plugin-library';
  } on FileSystemException {
    return null;
  }
}
