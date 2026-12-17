import 'widgets/client_notice.dart';
import 'widgets/client_menu_item.dart';

import 'dart:async';
import 'dart:io';
import 'dart:ui' show AppExitResponse, FlutterView;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

import 'bridge/client_bridge.dart';
import 'bridge/account_connection.dart';
import 'bridge/account_platform.dart';
import 'bridge/cli_connection.dart';
import 'bridge/plugin_library.dart';
import 'account/account_action.dart';
import 'account/account_avatar.dart';
import 'system_notifications.dart';
import 'desktop_tray.dart';
import 'shortcuts.dart';
import 'presentation_preferences.dart';
import 'screen_privacy.dart';
import 'build_info.dart';
import 'navigation/client_page.dart';
import 'updates/client_updates.dart';
import 'keyboard_presence.dart';
import 'navigation/navigation_badge.dart';
import 'workspace_window.dart';
import 'workspace_sync.dart';
import 'strings.dart';
import 'widgets/account/account_panel.dart';
import 'widgets/account/account_switcher.dart';
import 'widgets/account/account_upgrade_dialog.dart';
import 'widgets/account/account_announcements_panel.dart';
import 'widgets/plugins/add_plugin_dialog.dart';
import 'widgets/plugins/disabled_plugin_workspace.dart';
import 'widgets/plugins/https_credential_dialog.dart';
import 'widgets/plugins/plugin_drop_target.dart';
import 'widgets/plugins/plugin_consent_dialog.dart';
import 'widgets/plugins/plugin_manager_panel.dart';
import 'widgets/page_layout.dart';
import 'widgets/workspace/plugin_workspace.dart';
import 'widgets/workspace/plugin_action_icon.dart';
import 'widgets/navigation/client_navigation.dart';
import 'widgets/navigation/navigation_folder_menu.dart';
import 'navigation/navigation_folder.dart';
import 'widgets/navigation/client_status_bar.dart';
import 'widgets/settings/settings_panel.dart';
import 'widgets/server/server_setup_dialog.dart';
import 'widgets/server/server_announcements.dart';
import 'widgets/server/server_management_panel.dart';
import 'widgets/navigation/navigation_entry.dart';
import 'theme/theme.dart';
import 'widgets/page_entrance.dart';
import 'theme/theme_library.dart';
import 'theme/theme_config.dart';
import 'theme/theme_assets.dart';

class EkdysClient extends StatefulWidget {
  const EkdysClient({
    super.key,
    required this.bridge,
    this.themes,
    this.preferences,
    this.accountStorage,
    this.startRuntime = false,
    this.accountCapabilities = const {},
    this.screenPrivacy,
  });
  final ClientBridge bridge;
  final ThemeLibrary? themes;
  final PresentationPreferences? preferences;
  final SharedPreferencesAsync? accountStorage;
  final bool startRuntime;
  final Set<AccountCapability> accountCapabilities;
  final ScreenPrivacy? screenPrivacy;
  @override
  State<EkdysClient> createState() => _EkdysClientState();
}

class _EkdysClientState extends State<EkdysClient> {
  ClientPage _page = ClientPage.plugins;
  late final AppLifecycleListener _lifecycle;
  late final DesktopTray _tray;
  late final AccountConnection _accountConnection;
  late final ThemeLibrary _themes;
  late ClientThemeConfig _appearance;
  late ThemeData _lightTheme;
  late ThemeData _darkTheme;

  void _loadTheme() {
    _appearance = _themes.active;
    _lightTheme = clientTheme(Brightness.light, _appearance);
    _darkTheme = clientTheme(Brightness.dark, _appearance);
  }

  late final PresentationPreferences _preferences;
  late final Future<ClientBuildInfo> _buildInfo = ClientBuildInfo.load();
  bool _windowHidden = false;
  late final ClientUpdates _updates;
  late final KeyboardPresence _keyboard;
  bool _accountOpen = false;
  AccountUpgrade? _accountUpgrade;
  bool _announcementPending = false;
  DialogRoute<bool>? _signInCheck;
  bool _accountPickerOpen = false;
  final _navigator = GlobalKey<NavigatorState>();
  Timer? _registrationPoll;
  final _workspaceSync = WorkspaceSync();
  (int, int)? _registrationActivity;
  (int, Set<String>)? _avatarActivity;
  final _notifications = SystemNotifications();
  bool _registrationNotificationInFlight = false;
  DialogRoute<List<String>>? _consentRoute;
  (ClientBridge, int)? _consentGeneration;
  bool _consentSyncScheduled = false;
  Future<void>? _serverRestore;
  Completer<void>? _runtimeStartup;
  bool _endingSession = false;
  Future<void>? _sessionFinish;
  bool _suspending = false;
  bool _retainingTrayInterface = false;
  bool _trayIdleScheduled = false;
  final _navigation = GlobalKey();
  final _workspaceKeys = <ClientBridge, GlobalKey>{};
  final _serverSettingsKey = GlobalKey();
  late final WorkspaceWindow _workspaceWindow;
  final _windows =
      <String, ({FlutterView view, String digest, ClientBridge owner})>{};
  final _openingWindows = <String, ClientBridge>{};
  InstalledPlugin? _workspaceEntry;
  ({String id, String digest, Key key})? _pluginToEnable;
  final _siblings = <ClientBridge>{};
  ClientBridge? _foreground;
  bool _canDetach = false;

  ClientBridge get bridge => _foreground ?? widget.bridge;
  Iterable<ClientBridge> get _owners => [widget.bridge, ..._siblings];
  bool _inWindow(ClientBridge owner) =>
      _windows.values.any((w) => w.owner == owner);
  ClientBridge _ownerFor(InstalledPlugin plugin) =>
      _windows[plugin.name]?.owner ??
      _owners.where((owner) => owner.plugin == plugin.name).firstOrNull ??
      bridge;

  ClientBridge _chooseOwner(InstalledPlugin plugin, {bool focus = true}) {
    var owner =
        _windows[plugin.name]?.owner ??
        _openingWindows[plugin.name] ??
        _owners
            .where((candidate) => candidate.plugin == plugin.name)
            .firstOrNull;
    owner ??= _owners
        .where(
          (candidate) =>
              !_inWindow(candidate) &&
              !_openingWindows.containsValue(candidate) &&
              candidate.plugin.isEmpty &&
              !candidate.busy,
        )
        .firstOrNull;
    if (owner == null) {
      owner = ClientBridge.forWindow(widget.bridge)
        ..addListener(_bridgeChanged);
      _siblings.add(owner);
    }
    final chosen = owner;
    if (focus && chosen != bridge) setState(() => _foreground = chosen);
    return chosen;
  }

  void _showEntry(InstalledPlugin plugin) {
    final window = _windows[plugin.name];
    if (window != null) {
      unawaited(_workspaceWindow.focus(window.view.viewId));
      return;
    }
    final owner = _ownerFor(plugin);
    setState(() {
      _workspaceEntry = plugin;
      if (owner.isActive(plugin)) _foreground = owner;
    });
    _selectPage(ClientPage.workspace);
  }

  void _openPluginManagement(ClientBridge owner, InstalledPlugin plugin) {
    final target = (plugin.name, plugin.sha256);
    if (_suspending ||
        _endingSession ||
        owner.isActive(plugin) ||
        !owner.library.items.any(
          (item) => item.canEnable && (item.name, item.sha256) == target,
        )) {
      return;
    }
    _selectPage(
      ClientPage.plugins,
      pluginToEnable: (
        id: plugin.name,
        digest: plugin.sha256,
        key: UniqueKey(),
      ),
    );
    if (_windows[plugin.name]?.owner == owner) {
      unawaited(_workspaceWindow.focusMain());
    }
  }

  AccountAction get _accountAction => _accountConnection.id == null
      ? AccountAction.signIn
      : AccountAction.signOut;
  ClientStrings get _strings => switch (_preferences.language) {
    final ClientLanguage language => ClientStrings(language),
    null => ClientStrings.resolve(
      WidgetsBinding.instance.platformDispatcher.locale,
    ),
  };

  void _openPage(String page) {
    if (!mounted || _suspending) return;
    if (page != 'account') {
      _navigator.currentState?.popUntil((route) => route.isFirst);
    }
    switch (page) {
      case 'plugin':
        if (bridge.status == BridgeStatus.active && bridge.view != null) {
          _focusWorkspace();
        }
      case 'plugins':
        _selectPage(ClientPage.plugins);
      case 'settings':
        _selectPage(ClientPage.settings);
      case 'account':
      case 'switchAccount':
        final context = _navigator.currentState?.overlay?.context;
        if (context != null) {
          _account(context, _strings, switching: page == 'switchAccount');
        }
    }
  }

  Future<void> _restoreTrayAction(
    String action,
    (String, String)? owner,
  ) async {
    if (action == 'plugins' || action == 'settings') {
      _openPage(action);
      return;
    }
    await _runtimeStartup?.future;
    if (!mounted || _endingSession || _suspending || _windowHidden) return;
    _restoreServer();
    await _serverRestore;
    if (!mounted || _endingSession || _suspending || _windowHidden) return;
    final context = _navigator.currentState?.overlay?.context;
    if (context == null || !context.mounted) return;
    if (action == 'signIn') {
      if (_accountConnection.id == null) await _account(context, _strings);
    } else if (owner != null &&
        owner == _accountConnection.authenticatedAccount) {
      await _account(context, _strings, switching: action == 'switchAccount');
    }
  }

  void _updateTray() {
    final view = bridge.status == BridgeStatus.active ? bridge.view : null;
    final strings = _strings;
    _tray.update(
      strings,
      entryGeneration: view?.trayLabel == null ? null : bridge.widgetGeneration,
      entryLabel: view?.localizedTrayLabel(
        strings.selectedLanguage.locale.languageCode,
      ),
      accountAction: _accountAction,
      accountSession: _accountConnection.session,
      keymap: _preferences.keymap,
      keyboardPresent: _keyboard.value,
    );
  }

