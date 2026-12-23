import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../bridge/account_connection.dart';
import '../../build_info.dart';
import '../../platform/client_installation.dart';
import '../../platform/screen_privacy.dart';
import '../../presentation_preferences.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_library.dart';
import '../../updates/client_updates.dart';
import '../client_notice.dart';
import '../page_layout.dart';
import '../server/server_settings_row.dart';
import 'device_visibility.dart';
import 'keyboard_shortcuts_panel.dart';
import 'launch_at_login_row.dart';
import 'settings_action_button.dart';
import 'settings_row.dart';
import 'settings_select.dart';
import 'theme_panel.dart';
import 'version_panel.dart';

class SettingsPanel extends StatelessWidget {
  const SettingsPanel({
    super.key,
    required this.strings,
    required this.preferences,
    required this.theme,
    this.onTheme,
    this.onLanguage,
    this.screenPrivacy,
    this.onScreenPrivacy,
    required this.themes,
    this.buildInfo,
    required this.updates,
    this.keyboard,
    this.account,
    this.serverKey,
    this.onRegistrationApplications,
    this.onAccountUpgrade,
  });
  final ClientStrings strings;
  final PresentationPreferences preferences;
  final ThemeMode theme;
  final ValueChanged<ThemeMode>? onTheme;
  final ValueChanged<ClientLanguage?>? onLanguage;
  final ({ScreenPrivacyCoverage coverage, bool? active})? screenPrivacy;
  final ValueChanged<bool>? onScreenPrivacy;
  final ThemeLibrary themes;
  final Future<ClientBuildInfo>? buildInfo;
  final ClientUpdates updates;
  final ValueListenable<bool>? keyboard;
  final AccountConnection? account;
  final Key? serverKey;
  final VoidCallback? onRegistrationApplications;
  final VoidCallback? onAccountUpgrade;

  Future<void> _openSourceRepository(BuildContext context) async {
    try {
      if (await launchUrl(
        Uri.https('github.com', '/$clientRepository'),
        mode: LaunchMode.externalApplication,
      )) {
        return;
      }
    } on Exception {
      // An unavailable launcher and an OS refusal use the same message.
    }
    if (context.mounted) {
      await showClientError(
        context,
        strings,
        strings.sourceRepositoryOpenFailed,
        title: strings.sourceRepository,
        presentation: ErrorPresentation.timedToast,
      );
    }
  }

  @override
  Widget build(BuildContext context) {
    final gap = ClientAppearance.of(context).layout.sectionGap;
    return PageBody(
      key: const ValueKey('settings-scroll'),
      maxWidth: 1120,
      child: LayoutBuilder(
        builder: (context, bounds) {
          final wide =
              bounds.maxWidth >= MediaQuery.textScalerOf(context).scale(1080);
          final columnWidth = wide
              ? (bounds.maxWidth - gap) / 2
              : bounds.maxWidth.clamp(0, 720).toDouble();
          return Center(
            child: Wrap(
              spacing: gap,
              runSpacing: gap,
              children: [
                for (final group in [
                  _preferencesSections(),
                  _systemSections(context),
                ])
                  SizedBox(
                    width: columnWidth,
                    child: Column(
                      spacing: gap,
                      crossAxisAlignment: CrossAxisAlignment.stretch,
                      children: group,
                    ),
                  ),
              ],
            ),
          );
        },
      ),
    );
  }

  List<Widget> _preferencesSections() {
    final s = strings;
    return [
      _SettingsSection(
        title: s.appearance,
        children: [
          SettingsRow(
            icon: Icons.brightness_6_outlined,
            label: Text(s.themeMode),
            wideControl: true,
            control: Wrap(
              alignment: WrapAlignment.end,
              spacing: 8,
              runSpacing: 8,
              children: [
                for (final (mode, label) in [
                  (ThemeMode.system, s.system),
                  (ThemeMode.light, s.light),
                  (ThemeMode.dark, s.dark),
                ])
                  ChoiceChip(
                    key: ValueKey('theme-${mode.name}'),
                    label: Text(label),
                    selected: theme == mode,
                    onSelected: onTheme == null ? null : (_) => onTheme!(mode),
                  ),
              ],
            ),
          ),
          ThemePanel(strings: s, library: themes),
        ],
      ),
      _SettingsSection(
        title: s.settingsGeneral,
        children: [
          SettingsRow(
            icon: Icons.language_rounded,
            label: Text(s.language),
            control: SettingsSelect<ClientLanguage?>(
              key: const ValueKey('language-select'),
              label: s.language,
              selected: preferences.language,
              onSelected: onLanguage,
              options: [
                (
                  value: null,
                  label: s.system,
                  key: const ValueKey('language-system'),
                ),
                for (final language in clientLanguages)
                  (
                    value: language,
                    label: language.nativeName,
                    key: ValueKey('language-${language.tag}'),
                  ),
              ],
            ),
          ),
          LaunchAtLoginRow(strings: s),
          if (keyboard case final presence?)
            KeyboardShortcutsPanel(
              strings: s,
              preferences: preferences,
              keyboard: presence,
            ),
        ],
      ),
    ];
  }

