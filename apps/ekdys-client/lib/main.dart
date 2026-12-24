import 'package:flutter/widgets.dart';

import 'app.dart';
import 'bridge/cli_connection.dart';
import 'bridge/client_bridge.dart';
import 'bridge/preview_session.dart';
import 'platform/account_platform.dart';
import 'platform/cli_launcher.dart';
import 'platform/client_installation.dart';
import 'platform/preview_process.dart';
import 'platform/screen_privacy.dart';
import 'platform/server_profile_platform.dart';
import 'platform/system_preferences.dart';
import 'presentation_preferences.dart';
import 'preview.dart';
import 'theme/theme_preferences.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  if (arguments case ['--plugin-preview'] when CliLauncher.supportsPreview) {
    final cli = await CliLauncher.discover(preview: true);
    final runtime = CliConnection(
      preview: true,
      launcher: cli.launcher,
      executable: cli.executable,
      verifyInstalledExecutable: true,
    );
    await runPreviewProcess(
      (transport) => runPluginPreview(PreviewSession(runtime, transport)),
    );
  }
  final storage = SystemPreferences();
  final support = ClientDirectories.locate();
  final themes = support.then(
    (directory) =>
        loadThemeLibrary(storage: storage, assets: directory?.themeAssets),
  );
  final preferences = PresentationPreferences.load(storage: storage);
  final cli = CliLauncher.discover();
  final (
    library,
    settings,
    installation,
    pluginDirectory,
    accountCapabilities,
    profileTransport,
    screenPrivacy,
  ) = await (
    themes,
    preferences,
    cli,
    (support, cli).wait.then(
      (paths) async => paths.$2.executable == null
          ? null
          : await paths.$1?.preparePluginLibrary(),
    ),
    AccountPlatform.capabilities(),
    ServerProfilePlatform.detect(),
    preferences.then(
      (settings) => ScreenPrivacy.restore(settings.screenPrivacy),
    ),
  ).wait;
  final bridge = ClientBridge(
    connection: CliConnection(
      pluginDirectory: pluginDirectory,
      launcher: installation.launcher,
      verifyInstalledExecutable: true,
      executable: installation.executable,
      profileTransport: profileTransport,
    ),
  );
  runApp(
    EkdysClient(
      bridge: bridge,
      themes: library,
      preferences: settings,
      accountStorage: storage,
      startRuntime: true,
      accountCapabilities: accountCapabilities,
      screenPrivacy: screenPrivacy,
    ),
  );
}