  void _restoreServer() {
    if (_serverRestore == null &&
        !_endingSession &&
        !_suspending &&
        !_windowHidden &&
        _accountConnection.canConnect &&
        !bridge.busy) {
      _serverRestore = Future.microtask(() async {
        if (!mounted || _endingSession || _suspending || _windowHidden) {
          _serverRestore = null;
          return;
        }
        final restored = await _accountConnection.restoreServer();
        if (!restored || _windowHidden) {
          _serverRestore = null;
          if (mounted) _restoreServer();
        } else if (mounted && !_endingSession) {
          await _restoreAccount();
        }
      });
    }
  }

  Future<void> _restoreAccount() async {
    final restored = await _accountConnection.restoreAccount(
      _strings.signInLabels,
    );
    if (restored) {
      await _refreshAccountProfile();
      if (_page == ClientPage.workspace) {
        await _openSignedInWorkspace(_activeServerPlugin);
      }
    }
    final context = _navigator.currentState?.overlay?.context;
    if (mounted && context != null && context.mounted) {
      _reportAccountStorageIssue(context, _strings);
    }
    if (!restored && mounted) unawaited(_findAccountUpgrade());
  }

  Future<void> _findAccountUpgrade() async {
    final upgrade = await AccountUpgrade.find(_accountConnection);
    if (!mounted || upgrade == null) return;
    setState(() => _accountUpgrade = upgrade);
    if (!upgrade.deferred && _navigator.currentState?.canPop() == false) {
      await _continueAccountUpgrade(upgrade);
    }
  }

  Future<void> _continueAccountUpgrade(AccountUpgrade upgrade) async {
    final context = _navigator.currentState?.overlay?.context;
    final account = _accountConnection;
    if (context == null ||
        !context.mounted ||
        _accountOpen ||
        _endingSession ||
        _windowHidden ||
        _suspending ||
        bridge.busy ||
        !upgrade.canContinue) {
      return;
    }
    _accountOpen = true;
    final strings = _strings;
    try {
      final choice = await showAccountUpgrade(context, strings, upgrade.origin);
      if (!context.mounted ||
          _endingSession ||
          _windowHidden ||
          !upgrade.canContinue) {
        return;
      }
      if (choice == false) await upgrade.defer();
      if (choice != true || !context.mounted) return;
      final owner = await _signIn(context, strings);
      if (owner == null || !context.mounted) return;
      final saved = await upgrade.complete(owner);
      if (saved == null ||
          !mounted ||
          !context.mounted ||
          account.session != owner) {
        return;
      }
      if (saved) {
        setState(() => _accountUpgrade = null);
        showClientSuccess(context, strings.accountUpgradeComplete);
      } else if (account.sessionStorageIssue == null) {
        showClientError(
          context,
          strings,
          strings.accountSessionStorageUnavailable,
          title: strings.signIn,
          presentation: ErrorPresentation.dismissibleToast,
        );
      }
    } finally {
      _accountOpen = false;
      if (mounted) _scheduleRegistrationPoll();
    }
  }

  void _reportAccountStorageIssue(BuildContext context, ClientStrings strings) {
    final message = switch (_accountConnection.sessionStorageIssue) {
      SessionStorageIssue.signingRequired =>
        strings.accountSessionSigningRequired,
      SessionStorageIssue.unavailable =>
        strings.accountSessionStorageUnavailable,
      null => null,
    };
    if (message != null) {
      unawaited(
        showClientError(
          context,
          strings,
          message,
          title: strings.signIn,
          presentation: ErrorPresentation.dismissibleToast,
        ),
      );
    }
  }

  Future<void> _refreshAccountProfile() async {
    if (_accountConnection.session == null ||
        _accountConnection.administrator) {
      return;
    }
    try {
      await _accountConnection.refreshProfile();
    } on Object {
      // The account bridge owns transport cleanup.
    }
  }

  int? _polledAdminSession;
  bool _pollingApprovals = false;

  void _scheduleRegistrationPoll({bool resumed = false}) {
    final connection = _accountConnection;
    final session = connection.session;
    if (_endingSession ||
        _suspending ||
        session == null ||
        (connection.management?.status['registrationApprovals'] != true &&
            connection.management?.status['userDirectory'] != true)) {
      _registrationPoll?.cancel();
      _registrationPoll = null;
      _polledAdminSession = null;
      return;
    }
    if (resumed || _polledAdminSession != session) {
      _registrationPoll?.cancel();
      _registrationPoll = null;
      _polledAdminSession = null;
    }
    if (_pollingApprovals || connection.busy || _accountOpen) return;
    final delay = _polledAdminSession == null
        ? Duration.zero
        : Duration(seconds: _windowHidden ? 60 : 30);
    _registrationPoll ??= Timer(delay, () async {
      _registrationPoll = null;
      bool current() =>
          mounted &&
          !_endingSession &&
          !_suspending &&
          !_accountOpen &&
          connection.session == session &&
          connection.administrator;
      if (!current() || connection.busy) return;
      _pollingApprovals = true;
      _polledAdminSession = session;
      try {
        if (connection.management?.status['registrationApprovals'] == true) {
          try {
            await connection.management?.manageRegistration({
              'operation': 'get-pending-count',
            });
          } on Exception {
            // Retain the last confirmed count until the next successful read.
          }
        }
        if (current() &&
            !connection.busy &&
            connection.management?.status['userDirectory'] == true) {
          await connection.management?.manageModeration({
            'operation': 'pending',
          });
        }
      } on Exception {
        // Retain the last confirmed queue across temporary transport failures.
      } finally {
        _pollingApprovals = false;
        if (mounted) _scheduleRegistrationPoll();
      }
    });
  }

  void _registrationActivityChanged() {
    final session = _accountConnection.administrator
        ? _accountConnection.session
        : null;
    final avatars =
        (_accountConnection.management?.pendingAvatarSubmissions ??
        const <String>{});
    final previousAvatars = _avatarActivity;
    _avatarActivity = session == null ? null : (session, avatars);
    if (previousAvatars != null &&
        previousAvatars.$2.isNotEmpty &&
        (previousAvatars.$1 != session || avatars.isEmpty)) {
      unawaited(_notifications.clear(ClientNotification.avatarReview));
    }
    if (session != null &&
        avatars.isNotEmpty &&
        (previousAvatars?.$1 != session ||
            !previousAvatars!.$2.containsAll(avatars))) {
      unawaited(_notifyAvatarReview(session, avatars));
      final context = _navigator.currentState?.overlay?.context;
      if (context != null && !_windowHidden && !_endingSession) {
        ScaffoldMessenger.maybeOf(context)?.showSnackBar(
          SnackBar(
            content: Text(_strings.avatarReviewNotice),
            action: SnackBarAction(
              label: _strings.viewReview,
              onPressed: () {
                if (_accountConnection.session == session &&
                    _accountConnection.administrator) {
                  _selectPage(ClientPage.serverUsers);
                }
              },
            ),
            duration: const Duration(seconds: 5),
          ),
        );
      }
    }
    final previous = _registrationActivity;
    final count =
        (_accountConnection.management?.pendingRegistrationCount ?? 0);
    _registrationActivity = session == null ? null : (session, count);
    if (previous != null &&
        previous.$2 > 0 &&
        (previous.$1 != session || count == 0)) {
      unawaited(_notifications.clear(ClientNotification.registration));
    }
    if (session == null) return;
    final last = previous?.$1 == session ? previous!.$2 : 0;
    if (count > last && !_registrationNotificationInFlight) {
      unawaited(_notifyRegistration(session));
    }
  }

  Future<void> _notifyAvatarReview(int session, Set<String> submissions) async {
    bool current() =>
        mounted &&
        !_endingSession &&
        _accountConnection.session == session &&
        (_accountConnection.management?.pendingAvatarSubmissions ??
                const <String>{})
            .any(submissions.contains);
    if (!current() || !await _notifications.requestPermission() || !current()) {
      return;
    }
    await _notifications.show(
      ClientNotification.avatarReview,
      _strings.avatarReview,
      _strings.avatarReviewNotice,
    );
    if (!current() &&
        (_accountConnection.management?.pendingAvatarSubmissions ??
                const <String>{})
            .isEmpty) {
      await _notifications.clear(ClientNotification.avatarReview);
    }
  }

  Future<void> _notifyRegistration(int session) async {
    bool current() =>
        mounted &&
        !_endingSession &&
        _accountConnection.administrator &&
        _accountConnection.session == session &&
        (_accountConnection.management?.pendingRegistrationCount ?? 0) > 0 &&
        _page != ClientPage.registrationApplications;
    if (!current() || _windowHidden || _accountOpen) return;
    _registrationNotificationInFlight = true;
    try {
      if (!await _notifications.requestPermission() || !current()) return;
      final strings = _strings;
      final posted = await _notifications.show(
        ClientNotification.registration,
        strings.registrationApplications,
        strings.registrationNotificationPrompt,
      );
      if (posted && !current()) {
        await _notifications.clear(ClientNotification.registration);
      }
    } finally {
      _registrationNotificationInFlight = false;
    }
  }

  void _accountChanged() {
    _scheduleRegistrationPoll();
    _registrationActivityChanged();
    for (final owner in _owners) {
      owner.accountChanged();
    }
    if (!_accountConnection.busy) _scheduleConsentDialog();
    _restoreServer();
    if (_page.requiresAdministrator && !_accountConnection.administrator ||
        _page == ClientPage.accountAnnouncements &&
            _accountConnection.id == null) {
      _page = ClientPage.account;
    }
    _preferencesChanged();
  }

  int? _conversationWorkspaceGeneration;