  List<Widget> _systemSections(BuildContext context) {
    final s = strings;
    final server = account;
    final devices = server != null && server.supported ? server.devices : null;
    final privacy = screenPrivacy;
    return [
      if (devices != null || privacy != null)
        _SettingsSection(
          key: const ValueKey('settings-privacy-section'),
          title: s.settingsPrivacy,
          children: [
            if (privacy != null)
              SettingsSwitchRow(
                switchKey: const ValueKey('settings-screen-privacy'),
                icon: Icons.shield_outlined,
                label: s.screenPrivacy,
                detail:
                    !preferences.busy &&
                        privacy.active != preferences.screenPrivacy
                    ? Text(s.screenPrivacyUnconfirmed)
                    : null,
                help: privacy.coverage == ScreenPrivacyCoverage.scene
                    ? s.screenPrivacyScene
                    : null,
                value: privacy.active == true,
                onChanged: onScreenPrivacy,
              ),
            if (devices != null)
              DeviceVisibility(directory: devices, strings: s),
          ],
        ),
      if (server != null)
        _SettingsSection(
          key: const ValueKey('settings-connection-section'),
          title: s.settingsConnection,
          children: [
            ServerSettingsRow(
              key: serverKey,
              account: server,
              strings: s,
              onRegistrationApplications: onRegistrationApplications,
            ),
            if (onAccountUpgrade != null)
              SettingsRow(
                icon: Icons.lock_outline,
                label: Text(s.accountUpgradeTitle),
                control: SettingsActionButton(
                  key: const ValueKey('settings-account-upgrade'),
                  label: s.accountUpgradeContinue,
                  icon: const Icon(Icons.arrow_forward, size: 18),
                  onPressed: onAccountUpgrade,
                ),
              ),
          ],
        ),
      _SettingsSection(
        key: const ValueKey('settings-about-section'),
        title: s.settingsAbout,
        children: [
          VersionPanel(
            strings: s,
            updates: updates,
            info: buildInfo ?? loadClientBuildInfo(),
          ),
          const Divider(height: 1),
          SettingsRow(
            icon: Icons.code_rounded,
            label: Text(s.sourceRepository),
            control: SettingsActionButton(
              key: const ValueKey('open-source-repository'),
              onPressed: () => _openSourceRepository(context),
              icon: const Icon(Icons.open_in_new_rounded, size: 18),
              label: 'GitHub',
              tooltip: '${s.sourceRepository} · GitHub',
            ),
          ),
        ],
      ),
    ];
  }
}

class _SettingsSection extends StatelessWidget {
  const _SettingsSection({
    super.key,
    required this.title,
    required this.children,
  });

  final String title;
  final List<Widget> children;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    return Card(
      margin: EdgeInsets.zero,
      child: Padding(
        padding: EdgeInsets.symmetric(
          horizontal: ClientAppearance.of(context).layout
              .insets(MediaQuery.sizeOf(context).width)
              .section
              .left,
          vertical: 12,
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            Padding(
              padding: const EdgeInsets.only(bottom: 4),
              child: Semantics(
                header: true,
                child: Text(
                  title,
                  style: theme.textTheme.titleMedium?.copyWith(
                    fontWeight:
                        ClientAppearance.of(context).typography.titleWeight ??
                        FontWeight.w700,
                  ),
                ),
              ),
            ),
            ...children,
          ],
        ),
      ),
    );
  }
}
