import 'dart:io';

import 'package:flutter/widgets.dart';
import 'package:path_provider/path_provider.dart';

import 'app.dart';
import 'bridge/account_platform.dart';
import 'bridge/bundled_cli_process.dart';
import 'bridge/cli_connection.dart';
import 'bridge/client_bridge.dart';
import 'bridge/server_profile_platform.dart';
import 'theme/theme_assets.dart';
import 'theme/theme_library.dart';
import 'strings.dart';
import 'presentation_preferences.dart';
import 'preview.dart';
import 'screen_privacy.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (arguments case ['--plugin-preview']
      when Platform.isMacOS || Platform.isLinux || Platform.isWindows) {
    final (executable, custody) = await _localExecutable();
    await runPluginPreview(
      CliConnection(
        preview: true,
        custody: custody,
        executable: executable,
        verifyInstalledExecutable: true,
      ),
    );
    return;
  }
  final languages = loadClientLanguages();
  final support = _applicationSupport();
  final themes = support.then(
    (directory) => ThemeLibrary.load(
      assets: directory == null
          ? null
          : ThemeAssetStore(Directory('${directory.path}/appearance/images')),
    ),
  );
  final preferences = PresentationPreferences.load(languagesReady: languages);
  final cli = _localExecutable();
  final (
    _,
    library,
    settings,
    (executable, custody),
    pluginDirectory,
    accountCapabilities,
    nativeServerProfiles,
    screenPrivacy,
  ) = await (
    languages,
    themes,
    preferences,
    cli,
    (
      support,
      cli,
    ).wait.then((paths) => _pluginDirectory(paths.$1, paths.$2.$1)),
    AccountPlatform.capabilities(),
    ServerProfilePlatform.available(),
    preferences.then(
      (settings) => ScreenPrivacy.restore(settings.screenPrivacy),
    ),
  ).wait;
  final bridge = ClientBridge(
    connection: CliConnection(
      pluginDirectory: pluginDirectory,
      custody: custody,
      verifyInstalledExecutable: executable != null,
      executable: executable,
      nativeServerProfiles: nativeServerProfiles,
    ),
  );
  runApp(
    EkdysClient(
      bridge: bridge,
      themes: library,
      preferences: settings,
      startRuntime: true,
      accountCapabilities: accountCapabilities,
      screenPrivacy: screenPrivacy,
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

Future<(String?, PluginRuntimeCustody)> _localExecutable() async {
  try {
    final native = await BundledCliProcess.launchInfo();
    if (native != null) return native;
    final bundled = await CliConnection.locateBundledExecutable();
    if (bundled != null) {
      return (bundled, PluginRuntimeCustody.none);
    }
  } on Exception {
    // A native launcher refusal must not fall back to the unprotected launcher.
    return (null, PluginRuntimeCustody.none);
  }
  return (null, PluginRuntimeCustody.none);
}

Future<String?> _pluginDirectory(Directory? support, String? executable) async {
  if (executable == null || support == null) return null;
  try {
    await support.create(recursive: true);
    return '${support.path}${Platform.pathSeparator}plugin-library';
  } on FileSystemException {
    return null;
  }
}