  void _bridgeChanged() {
    _scheduleWorkspaceSync();
    _scheduleTraySuspension();
    _restoreServer();
    _updateTray();
    _scheduleConsentDialog();
    final active = bridge.status == BridgeStatus.active && bridge.view != null;
    if (!active) {
      _conversationWorkspaceGeneration = null;
    } else if (bridge.view!.conversation) {
      _conversationWorkspaceGeneration = bridge.widgetGeneration;
    }
    if (_page == ClientPage.workspace &&
        !active &&
        bridge.pendingConsent == null) {
      if (_workspaceEntry == null) setState(() => _page = ClientPage.plugins);
      if (bridge.error ?? bridge.runtime.error case final code?) {
        WidgetsBinding.instance.addPostFrameCallback((_) {
          final context = _navigator.currentContext;
          if (!mounted || context == null) return;
          unawaited(
            showClientError(
              context,
              _strings,
              _strings.pluginLibraryError(code),
              presentation: ErrorPresentation.dismissibleToast,
            ),
          );
        });
      }
    }
  }

  void _focusWorkspace() {
    final window = _windows[bridge.plugin];
    if (window != null) {
      unawaited(_workspaceWindow.focus(window.view.viewId));
    } else {
      _workspaceEntry = bridge.library.items
          .where((p) => p.name == bridge.plugin)
          .firstOrNull;
      _selectPage(ClientPage.workspace);
    }
  }

  Future<bool> _separateWorkspace(ClientBridge owner) async {
    try {
      return await owner.separate();
    } catch (error) {
      final context = _navigator.currentContext;
      if (mounted && context != null) {
        await _showPluginError(
          context,
          error is CliOperationError ? error.code : 'gui_response_invalid',
        );
      }
      return false;
    }
  }

  Future<void> _detachWorkspace(InstalledPlugin plugin, String title) async {
    final existing = _windows[plugin.name];
    if (existing != null) {
      await _workspaceWindow.focus(existing.view.viewId);
      return;
    }
    if (!_canDetach || _openingWindows.containsKey(plugin.name)) return;
    final owner = _chooseOwner(plugin, focus: false);
    _openingWindows[plugin.name] = owner;
    FlutterView? nativeView;
    try {
      final generation = owner.widgetGeneration;
      if (owner.isActive(plugin) && !await _separateWorkspace(owner)) return;
      nativeView = await _workspaceWindow.open(title);
      if (nativeView == null ||
          !mounted ||
          _endingSession ||
          generation != owner.widgetGeneration ||
          !owner.library.items.any(
            (p) => p.name == plugin.name && p.sha256 == plugin.sha256,
          )) {
        return;
      }
      final view = nativeView;
      setState(() {
        _windows[plugin.name] = (
          view: view,
          digest: plugin.sha256,
          owner: owner,
        );
        if (_page == ClientPage.workspace &&
            (_workspaceEntry?.name ?? bridge.plugin) == plugin.name) {
          _workspaceEntry = null;
          _page = ClientPage.plugins;
        }
      });
      nativeView = null;
    } catch (error) {
      if (mounted) {
        await _showPluginError(
          _navigator.currentContext!,
          error is CliOperationError ? error.code : 'gui_response_invalid',
        );
      }
    } finally {
      if (nativeView != null) await _workspaceWindow.close(nativeView.viewId);
      _openingWindows.remove(plugin.name);
    }
  }

  void _workspaceClosed(int viewId) {
    final entry = _windows.entries
        .where((e) => e.value.view.viewId == viewId)
        .firstOrNull;
    if (!mounted || entry == null) return;
    final owner = entry.value.owner;
    setState(() {
      _windows.remove(entry.key);
      if (!_endingSession) {
        final installed = owner.library.items
            .where((p) => p.name == entry.key && p.sha256 == entry.value.digest)
            .firstOrNull;
        if (installed != null) {
          _foreground = owner;
          _workspaceEntry = installed;
          _page = ClientPage.workspace;
        }
      }
    });
  }

  void _libraryChanged() {
    _scheduleTraySuspension();
    if (bridge.library.busy || bridge.library.catalogReadFailed) return;
    final selected = _workspaceEntry;
    if (selected != null &&
        !bridge.library.items.any(
          (p) => p.name == selected.name && p.sha256 == selected.sha256,
        )) {
      setState(() {
        _workspaceEntry = null;
        if (_page == ClientPage.workspace) _page = ClientPage.plugins;
      });
    }
    for (final entry in _windows.entries.toList()) {
      if (!bridge.library.items.any(
        (p) => p.name == entry.key && p.sha256 == entry.value.digest,
      )) {
        setState(() => _windows.remove(entry.key));
        unawaited(_workspaceWindow.close(entry.value.view.viewId));
      }
    }
  }

  void _scheduleConsentDialog() {
    if (_consentSyncScheduled ||
        (bridge.pendingConsent == null && _consentRoute == null)) {
      return;
    }
    _consentSyncScheduled = true;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      _consentSyncScheduled = false;
      if (mounted) unawaited(_syncConsentDialog());
    });
    WidgetsBinding.instance.ensureVisualUpdate();
  }

  Future<void> _syncConsentDialog() async {
    final navigator = _navigator.currentState;
    if (navigator == null) return;
    final owner = bridge;
    final pending = owner.pendingConsent;
    final generation = owner.widgetGeneration;
    if (pending == null || _consentGeneration != (owner, generation)) {
      final previous = _consentRoute;
      _consentRoute = null;
      if (previous != null && previous.isActive) {
        navigator.removeRoute(previous);
      }
    }
    if (pending == null ||
        bridge.busy ||
        _consentRoute != null ||
        _page != ClientPage.plugins) {
      return;
    }
    final plugin = bridge.plugin;
    final installed = bridge.library.items
        .where((entry) => entry.name == plugin)
        .firstOrNull;
    final permissions = bridge.permissions;
    final lifetime = bridge.permissionLifetime;
    final canRemember = bridge.canRememberConsent;
    final review = bridge.consentReview;
    var remember = false;
    var revoke = false;
    final route = DialogRoute<List<String>>(
      context: navigator.context,
      barrierDismissible: false,
      builder: (_) => PluginConsentDialog(
        plugin: plugin,
        pluginLabel: installed?.localizedLabel(
          _strings.selectedLanguage.locale.languageCode,
        ),
        permissions: permissions,
        lifetimeSeconds: lifetime,
        initialGrants: review?.granted,
        initialRemember: review?.remembered ?? false,
        onRemember: canRemember ? (value) => remember = value : null,
        onRevoke: installed != null && review?.granted.isNotEmpty == true
            ? () => revoke = true
            : null,
        storageHint:
            installed != null &&
                !canRemember &&
                Platform.isMacOS &&
                bridge.runtime.systemCustody &&
                !bridge.runtime.capabilities.contains('plugin.approvals')
            ? _strings.pluginKeychainSigningRequired
            : null,
        strings: _strings,
      ),
    );
    _consentRoute = route;
    _consentGeneration = (owner, generation);
    final selected = await navigator.push(route);
    if (!mounted || !identical(_consentRoute, route)) return;
    _consentRoute = null;
    if (!identical(bridge, owner) ||
        generation != bridge.widgetGeneration ||
        _page != ClientPage.plugins) {
      return;
    }
    if (revoke && installed != null) {
      final error = await bridge.revokeInstalled(installed);
      if (mounted && error != null) {
        await _showPluginError(navigator.context, error);
      }
      return;
    }
    final accepted = await bridge.consent(
      pending,
      selected,
      remember: selected != null && remember,
    );
    if (mounted &&
        _page == ClientPage.plugins &&
        !accepted &&
        selected != null) {
      final code = bridge.error ?? bridge.runtime.error;
      if (code != null) {
        await _showPluginError(navigator.context, code);
      }
    }
    if (accepted &&
        mounted &&
        _page == ClientPage.plugins &&
        identical(bridge, owner)) {
      if (_inWindow(owner) && !await _separateWorkspace(owner)) return;
      if (mounted && identical(bridge, owner)) _focusWorkspace();
    }
  }

  Future<void> _showPluginError(BuildContext context, String code) =>
      showClientError(
        context,
        _strings,
        _strings.pluginLibraryError(code),
        title: _strings.permission,
      );

  Future<void> _openInstalledPlugin(
    InstalledPlugin plugin, {
    bool review = false,
    bool reconnect = false,
  }) async {
    final window = _windows[plugin.name];
    if (window != null &&
        !review &&
        !reconnect &&
        window.owner.isActive(plugin)) {
      await _workspaceWindow.focus(window.view.viewId);
      return;
    }
    final owner = _chooseOwner(plugin);
    if (!review && !reconnect && owner.isActive(plugin)) {
      _focusWorkspace();
      return;
    }
    if (owner.busy ||
        owner.library.busy ||
        !owner.library.items.contains(plugin)) {
      return;
    }
    _selectPage(ClientPage.plugins, pluginToEnable: _pluginToEnable);
    for (final other in _owners.where(
      (candidate) =>
          candidate != owner && candidate.status == BridgeStatus.active,
    )) {
      if (!await _separateWorkspace(other) || !mounted || bridge != owner) {
        return;
      }
    }
    final enabling = owner.enable(plugin, review: review);
    final generation = owner.widgetGeneration;
    await enabling;
    if (!mounted || bridge != owner || owner.widgetGeneration != generation) {
      return;
    }
    final navigator = _navigator.currentState;
    final code = bridge.error;
    if (mounted &&
        navigator != null &&
        bridge.status == BridgeStatus.failed &&
        code != null) {
      await _showPluginError(navigator.context, code);
      return;
    }
    if (mounted &&
        _page == ClientPage.plugins &&
        bridge.widgetGeneration == generation &&
        bridge.status == BridgeStatus.active &&
        bridge.plugin == plugin.name) {
      if (_inWindow(owner) && !await _separateWorkspace(owner)) return;
      if (mounted && identical(bridge, owner)) _focusWorkspace();
    }
  }

  void _selectPage(
    ClientPage page, {
    ({String id, String digest, Key key})? pluginToEnable,
  }) {
    if ((page.requiresAdministrator && !_accountConnection.administrator) ||
        (page == ClientPage.serverPluginDetails &&
            _page != ClientPage.serverPluginSettings)) {
      return;
    }
    final leavingConsent =
        _page == ClientPage.plugins &&
        page != _page &&
        (bridge.status == BridgeStatus.connecting ||
            bridge.status == BridgeStatus.consent);
    if (page != _page && !_inWindow(bridge)) bridge.cancelDevice();
    if (page == ClientPage.registrationApplications && page != _page) {
      unawaited(_notifications.clear(ClientNotification.registration));
    }
    setState(() {
      _page = page;
      _pluginToEnable = pluginToEnable;
    });
    if (leavingConsent) {
      unawaited(bridge.stop());
    }
  }

  @override
  void initState() {
    super.initState();
    _themes = widget.themes ?? ThemeLibrary();
    _loadTheme();
    _themes.addListener(_themeChanged);
    _preferences = widget.preferences ?? PresentationPreferences();
    _preferences.addListener(_preferencesChanged);
    _updates = ClientUpdates()..addListener(_preferencesChanged);
    _workspaceWindow = WorkspaceWindow(_workspaceClosed);
    unawaited(
      _workspaceWindow.available().then((available) {
        if (mounted && available) setState(() => _canDetach = true);
      }),
    );
    _keyboard = KeyboardPresence();
    _accountConnection = AccountConnection(
      capabilities: widget.accountCapabilities,
      runtime: bridge.runtime,
      storage: widget.accountStorage,
    )..addListener(_accountChanged);
    bridge.account = _accountConnection;
    bridge.notificationLabels = () {
      final strings = _strings;
      return [
        strings.pluginNotificationTitle,
        strings.pluginNotificationPrompt,
      ];
    };
    bridge.httpsCredential =
        (profile, remaining, cancelled, requestRecipient) async {
          final context = _navigator.currentContext;
          if (context == null ||
              WidgetsBinding.instance.lifecycleState !=
                  AppLifecycleState.resumed) {
            return null;
          }
          return showHttpsCredential(
            context,
            _strings,
            profile,
            requestRecipient,
            cancelled,
          );
        };
    bridge.confirmDevice = (plugin, capability, preview, remaining) async {
      final context = _navigator.currentContext;
      if (context == null ||
          WidgetsBinding.instance.lifecycleState != AppLifecycleState.resumed) {
        return false;
      }
      final permission = _strings.permissionText(capability);
      return await showClientNotice(
            context,
            kind: NoticeKind.information,
            title: permission.name,
            timeout: remaining,
            message: [plugin, permission.description, ?preview].join('\n'),
            dismissLabel: _strings.cancel,
            confirmLabel: _strings.continueAction,
          ) ==
          true;
    };
    _tray = DesktopTray(
      beforeQuit: _finishSession,
      onOpen: _openPage,
      prepareForTray: _prepareForTray,
      suspensionCancelled: _traySuspensionCancelled,
      onRestoreAction: _restoreTrayAction,
      onHidden: _scheduleTraySuspension,
    );
    _keyboard.addListener(_updateTray);
    bridge.addListener(_bridgeChanged);
    bridge.library.addListener(_libraryChanged);
    final privacy = widget.screenPrivacy;
    final privacyRestoreFailed =
        _preferences.screenPrivacy && privacy != null && privacy.active == null;
    if (widget.startRuntime || _themes.loadFailed || privacyRestoreFailed) {
      final startup = _runtimeStartup = Completer<void>();
      WidgetsBinding.instance.addPostFrameCallback((_) async {
        final context = _navigator.currentContext;
        try {
          if (context == null || !mounted) return;
          if (privacyRestoreFailed) {
            unawaited(
              showClientError(
                context,
                _strings,
                _strings.screenPrivacyUnconfirmed,
                presentation: ErrorPresentation.dismissibleToast,
              ),
            );
          }
          if (_themes.loadFailed) {
            unawaited(
              showClientError(
                context,
                _strings,
                _strings.themeLoadFailed,
                presentation: ErrorPresentation.dismissibleToast,
              ),
            );
          }
          if (!widget.startRuntime || _suspending) return;
          if (WidgetsBinding.instance.lifecycleState ==
              AppLifecycleState.resumed) {
            _notifications.requestAtStartup();
          }
          await bridge.start();
        } finally {
          startup.complete();
        }
        if (!mounted || !context.mounted) return;
        if (bridge.library.error ?? bridge.runtime.error case final code?) {
          await showClientError(
            context,
            _strings,
            _strings.pluginLibraryError(code),
            presentation: ErrorPresentation.dismissibleToast,
          );
        }
      });
    }
    if (bridge.status == BridgeStatus.active && bridge.view != null) {
      _page = ClientPage.workspace;
      if (bridge.view!.conversation) {
        _conversationWorkspaceGeneration = bridge.widgetGeneration;
      }
    }
    _lifecycle = AppLifecycleListener(
      onStateChange: _windowLifecycleChanged,
      onExitRequested: () async {
        await _finishSession();
        await _tray.close();
        return AppExitResponse.exit;
      },
    );
    _restoreServer();
  }

  void _windowLifecycleChanged(AppLifecycleState state) {
    if (widget.startRuntime &&
        state == AppLifecycleState.resumed &&
        !_endingSession &&
        !_suspending) {
      _notifications.requestAtStartup();
    }
    _workspaceSync.stop();
    _scheduleWorkspaceSync(resuming: state == AppLifecycleState.resumed);
    if (state == AppLifecycleState.inactive) {
      for (final owner in _owners) {
        owner.cancelHttpsRequest();
      }
      return;
    }
    final hidden =
        state == AppLifecycleState.hidden ||
        state == AppLifecycleState.paused ||
        state == AppLifecycleState.detached;
    if (_windowHidden == hidden && state != AppLifecycleState.detached) return;
    setState(() => _windowHidden = hidden);
    _scheduleRegistrationPoll(resumed: !hidden);
    if (!hidden) {
      _retainingTrayInterface = false;
      _restoreServer();
      return;
    }
    // Release unused decoded frames. Live images retain their owners so the
    // restored window can redraw without reloading its active images.
    PaintingBinding.instance.imageCache.clear();
    _hideWindow(detached: state == AppLifecycleState.detached);
  }

  void _scheduleWorkspaceSync({bool resuming = false}) {
    final lifecycle = WidgetsBinding.instance.lifecycleState;
    final foreground =
        lifecycle == null || lifecycle == AppLifecycleState.resumed;
    final tray =
        !foreground &&
        (lifecycle == AppLifecycleState.inactive ||
            lifecycle == AppLifecycleState.hidden);
    bool eligible(ClientBridge owner) =>
        owner.usesAccount &&
        owner.view?.syncAction != null &&
        (foreground || (tray && owner.canSyncInTray));
    if (_endingSession || _suspending || !_owners.any(eligible)) {
      _workspaceSync.stop();
      return;
    }
    _workspaceSync.start(
      interval: Duration(seconds: tray ? 30 : 12),
      first: resuming ? const Duration(seconds: 1) : null,
      sync: (current) async {
        for (final owner in _owners.where(eligible)) {
          if (!current()) return;
          if (owner.view case final view?) await owner.syncWorkspace(view);
        }
      },
    );
  }

  void _hideWindow({bool detached = false}) {
    if (_suspending) return;
    bool awaitingSelection(ClientBridge owner) =>
        !detached && owner.selectingFile != null;
    for (final owner in _owners) {
      if (awaitingSelection(owner)) {
        unawaited(
          owner.selectingFile!.then((_) {
            if (mounted && _windowHidden && !_endingSession) _hideWindow();
          }),
        );
      } else {
        owner.cancelDevice();
      }
    }
    final check = _signInCheck;
    if (check != null && check.isActive) check.navigator?.removeRoute(check);
    final runsInTray = _tray.available;
    final keepsSession = _accountConnection.capabilities.contains(
      AccountCapability.keepSessionWhenHidden,
    );
    if (runsInTray && _retainingTrayInterface) return;
    for (final owner in _owners.where((owner) => !awaitingSelection(owner))) {
      if (!runsInTray || owner.usesAccount) unawaited(owner.stop());
    }
    if (!_accountPickerOpen &&
        !_owners.any(
          (owner) => awaitingSelection(owner) && owner.usesAccount,
        ) &&
        ((!runsInTray && !keepsSession) || _accountConnection.id == null)) {
      unawaited(_accountConnection.close());
    }
  }

  Future<Uint8List?> _pickAccountAvatar() async {
    _accountPickerOpen = true;
    try {
      return await selectAccountAvatar();
    } finally {
      _accountPickerOpen = false;
    }
  }

  Future<void> _finishSession() => _sessionFinish ??= _closeSession();

  Future<void> _closeSession() async {
    _endingSession = true;
    _navigator.currentState?.popUntil((route) => route.isFirst);
    _workspaceSync.stop();
    unawaited(_notifications.clear(ClientNotification.avatarReview));
    unawaited(_notifications.clear(ClientNotification.registration));
    for (final window in _windows.values.toList()) {
      await _workspaceWindow.close(window.view.viewId);
    }
    Future<void> closeConnections() async {
      try {
        await _accountConnection.close();
      } finally {
        await widget.bridge.close();
      }
    }

    await Future.wait([_preferences.flush(), closeConnections()]);
  }

  Future<Object> _prepareForTray() async {
    if (!_canHideInTray) return false;
    if (_needsTrayInterface) {
      _retainingTrayInterface = true;
      return 'hide';
    }
    setState(() => _suspending = true);
    _workspaceSync.stop();
    _scheduleRegistrationPoll();
    try {
      await _preferences.flush();
      if (!mounted ||
          _endingSession ||
          _needsTrayInterface ||
          bridge.pendingConsent != null ||
          !await bridge.runtime.parkForTray()) {
        _traySuspensionCancelled();
        return false;
      }
      final strings = _strings;
      final account = _accountConnection.authenticatedAccount;
      return {
        'announcement': [
          strings.serverAnnouncement,
          strings.announcementNotificationPrompt,
        ],
        if (account != null) 'account': [account.$1, account.$2],
      };
    } on Exception {
      _traySuspensionCancelled();
      return false;
    }
  }

  bool get _canHideInTray =>
      mounted &&
      !_endingSession &&
      !_suspending &&
      bridge.pendingConsent == null &&
      !_accountOpen &&
      !_accountPickerOpen &&
      _openingWindows.isEmpty;

  bool get _needsTrayInterface =>
      _windows.isNotEmpty ||
      _owners.any(
        (owner) => owner.status == BridgeStatus.active || owner.busy,
      ) ||
      bridge.library.busy ||
      _accountConnection.busy ||
      _themes.busy ||
      _updates.busy;

  void _scheduleTraySuspension() {
    if (!_retainingTrayInterface ||
        _trayIdleScheduled ||
        !_canHideInTray ||
        _needsTrayInterface) {
      return;
    }
    _trayIdleScheduled = true;
    scheduleMicrotask(() async {
      try {
        if (_retainingTrayInterface && _canHideInTray && !_needsTrayInterface) {
          await _tray.suspendHidden();
        }
      } finally {
        _trayIdleScheduled = false;
      }
    });
  }

  void _traySuspensionCancelled() {
    if (!mounted) return;
    _retainingTrayInterface = false;
    if (!_suspending) return;
    setState(() => _suspending = false);
    _scheduleRegistrationPoll();
    if (!_endingSession &&
        widget.startRuntime &&
        bridge.runtime.status == RuntimeStatus.disconnected) {
      unawaited(bridge.start());
    }
  }

  @override
  void dispose() {
    _registrationPoll?.cancel();
    _workspaceSync.stop();
    if (_avatarActivity != null) {
      unawaited(_notifications.clear(ClientNotification.avatarReview));
    }
    if (_registrationActivity != null) {
      unawaited(_notifications.clear(ClientNotification.registration));
    }
    _themes.removeListener(_themeChanged);
    if (widget.themes == null) _themes.dispose();
    _preferences.removeListener(_preferencesChanged);
    if (widget.preferences == null) _preferences.dispose();
    for (final window in _windows.values) {
      unawaited(_workspaceWindow.close(window.view.viewId));
    }
    _workspaceWindow.dispose();
    _updates.removeListener(_preferencesChanged);
    _updates.dispose();
    _keyboard.removeListener(_updateTray);
    _keyboard.dispose();
    _lifecycle.dispose();
    _accountConnection.removeListener(_accountChanged);
    bridge.account = null;
    unawaited(_accountConnection.close());
    _accountConnection.dispose();
    for (final owner in _owners) {
      owner.removeListener(_bridgeChanged);
    }
    bridge.library.removeListener(_libraryChanged);
    unawaited(_tray.close());
    for (final sibling in _siblings) {
      sibling.dispose();
    }
    widget.bridge.dispose();
    super.dispose();
  }

  void _themeChanged() {
    _scheduleTraySuspension();
    if (_appearance == _themes.active) return;
    setState(_loadTheme);
  }

  double? _draggedSidebarWidth;
  bool _sidebarWidthSaving = false;

  void _preferencesChanged() {
    _scheduleTraySuspension();
    setState(() {});
  }

  Future<void> _savePreference(
    BuildContext context,
    Future<void> Function() save,
  ) async {
    try {
      await save();
    } catch (error) {
      if (context.mounted) {
        await showClientError(
          context,
          _strings,
          _strings.preferenceSaveFailed,
          presentation: ErrorPresentation.dismissibleToast,
        );
      }
    }
  }

  Future<void> _addPlugin(BuildContext context, ClientStrings s) async {
    if (bridge.library.localInspector == null &&
        bridge.runtime.executable != null &&
        bridge.runtime.status != RuntimeStatus.ready) {
      await bridge.start();
    }
    if (!context.mounted) return;
    final inspector = bridge.library.localInspector;
    if (!bridge.library.available && inspector == null) {
      await showClientError(
        context,
        s,
        s.pluginLibraryError(
          bridge.runtime.error ?? 'plugin_library_unavailable',
        ),
        title: s.addPlugin,
      );
      return;
    }
    await showDialog<void>(
      context: context,
      barrierDismissible: false,
      builder: (_) => AddPluginDialog(
        library: bridge.library,
        strings: s,
        inspector: inspector,
      ),
    );
  }

  InstalledPlugin? get _activeServerPlugin =>
      _workspaceEntry != null && _workspaceEntry!.name != bridge.plugin
      ? null
      : bridge.library.items
            .where(
              (plugin) =>
                  plugin.name == bridge.plugin && plugin.serverConnection,
            )
            .firstOrNull;

  Future<void> _openSignedInWorkspace(InstalledPlugin? plugin) async {
    if (mounted &&
        !_endingSession &&
        plugin != null &&
        _accountConnection.hasWorkspaceSession &&
        bridge.plugin == plugin.name &&
        bridge.view != null &&
        !bridge.isActive(plugin)) {
      await _openInstalledPlugin(plugin);
    }
  }

  Future<void> _account(
    BuildContext context,
    ClientStrings s, {
    bool switching = false,
    InstalledPlugin? workspace,
  }) async {
    if (_accountOpen || _endingSession) return;
    _accountOpen = true;
    final accountSession = _accountConnection.session;
    final selected =
        workspace ??
        (_page == ClientPage.workspace ? _activeServerPlugin : null);
    _navigator.currentState?.popUntil((route) => route.isFirst);
    try {
      if (_accountConnection.id case final id? when !switching) {
        final confirmed = await showDialog<bool>(
          context: context,
          builder: (dialog) => AlertDialog(
            title: Text(s.signOut),
            content: SelectableText(id),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(dialog),
                child: Text(s.cancel),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(dialog, true),
                child: Text(s.signOut),
              ),
            ],
          ),
        );
        if (confirmed == true &&
            _accountConnection.id == id &&
            _accountConnection.session == accountSession) {
          try {
            await _accountConnection.signOut();
          } catch (_) {
            if (context.mounted) {
              await showClientError(
                context,
                s,
                s.accountSignOutUnconfirmed,
                title: s.signOut,
              );
            }
          }
        }
        return;
      }
      if (_accountConnection.supported) {
        await _serverRestore;
        if (!context.mounted || _endingSession) {
          return;
        }
        if (switching) {
          if (_accountConnection.session != accountSession) return;
          await _switchAccount(context, s);
          return;
        }
        if (_accountConnection.id != null) return;
        if (!_accountConnection.hasAccountProfile) {
          _selectPage(ClientPage.settings);
          if (await showAccountProfileImport(context, _accountConnection, s) !=
              true) {
            return;
          }
        }
        if (!context.mounted || !_accountConnection.hasAccountProfile) return;
        if (_accountConnection.canSignIn) {
          if (context.mounted) {
            await _signIn(context, s, workspace: selected);
          }
          return;
        }
      }
      if (!context.mounted) return;
      await showClientError(context, s, s.signInUnavailable, title: s.signIn);
    } finally {
      _accountOpen = false;
      if (mounted) _scheduleRegistrationPoll();
    }
  }

  Future<void> _switchAccount(BuildContext context, ClientStrings s) async {
    final connection = _accountConnection;
    final session = connection.session;
    if (session == null) return;
    late final List<RecentLogin> logins;
    try {
      logins = await connection.recentLogins();
    } on Object {
      if (context.mounted) {
        await showClientError(
          context,
          s,
          s.recentAccountsUnavailable,
          title: s.switchAccount,
        );
      }
      return;
    }
    if (!context.mounted || _endingSession || connection.session != session) {
      return;
    }
    final choice = await showAccountSwitcher(context, connection, s, logins);
    if (choice == null ||
        !context.mounted ||
        _endingSession ||
        connection.session != session ||
        !connection.canCheck ||
        bridge.busy) {
      return;
    }
    try {
      final target = choice.importProfile
          ? await showAccountSwitchProfile(context, connection, s)
          : await connection.prepareSwitch(login: choice.login);
      if (target != null && context.mounted && connection.session == session) {
        await _signIn(context, s, switchTarget: target);
      }
    } on Object {
      if (context.mounted) {
        await showClientError(
          context,
          s,
          s.serverImportFailed,
          title: s.serverImport,
        );
      }
    }
  }

  Future<bool> _checkSignInServer(
    BuildContext context,
    ClientStrings s, {
    AccountSwitchTarget? switchTarget,
  }) async {
    final connection = _accountConnection;
    if (switchTarget == null ? !connection.canConnect : !connection.canCheck) {
      await showClientError(
        context,
        s,
        connection.serverAvailable ? s.working : s.serverRuntimeUnavailable,
        presentation: ErrorPresentation.timedToast,
      );
      return false;
    }

    final navigator = Navigator.of(context, rootNavigator: true);
    final route = DialogRoute<bool>(
      context: context,
      barrierDismissible: false,
      builder: (dialog) => AlertDialog(
        title: Text(s.serverStatusLabel(ServerStatus.checking)),
        content: const LinearProgressIndicator(),
        actions: [
          TextButton(
            onPressed: () => Navigator.pop(dialog),
            child: Text(s.cancel),
          ),
        ],
      ),
    );
    _signInCheck = route;
    final dismissed = navigator.push(route);
    Future<void> check() async {
      var verified = false;
      try {
        verified = await (switchTarget == null
            ? connection.recheckConnection()
            : connection.checkSwitchTarget(switchTarget));
      } on Object {
        // Connection failures use the same message as the server settings.
      }
      if (route.isActive) {
        navigator.removeRoute(route, route.isCurrent ? verified : null);
      }
    }

    unawaited(check());
    final verified = await dismissed;
    _signInCheck = null;
    if (verified == null || !context.mounted || _endingSession) return false;
    if (!verified) {
      final openSettings = await showClientNotice(
        context,
        kind: NoticeKind.error,
        title: s.serverStatusLabel(ServerStatus.checkFailed),
        message: s.serverCheckFailed,
        dismissLabel: s.close,
        confirmLabel: s.settings,
      );
      if (openSettings == true && mounted && !_endingSession) {
        _selectPage(ClientPage.settings);
      }
    }
    return verified;
  }

  Future<void> _changePassword(BuildContext context, ClientStrings s) async {
    String message;
    var changed = false;
    try {
      if (!await _accountConnection.changePassword(s.changePasswordLabels)) {
        return;
      }
      changed = true;
      message = s.accountPasswordChanged;
    } on PlatformException catch (error) {
      message = switch (error.code) {
        'account_password_rejected' => s.accountPasswordRejected,
        'account_storage_failed' => s.accountSessionStorageUnavailable,
        'account_password_change_unknown' => s.accountPasswordChangeUnknown,
        _ => s.accountPasswordChangeFailed,
      };
    }
    if (!context.mounted) return;
    await showClientNotice(
      context,
      kind: changed ? NoticeKind.information : NoticeKind.error,
      title: s.accountChangePassword,
      message: message,
      dismissLabel: s.close,
    );
  }

  Future<int?> _signIn(
    BuildContext context,
    ClientStrings s, {
    InstalledPlugin? workspace,
    AccountSwitchTarget? switchTarget,
  }) async {
    final previous = _accountConnection.session;
    if (!context.mounted ||
        _endingSession ||
        (previous != null) != (switchTarget != null)) {
      return null;
    }
    final source = _page;
    final verified = await _checkSignInServer(
      context,
      s,
      switchTarget: switchTarget,
    );
    if (!verified ||
        !context.mounted ||
        _endingSession ||
        _accountConnection.session != previous) {
      return null;
    }
    try {
      if (!await _accountConnection.signIn(
        s.signInLabels,
        switchTarget: switchTarget,
        emailLabels: s.accountEmailLabels,
        darkAppearance: Theme.of(context).brightness == Brightness.dark,
      )) {
        return null;
      }
      final owner = _accountConnection.session;
      if (owner == null) return null;
      await _refreshAccountProfile();
      if (context.mounted && _accountConnection.session == owner) {
        _reportAccountStorageIssue(context, s);
        if (_page == source) await _openSignedInWorkspace(workspace);
      }
      return owner;
    } on Object {
      if (context.mounted) {
        await showClientError(
          context,
          s,
          s.accountSignInFailed,
          title: s.signIn,
        );
      }
      return null;
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = _strings;
    final privacy = widget.screenPrivacy;
    _updateTray();
    return ThemeAssets(
      store: _themes.assets,
      child: MaterialApp(
        navigatorKey: _navigator,
        builder: (context, child) => ServerAnnouncements(
          connection: _accountConnection,
          navigator: _navigator,
          strings: s,
          notifications: _notifications,
          onPendingChanged: (pending) {
            if (_announcementPending != pending && mounted) {
              setState(() => _announcementPending = pending);
            }
          },
          canRead: () =>
              !_suspending &&
              !_accountOpen &&
              !bridge.busy &&
              bridge.pendingConsent == null,
          child: AbsorbPointer(
            absorbing: _suspending,
            child: TickerMode(enabled: !_windowHidden, child: child!),
          ),
        ),
        title: 'Ekdys',
        debugShowCheckedModeBanner: false,
        locale: s.selectedLanguage.locale,
        supportedLocales: [
          for (final language in clientLanguages) language.locale,
        ],
        localizationsDelegates: GlobalMaterialLocalizations.delegates,
        theme: _lightTheme,
        darkTheme: _darkTheme,
        themeMode: _preferences.themeMode,
        home: Builder(
          builder: (context) => ListenableBuilder(
            listenable: Listenable.merge([..._owners, bridge.library]),
            builder: (context, _) => LayoutBuilder(
              builder: (context, bounds) {
                final wide = bounds.maxWidth >= 760;
                final short = bounds.maxHeight < 480;
                final navigationAppearance = _appearance.navigation;
                final defaultWidth = bounds.maxWidth < 1040 || short
                    ? navigationAppearance.compactSidebarWidth
                    : navigationAppearance.sidebarWidth;
                final sidebarWidth =
                    _draggedSidebarWidth ??
                    _preferences.sidebarWidth ??
                    defaultWidth;
                final compactNavigation =
                    sidebarWidth < NavigationAppearance.sidebarTitleWidth;
                final colors = Theme.of(context).colorScheme;
                final pending =
                    (_accountConnection.management?.pendingRegistrationCount ??
                    0);
                final pendingBadge = pending > 0
                    ? NavigationBadge(count: pending)
                    : null;
                final accountPending = _accountConnection.administrator
                    ? (_accountConnection.management?.pendingCount ?? 0)
                    : _announcementPending && _accountConnection.session != null
                    ? 1
                    : 0;
                final builtInEntries = [
                  NavigationItem(
                    id: 'plugins',
                    icon: _themes.active.icon('plugins'),
                    label: s.plugins,
                    selected: _page == ClientPage.plugins,
                    onPressed: () => _selectPage(ClientPage.plugins),
                  ),
                  NavigationItem(
                    id: 'settings',
                    icon: _themes.active.icon('settings'),
                    label: s.settings,
                    selected: _page == ClientPage.settings,
                    badge: NavigationBadge.combine([
                      pendingBadge,
                      if (_updates.hasUpdate)
                        const NavigationBadge(updateAvailable: true),
                    ]),
                    onPressed: () => _selectPage(ClientPage.settings),
                  ),
                ];
                final registered = {
                  if (bridge.library.available)
                    for (final entry in bridge.library.items)
                      if (entry.navigationLabel != null &&
                          !_preferences.hidesNavigation(entry.name))
                        entry.name: entry,
                };
                final folders = _preferences.folders;
                NavigationBadge? pluginBadge(InstalledPlugin entry) {
                  if (_preferences.hidesBadge(entry.name)) return null;
                  final owner = _ownerFor(entry);
                  final active = owner.isActive(entry);
                  final mismatch =
                      active &&
                      owner.pluginConnectionIssue ==
                          PluginConnectionIssue.packageNotSelected;
                  final update = bridge.library.hasUpdate(entry);
                  return NavigationBadge.combine([
                    if (active) owner.view?.badge,
                    if (mismatch || update)
                      NavigationBadge(
                        packageMismatch: mismatch,
                        updateAvailable: update,
                      ),
                  ], order: entry.badgeOrder);
                }

                final pluginEntries = [
                  for (final entry in registered.values)
                    if (!_windows.containsKey(entry.name))
                      NavigationItem(
                        id: entry.name,
                        logo: bridge.library.logo(entry),
                        label: entry.localizedLabel(
                          s.selectedLanguage.locale.languageCode,
                        )!,
                        selected:
                            _page == ClientPage.workspace &&
                            (_workspaceEntry?.name ?? bridge.plugin) ==
                                entry.name,
                        badge: pluginBadge(entry),
                        onPressed: () => _showEntry(entry),
                      ),
                ];
                List<PopupMenuEntry<VoidCallback>> shortcutActions(
                  BuildContext menuContext,
                  String id,
                ) {
                  final plugin = registered[id];
                  if (plugin == null) return const [];
                  final owner = _ownerFor(plugin);
                  final generation = owner.widgetGeneration;
                  final active = owner.isActive(plugin);
                  final view = active ? owner.view : null;
                  final enabled = owner.canManage(plugin);
                  final labels = view
                      ?.localizations[s.selectedLanguage.locale.languageCode]
                      ?.labels;
                  bool isCurrent() =>
                      menuContext.mounted &&
                      identical(_ownerFor(plugin), owner) &&
                      owner.widgetGeneration == generation &&
                      owner.canManage(plugin) &&
                      owner.isActive(plugin) == active;
                  return [
                    if (active || plugin.canEnable)
                      clientMenuItem<VoidCallback>(
                        menuContext,
                        () async {
                          if (!isCurrent()) return;
                          if (active) {
                            await owner.stop();
                            if (menuContext.mounted && owner.error != null) {
                              await _showPluginError(menuContext, owner.error!);
                            }
                          } else {
                            await _openInstalledPlugin(plugin);
                          }
                        },
                        active
                            ? Icons.pause_circle_outline
                            : Icons.play_circle_outline,
                        active ? s.disablePlugin : s.enablePlugin,
                        key: 'navigation-toggle-$id',
                        enabled: enabled,
                        height: 40,
                      ),
                    if (view != null && view.dialog == null)
                      for (final action in view.shortcutActions)
                        clientMenuItem<VoidCallback>(
                          menuContext,
                          () async {
                            if (!isCurrent() || !identical(owner.view, view)) {
                              return;
                            }
                            final label =
                                labels?['action.${action.id}'] ?? action.label;
                            if (action.destructive &&
                                await showClientNotice(
                                      menuContext,
                                      kind: NoticeKind.warning,
                                      title: label,
                                      message: plugin.localizedLabel(
                                        s.selectedLanguage.locale.languageCode,
                                      )!,
                                      dismissLabel: s.cancel,
                                      confirmLabel: label,
                                    ) !=
                                    true) {
                              return;
                            }
                            if (isCurrent() && identical(owner.view, view)) {
                              _showEntry(plugin);
                              await owner.dispatch(action, observedView: view);
                            }
                          },
                          action.icon?.glyph ?? Icons.bolt_outlined,
                          labels?['action.${action.id}'] ?? action.label,
                          key: 'navigation-plugin-action-${action.id}',
                          enabled: enabled,
                          destructive: action.destructive,
                          height: 40,
                        ),
                  ];
                }

                final presented = _workspaceEntry;
                final showActive =
                    presented == null || bridge.isActive(presented);
                final observedView = showActive ? bridge.view : null;
                void saveOrder(String group, List<String> order) => unawaited(
                  _savePreference(
                    context,
                    () => _preferences.saveOrder(group, order),
                  ),
                );
                void toggleNavigation() => unawaited(
                  _savePreference(
                    context,
                    () => _preferences.saveSidebarWidth(
                      compactNavigation
                          ? navigationAppearance.sidebarWidth
                          : navigationAppearance.compactSidebarWidth,
                    ),
                  ),
                );
                final onToggleNavigation =
                    wide && !_preferences.busy && _draggedSidebarWidth == null
                    ? toggleNavigation
                    : null;
                final detached = _inWindow(bridge);
                Widget workspace(ClientBridge owner, {InstalledPlugin? entry}) {
                  if (entry != null && !owner.isActive(entry)) {
                    return DisabledPluginWorkspace(
                      key: ValueKey('workspace-disabled-${entry.name}'),
                      id: entry.name,
                      title:
                          entry.localizedLabel(
                            s.selectedLanguage.locale.languageCode,
                          ) ??
                          entry.name,
                      logo: owner.library.logo(entry),
                      strings: s,
                      onOpenManagement: entry.canEnable
                          ? () => _openPluginManagement(owner, entry)
                          : null,
                    );
                  }
                  final serverPlugin = owner.library.items
                      .where(
                        (p) => p.name == owner.plugin && p.serverConnection,
                      )
                      .firstOrNull;
                  final serverWorkspace = serverPlugin != null;
                  final accountGrant = serverPlugin == null
                      ? null
                      : owner.currentAccountGrants(serverPlugin);
                  final reviewAccount =
                      accountGrant != null &&
                      !accountGrant.contains('client.account.invoke');
                  final signedIn = _accountConnection.id != null;
                  return PluginWorkspace(
                    key: _workspaceKeys.putIfAbsent(owner, GlobalKey.new),
                    bridge: owner,
                    strings: s,
                    serverWorkspace: serverWorkspace,
                    conversationListWidth: _preferences.conversationListWidth,
                    onResizeConversationList: (width) => _savePreference(
                      context,
                      () => _preferences.saveConversationListWidth(width),
                    ),
                    editorExpansion: _preferences.conversationEditorExpansion,
                    onResizeEditor: (expansion) => _savePreference(
                      context,
                      () => _preferences.saveConversationEditorExpansion(
                        expansion,
                      ),
                    ),
                    setupLabel: !signedIn
                        ? s.signIn
                        : !owner.pluginConnected && serverPlugin != null
                        ? (reviewAccount
                              ? s.pluginAuthorizeAccount
                              : s.pluginReconnect)
                        : null,
                    emptyDetail:
                        signedIn &&
                            !owner.pluginConnected &&
                            owner.pluginConnectionIssue == null &&
                            serverPlugin != null
                        ? (reviewAccount
                              ? s.pluginAccountNeedsPermission
                              : s.pluginAccountUnavailable)
                        : null,
                    onSetup: _accountConnection.busy || owner.busy
                        ? null
                        : () {
                            if (!signedIn) {
                              _account(context, s, workspace: serverPlugin);
                            } else if (serverPlugin != null) {
                              _openInstalledPlugin(
                                serverPlugin,
                                review: reviewAccount,
                                reconnect: true,
                              );
                            }
                          },
                  );
                }

                Widget statusBar(
                  ClientBridge owner, {
                  required bool focused,
                  bool showConnection = false,
                }) {
                  final statusGroup = 'status:${owner.plugin}';
                  final view = focused && owner.status == BridgeStatus.active
                      ? owner.view
                      : null;
                  return ClientStatusBar(
                    strings: s,
                    busy: owner.busy,
                    view: _preferences.hidesPluginStatus(owner.plugin)
                        ? null
                        : view,
                    showConnection: showConnection,
                    connected: view != null && owner.pluginConnected,
                    traffic: view == null ? null : owner.pluginTraffic,
                    connectionOrigin: view == null
                        ? null
                        : _accountConnection.origin,
                    screenPrivacy: showConnection && privacy?.active == true,
                    onConnectionSettings:
                        showConnection &&
                            view != null &&
                            owner.library.items.any(
                              (p) =>
                                  p.name == owner.plugin && p.serverConnection,
                            )
                        ? () {
                            if (identical(owner.view, view) &&
                                !_inWindow(bridge) &&
                                _page == ClientPage.workspace) {
                              _selectPage(ClientPage.settings);
                              WidgetsBinding.instance.addPostFrameCallback((_) {
                                final settings =
                                    _serverSettingsKey.currentContext;
                                if (settings != null &&
                                    _page == ClientPage.settings) {
                                  unawaited(Scrollable.ensureVisible(settings));
                                }
                              });
                            }
                          }
                        : null,
                    pluginOrder: _preferences.order(statusGroup),
                    onPluginOrderChanged: _preferences.busy || view == null
                        ? null
                        : (order) {
                            if (identical(owner.view, view)) {
                              saveOrder(statusGroup, order);
                            }
                          },
                    onAction: (action) =>
                        owner.dispatch(action, observedView: view),
                  );
                }

                void saveFolder(
                  NavigationFolder? previous,
                  NavigationFolder? replacement,
                ) {
                  unawaited(
                    _savePreference(context, () {
                      if (!bridge.library.available || bridge.library.busy) {
                        throw StateError('navigation_library_unavailable');
                      }
                      return _preferences.editFolder(
                        previous,
                        replacement,
                        registered: {
                          for (final plugin in bridge.library.items)
                            if (plugin.navigationLabel != null) plugin.name,
                        },
                      );
                    }),
                  );
                }

                Widget navigation({
                  bool horizontal = false,
                }) => ClientNavigation(
                  key: _navigation,
                  strings: s,
                  horizontal: horizontal,
                  builtInEntries: builtInEntries,
                  pluginEntries: pluginEntries,
                  pluginActions: shortcutActions,
                  compact: horizontal || compactNavigation,
                  onAccountAction: () => _account(context, s),
                  onUserDetails: () {
                    if (_accountConnection.id != null) {
                      _selectPage(ClientPage.account);
                    }
                  },
                  avatar: _accountConnection.avatar,
                  accountAction: _accountAction,
                  accountBadge: accountPending > 0
                      ? NavigationBadge(count: accountPending)
                      : null,
                  builtInOrder: _preferences.order('nav-built-in'),
                  pluginOrder: _preferences.order('nav-plugins'),
                  folders: folders,
                  registeredPluginIds: folders.isEmpty
                      ? null
                      : bridge.library.items
                            .where((entry) => entry.navigationLabel != null)
                            .map((entry) => entry.name),
                  onEditFolder: _preferences.busy ? null : saveFolder,
                  isPinned: _preferences.hasPinnedEntries
                      ? _preferences.isPinned
                      : null,
                  onPin: _preferences.busy
                      ? null
                      : (id, pinned) => unawaited(
                          _savePreference(
                            context,
                            () => _preferences.pinNavigation(id, pinned),
                          ),
                        ),
                  onDetach: !_canDetach || bridge.busy
                      ? null
                      : (item) {
                          final installed = registered[item.id];
                          if (installed != null) {
                            unawaited(_detachWorkspace(installed, item.label));
                          }
                        },
                  sidebarWidth: sidebarWidth,
                  sidebarDragging: _draggedSidebarWidth != null,
                  onResizeSidebar: horizontal
                      ? null
                      : (width) {
                          if (_preferences.busy || _sidebarWidthSaving) return;
                          setState(
                            () => _draggedSidebarWidth = width.clamp(
                              NavigationAppearance.minSidebarWidth,
                              NavigationAppearance.maxSidebarWidth,
                            ),
                          );
                        },
                  onResizeEnd: (commit) async {
                    if (_sidebarWidthSaving || _draggedSidebarWidth == null) {
                      return;
                    }
                    _sidebarWidthSaving = true;
                    try {
                      if (commit) {
                        final width = _draggedSidebarWidth!;
                        await _savePreference(
                          context,
                          () => _preferences.saveSidebarWidth(width),
                        );
                      }
                    } finally {
                      _sidebarWidthSaving = false;
                      if (mounted) setState(() => _draggedSidebarWidth = null);
                    }
                  },
                  onOrderChanged: _preferences.busy
                      ? null
                      : (group, order) => saveOrder(
                          group == NavigationGroup.plugin
                              ? 'nav-plugins'
                              : 'nav-built-in',
                          order,
                        ),
                );
                Widget pluginManager() {
                  final target = _pluginToEnable;
                  final panel = PluginManagerPanel(
                    key: target?.key,
                    bridge: bridge,
                    strings: s,
                    pluginToEnable: target == null
                        ? null
                        : (target.id, target.digest),
                    ownerFor: _ownerFor,
                    activateOwner: _chooseOwner,
                    onEnable: (plugin, review) =>
                        _openInstalledPlugin(plugin, review: review),
                    onOpenInstalled: _showEntry,
                    onAdd: () => _addPlugin(context, s),
                    navigationHidden: _preferences.hidesNavigation,
                    onNavigationHidden: _preferences.busy
                        ? null
                        : (plugin, hidden) => _savePreference(
                            context,
                            () => _preferences.hideNavigation(plugin, hidden),
                          ),
                    statusHidden: wide ? _preferences.hidesPluginStatus : null,
                    onStatusHidden: _preferences.busy
                        ? null
                        : (plugin, hidden) => _savePreference(
                            context,
                            () => _preferences.hidePluginStatus(plugin, hidden),
                          ),
                    badgeHidden: _preferences.hidesBadge,
                    onBadgeHidden: _preferences.busy
                        ? null
                        : (plugin, hidden) => _savePreference(
                            context,
                            () => _preferences.hideBadge(plugin, hidden),
                          ),
                    onShowWorkspace: _focusWorkspace,
                  );
                  return PluginDropTarget(
                    library: bridge.library,
                    strings: s,
                    child: panel,
                  );
                }

                final main = ClientShortcuts(
                  keymap: _preferences.keymap,
                  commands: {
                    ClientCommand.plugins: () => _openPage('plugins'),
                    ClientCommand.settings: () => _openPage('settings'),
                    ClientCommand.account: () => _openPage('account'),
                    if (bridge.status == BridgeStatus.active &&
                        bridge.view != null)
                      ClientCommand.workspace: () => _openPage('plugin'),
                    ClientCommand.toggleNavigation: ?onToggleNavigation,
                  },
                  child: Scaffold(
                    body: SafeArea(
                      child: Row(
                        children: [
                          if (wide) navigation(),
                          Expanded(
                            child: Column(
                              children: [
                                if (_page != ClientPage.workspace ||
                                    !showActive ||
                                    detached ||
                                    (observedView?.conversation != true &&
                                        _conversationWorkspaceGeneration !=
                                            bridge.widgetGeneration))
                                  PageHeader(
                                    page: _page,
                                    strings: s,
                                    onOpen: _selectPage,
                                    padding: EdgeInsets.symmetric(
                                      horizontal: wide ? 32 : 20,
                                      vertical: wide ? 12 : (short ? 4 : 8),
                                    ),
                                    title: _page == ClientPage.workspace
                                        ? (presented ??
                                                  registered[bridge.plugin])
                                              ?.localizedLabel(
                                                s
                                                    .selectedLanguage
                                                    .locale
                                                    .languageCode,
                                              )
                                        : null,
                                  ),
                                Expanded(
                                  child: Stack(
                                    fit: StackFit.expand,
                                    children: [
                                      if (_themes.active.images['background']
                                          case final path?)
                                        IgnorePointer(
                                          child: ThemeImage(
                                            path: path,
                                            background: true,
                                          ),
                                        ),
                                      PageEntrance(
                                        page: _page,
                                        motion: _appearance.pageMotion,
                                        child: switch (_page) {
                                          ClientPage.plugins => pluginManager(),
                                          ClientPage.account =>
                                            switch (_accountConnection.id) {
                                              final String id => AccountPanel(
                                                key: ValueKey(
                                                  _accountConnection.session,
                                                ),
                                                connection: _accountConnection,
                                                owner: id,
                                                strings: s,
                                                selectAvatar:
                                                    _pickAccountAvatar,
                                                onSignOut: () =>
                                                    _account(context, s),
                                                onSwitchAccount:
                                                    _accountConnection
                                                            .supported &&
                                                        _accountConnection
                                                                .session !=
                                                            null
                                                    ? () => _account(
                                                        context,
                                                        s,
                                                        switching: true,
                                                      )
                                                    : null,
                                                onChangePassword: () =>
                                                    _changePassword(context, s),
                                                announcementPending:
                                                    _announcementPending,
                                                onAnnouncements: () {
                                                  if (_accountConnection
                                                          .session !=
                                                      null) {
                                                    _selectPage(
                                                      ClientPage
                                                          .accountAnnouncements,
                                                    );
                                                  }
                                                },
                                                onServerManagement: () {
                                                  if (_accountConnection
                                                      .administrator) {
                                                    _selectPage(
                                                      ClientPage
                                                          .serverManagement,
                                                    );
                                                  }
                                                },
                                              ),
                                              null => Center(
                                                child: FilledButton(
                                                  onPressed: () =>
                                                      _account(context, s),
                                                  child: Text(s.signIn),
                                                ),
                                              ),
                                            },
                                          ClientPage.accountAnnouncements =>
                                            AccountAnnouncementsPanel(
                                              key: ValueKey(
                                                _accountConnection.session,
                                              ),
                                              connection: _accountConnection,
                                              strings: s,
                                            ),
                                          ClientPage.serverManagement ||
                                          ClientPage.serverLogs ||
                                          ClientPage.serverUsers ||
                                          ClientPage.serverRegistration ||
                                          ClientPage.registrationMailTemplate ||
                                          ClientPage.registrationApplications ||
                                          ClientPage.serverPlugins ||
                                          ClientPage.serverPluginSettings ||
                                          ClientPage.serverPluginDetails ||
                                          ClientPage.serverPluginInstallation ||
                                          ClientPage.serverMaintenance ||
                                          ClientPage.serverAnnouncements =>
                                            ServerManagementPanel(
                                              key: ValueKey((
                                                _accountConnection.session,
                                                _page.panelPage,
                                              )),
                                              connection: _accountConnection,
                                              strings: s,
                                              page: _page,
                                              onOpen: _selectPage,
                                              pluginLabel: (id) => bridge
                                                  .library
                                                  .items
                                                  .where(
                                                    (item) => item.name == id,
                                                  )
                                                  .firstOrNull
                                                  ?.localizedLabel(
                                                    s
                                                        .selectedLanguage
                                                        .locale
                                                        .languageCode,
                                                  ),
                                            ),
                                          ClientPage.workspace =>
                                            presented != null || !detached
                                                ? workspace(
                                                    bridge,
                                                    entry: presented,
                                                  )
                                                : const SizedBox.shrink(),
                                          ClientPage.settings => SettingsPanel(
                                            strings: s,
                                            preferences: _preferences,
                                            theme: _preferences.themeMode,
                                            themes: _themes,
                                            buildInfo: _buildInfo,
                                            updates: _updates,
                                            keyboard: _keyboard,
                                            account: _accountConnection,
                                            serverKey: _serverSettingsKey,
                                            onAccountUpgrade:
                                                switch (_accountUpgrade) {
                                                  final upgrade?
                                                      when upgrade
                                                          .canContinue =>
                                                    () =>
                                                        _continueAccountUpgrade(
                                                          upgrade,
                                                        ),
                                                  _ => null,
                                                },
                                            onRegistrationApplications:
                                                _accountConnection.administrator
                                                ? () => _selectPage(
                                                    ClientPage
                                                        .registrationApplications,
                                                  )
                                                : null,
                                            screenPrivacy: privacy == null
                                                ? null
                                                : (
                                                    coverage: privacy.coverage,
                                                    active: privacy.active,
                                                  ),
                                            onScreenPrivacy:
                                                privacy == null ||
                                                    _preferences.busy
                                                ? null
                                                : (value) => _savePreference(
                                                    context,
                                                    () => _preferences
                                                        .setScreenPrivacy(
                                                          value,
                                                          privacy.apply,
                                                        ),
                                                  ),
                                            onTheme: _preferences.busy
                                                ? null
                                                : (value) => _savePreference(
                                                    context,
                                                    () => _preferences
                                                        .selectThemeMode(value),
                                                  ),
                                            onLanguage: _preferences.busy
                                                ? null
                                                : (value) => _savePreference(
                                                    context,
                                                    () => _preferences
                                                        .selectLanguage(value),
                                                  ),
                                          ),
                                        },
                                      ),
                                    ],
                                  ),
                                ),
                              ],
                            ),
                          ),
                        ],
                      ),
                    ),
                    bottomNavigationBar: wide
                        ? statusBar(
                            bridge,
                            showConnection: true,
                            focused:
                                showActive &&
                                !detached &&
                                _page == ClientPage.workspace,
                          )
                        : navigation(horizontal: true),
                  ),
                );
                return ViewAnchor(
                  view: _windows.isEmpty
                      ? null
                      : ViewCollection(
                          views: [
                            for (final entry in _windows.entries)
                              View(
                                key: ValueKey(entry.value.view.viewId),
                                view: entry.value.view,
                                child: MaterialApp(
                                  debugShowCheckedModeBanner: false,
                                  theme: Theme.of(context),
                                  locale: s.selectedLanguage.locale,
                                  supportedLocales: [
                                    for (final language in clientLanguages)
                                      language.locale,
                                  ],
                                  localizationsDelegates:
                                      GlobalMaterialLocalizations.delegates,
                                  home: Scaffold(
                                    backgroundColor: colors.surface,
                                    body: SafeArea(
                                      child: workspace(
                                        entry.value.owner,
                                        entry: bridge.library.items
                                            .where((p) => p.name == entry.key)
                                            .firstOrNull,
                                      ),
                                    ),
                                    bottomNavigationBar:
                                        !_preferences.hidesPluginStatus(
                                              entry.key,
                                            ) &&
                                            entry.value.owner.status ==
                                                BridgeStatus.active &&
                                            entry.value.owner.plugin ==
                                                entry.key &&
                                            entry.value.owner.view?.statusItems
                                                    .any(
                                                      (item) => item.visible,
                                                    ) ==
                                                true
                                        ? statusBar(
                                            entry.value.owner,
                                            focused: true,
                                          )
                                        : null,
                                  ),
                                ),
                              ),
                          ],
                        ),
                  child: NavigationFolderDropArea(
                    onRemove: _preferences.busy
                        ? null
                        : (folder, member) =>
                              saveFolder(folder, folder.without(member)),
                    child: PopScope<void>(
                      canPop: _page.parent == null,
                      onPopInvokedWithResult: (didPop, _) {
                        if (_page.parent case final parent? when !didPop) {
                          _selectPage(parent);
                        }
                      },
                      child: main,
                    ),
                  ),
                );
              },
            ),
          ),
        ),
      ),
    );
  }
}
