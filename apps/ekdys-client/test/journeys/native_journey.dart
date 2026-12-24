// Native-only synthetic journey. This entrypoint is excluded from the product.
import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data' show BytesBuilder;
import 'dart:ui' as ui;

import 'package:archive/archive.dart';
import 'package:crypto/crypto.dart';
import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/navigation/navigation_badge.dart';
import 'package:ekdys_client/navigation/navigation_folder.dart';
import 'package:ekdys_client/platform/account_platform.dart';
import 'package:ekdys_client/platform/cli_launcher.dart';
import 'package:ekdys_client/platform/screen_privacy.dart';
import 'package:ekdys_client/platform/theme_asset_store.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:ekdys_client/widgets/navigation/navigation_folder_menu.dart';
import 'package:ekdys_client/widgets/settings/settings_panel.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../../../../plugins/chat-ts/test/native_journey.dart';
import '../support/client_theme.dart';
import '../support/server_connection.dart' show TestServerPreferences;

Future<void> main() async {
  WidgetsFlutterBinding.ensureInitialized();
  final preferences = SharedPreferencesAsync();
  final themeKey = 'appearance.native-journey.$pid';
  final imageDirectory = await Directory.systemTemp.createTemp(
    'ekdys-theme-journey-',
  );
  final libraryDirectory = await Directory.systemTemp.createTemp(
    'ekdys-plugin-journey-',
  );
  final bridge = ClientBridge(
    connection: CliConnection(pluginDirectory: libraryDirectory.path),
  );
  final themes = ThemeLibrary(
    persist: (value) => preferences.setString(themeKey, value),
    assets: ThemeAssetStore(imageDirectory),
  );
  final boundary = GlobalKey();
  final previewSize = ValueNotifier<Size?>(null);
  final (accountCapabilities, privacy) = await (
    AccountPlatform.capabilities(),
    ScreenPrivacy.restore(false),
  ).wait;
  runApp(
    ValueListenableBuilder<Size?>(
      valueListenable: previewSize,
      child: EkdysClient(
        accountCapabilities: accountCapabilities,
        screenPrivacy: privacy,
        bridge: bridge,
        themes: themes,
        accountStorage: TestServerPreferences(),
      ),
      builder: (context, size, child) => Align(
        child: SizedBox(
          width: size?.width,
          height: size?.height,
          child: RepaintBoundary(key: boundary, child: child),
        ),
      ),
    ),
  );

  Future<void> frames() async {
    for (var i = 0; i < 3; i++) {
      WidgetsBinding.instance.scheduleFrame();
      await WidgetsBinding.instance.endOfFrame;
      await Future<void>.delayed(const Duration(milliseconds: 100));
    }
  }

  Future<void> waitFor(BridgeStatus status) async {
    final done = Completer<void>();
    void observe() {
      if (!bridge.busy && bridge.status == status && !done.isCompleted) {
        done.complete();
      }
      if (bridge.status == BridgeStatus.failed && !done.isCompleted) {
        done.completeError(StateError(bridge.error ?? 'native_bridge_failed'));
      }
    }

    bridge.addListener(observe);
    try {
      observe();
      await done.future.timeout(const Duration(seconds: 8));
      await frames();
    } finally {
      bridge.removeListener(observe);
    }
  }

  Element? control(Object key) {
    Element? found;
    void visit(Element element) {
      final candidate = element.widget.key;
      if (candidate is ValueKey && candidate.value == key) found = element;
      element.visitChildren(visit);
    }

    visit(WidgetsBinding.instance.rootElement!);
    return found;
  }

  Future<BuildContext> reveal(String key) async {
    final found = control(key);
    final box = found?.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize) throw StateError('missing_control_$key');
    await Scrollable.ensureVisible(found!, alignment: 0.5);
    await WidgetsBinding.instance.endOfFrame;
    return found;
  }

  Future<void> tap(
    String key, {
    PointerDeviceKind kind = PointerDeviceKind.touch,
    int buttons = kPrimaryButton,
  }) async {
    final context = await reveal(key);
    final box = context.findRenderObject()! as RenderBox;
    final position = box.localToGlobal(box.size.center(Offset.zero));
    final viewId = View.of(context).viewId;
    GestureBinding.instance.handlePointerEvent(
      PointerDownEvent(
        viewId: viewId,
        pointer: 1,
        kind: kind,
        position: position,
        buttons: buttons,
      ),
    );
    GestureBinding.instance.handlePointerEvent(
      PointerUpEvent(
        viewId: viewId,
        pointer: 1,
        kind: kind,
        position: position,
      ),
    );
    await frames();
  }

  Future<void> dragShortcut(
    String key, {
    String? onto,
    Offset displacement = const Offset(270, 0),
  }) async {
    final entry = await reveal(key);
    final box = entry.findRenderObject()! as RenderBox;
    final start = box.localToGlobal(box.size.center(Offset.zero));
    final target = onto == null
        ? null
        : control(onto)!.findRenderObject() as RenderBox;
    final end = target == null
        ? start + displacement
        : target.localToGlobal(target.size.center(Offset.zero));
    final id = View.of(entry).viewId;
    const kind = PointerDeviceKind.mouse;
    GestureBinding.instance.handlePointerEvent(
      PointerDownEvent(viewId: id, pointer: 2, kind: kind, position: start),
    );
    await Future<void>.delayed(const Duration(milliseconds: 650));
    GestureBinding.instance.handlePointerEvent(
      PointerMoveEvent(
        viewId: id,
        pointer: 2,
        kind: kind,
        position: end,
        delta: end - start,
        buttons: 1,
      ),
    );
    GestureBinding.instance.handlePointerEvent(
      PointerUpEvent(viewId: id, pointer: 2, kind: kind, position: end),
    );
    await frames();
  }

  Future<void> resizeEdge(String key, Offset delta) async {
    final edge = await reveal(key);
    final box = edge.findRenderObject()! as RenderBox;
    final start = box.localToGlobal(box.size.center(Offset.zero));
    final end = start + delta;
    final viewId = View.of(edge).viewId;
    const kind = PointerDeviceKind.mouse;
    GestureBinding.instance.handlePointerEvent(
      PointerDownEvent(viewId: viewId, pointer: 1, kind: kind, position: start),
    );
    GestureBinding.instance.handlePointerEvent(
      PointerMoveEvent(
        viewId: viewId,
        pointer: 1,
        kind: kind,
        position: end,
        delta: delta,
        buttons: 1,
      ),
    );
    GestureBinding.instance.handlePointerEvent(
      PointerUpEvent(viewId: viewId, pointer: 1, kind: kind, position: end),
    );
    await frames();
  }

  Future<void> snapshot(String marker, {double pixelRatio = 1}) async {
    final image =
        await (boundary.currentContext!.findRenderObject()
                as RenderRepaintBoundary)
            .toImage(pixelRatio: pixelRatio);
    final bytes = await image.toByteData(format: ui.ImageByteFormat.png);
    image.dispose();
    // Synthetic pixels only; no system-wide capture or input permission.
    stdout.writeln('$marker ${base64Encode(bytes!.buffer.asUint8List())}');
  }

  Future<void> install(String package) async {
    final manifest = await File('$package/plugin.json').readAsBytes();
    final source = await File('$package/plugin.js').readAsBytes();
    final resources = File('$package/resources.bin');
    final resourceBytes = await resources.exists()
        ? await resources.readAsBytes()
        : null;
    final bytes = BytesBuilder()
      ..add(utf8.encode('Ekdys M1 plugin package\u0000\u0001'));
    for (final field in [manifest, source]) {
      bytes.add((ByteData(8)..setUint64(0, field.length)).buffer.asUint8List());
      bytes.add(field);
    }
    final selection = await bridge.library.selectPackage(
      PluginFiles(manifest, source, resources: resourceBytes),
    );
    await bridge.library.installSelection(
      selection,
      sha256.convert(bytes.takeBytes()).toString(),
    );
    await frames();
  }

  Future<void> scrollShortcutsToEnd() async {
    ScrollableState? scroll;
    void visit(Element element) {
      if (element is StatefulElement && element.state is ScrollableState) {
        final state = element.state as ScrollableState;
        if (state.position.axis == Axis.horizontal) scroll = state;
      }
      element.visitChildren(visit);
    }

    visit(WidgetsBinding.instance.rootElement!);
    if (scroll == null) throw StateError('missing_shortcut_scroll');
    scroll!.position.jumpTo(scroll!.position.maxScrollExtent);
    await frames();
  }

  Future<void> selectPage(String key) async {
    await tap('navigation-$key');
  }

  Future<void> shortcut(
    LogicalKeyboardKey key,
    PhysicalKeyboardKey physical,
  ) async {
    final send = ui.PlatformDispatcher.instance.onKeyData;
    if (send == null) throw StateError('native_keyboard_handler_missing');
    void event(
      ui.KeyEventType type,
      LogicalKeyboardKey logical,
      PhysicalKeyboardKey scan,
    ) {
      // Enter through the engine callback so both hardware state and the focus
      // chain receive the event. No system-wide input permission is needed.
      send(
        ui.KeyData(
          type: type,
          physical: scan.usbHidUsage,
          logical: logical.keyId,
          timeStamp: Duration.zero,
          character: null,
          synthesized: true,
        ),
      );
    }

    event(
      ui.KeyEventType.down,
      LogicalKeyboardKey.metaLeft,
      PhysicalKeyboardKey.metaLeft,
    );
    event(ui.KeyEventType.down, key, physical);
    event(ui.KeyEventType.up, key, physical);
    event(
      ui.KeyEventType.up,
      LogicalKeyboardKey.metaLeft,
      PhysicalKeyboardKey.metaLeft,
    );
    await frames();
  }

  bool settingsVisible() {
    var found = false;
    void visit(Element element) {
      if (element.widget is SettingsPanel) found = true;
      element.visitChildren(visit);
    }

    visit(WidgetsBinding.instance.rootElement!);
    return found;
  }

  Future<bool> chatJourney(
    String resources,
    int? originalRuntime, {
    bool windowsOnly = false,
  }) => runChatJourney(
    resources,
    windowsOnly: windowsOnly,
    bridge: bridge,
    originalRuntime: originalRuntime,
    previewSize: previewSize,
    frames: frames,
    waitFor: waitFor,
    control: control,
    reveal: reveal,
    tap: tap,
    dragShortcut: dragShortcut,
    resizeEdge: resizeEdge,
    snapshot: snapshot,
    install: install,
  );

  var chatVerified = false;
  try {
    if (Platform.environment['EKDYS_TEST_WORKSPACE_WINDOWS'] == '1') {
      await frames();
      await bridge.start((await locateSiblingCli())!);
      final resources =
          '${File(Platform.resolvedExecutable).parent.parent.path}/Resources';
      await chatJourney(resources, bridge.runtime.processId, windowsOnly: true);
      await bridge.close();
      await preferences.remove(themeKey);
      await imageDirectory.delete(recursive: true);
      await libraryDirectory.delete(recursive: true);
      stdout.writeln(
        'EKDYS_NATIVE_RESULT {"passed":true,"workspace_windows":true}',
      );
      await stdout.flush();
      exit(0);
    }
    await frames();
    const desktop = MethodChannel('app.ekdys/desktop');
    stdout.writeln('EKDYS_NATIVE_STAGE tray_configure');
    final trayShortcuts = {
      'plugins': ['1', 8, 'Cmd+1'],
      'settings': [',', 8, 'Cmd+,'],
      'accountAction': ['A', 12, 'Cmd+Shift+A'],
    };
    final trayMenu = {
      'plugins': 'Plugins',
      'settings': 'Settings',
      'account': 'User',
      'accountAction': 'Sign in',
      'accountActionId': 'signIn',
      'switchAccount': 'Switch account',
      'pluginEntries': 'Plugin entries',
      'shortcuts': trayShortcuts,
      'entries': <Map<String, String>>[],
      'quit': 'Quit',
    };
    if (await desktop.invokeMethod<bool>('configure', trayMenu) != true) {
      throw StateError('native_tray_unavailable');
    }
    await desktop.invokeMethod<void>('show');
    stdout.writeln('EKDYS_NATIVE_STAGE tray_shown');
    await frames();
    await shortcut(LogicalKeyboardKey.comma, PhysicalKeyboardKey.comma);
    if (!settingsVisible()) throw StateError('default_shortcut_missing');
    await shortcut(LogicalKeyboardKey.digit1, PhysicalKeyboardKey.digit1);
    if (settingsVisible()) throw StateError('plugin_shortcut_missing');
    Future<void> trayAction(String action) async {
      final done = Completer<void>();
      ui.channelBuffers.push(
        'app.ekdys/desktop',
        const StandardMethodCodec().encodeMethodCall(
          MethodCall('action', action),
        ),
        (_) => done.complete(),
      );
      await done.future;
      await frames();
    }

    await trayAction('settings');
    await tap('theme-light');
    await trayAction('signIn');
    if (control('account-profile-import') == null ||
        control('server-origin-input') != null) {
      throw StateError('account_setup_fields');
    }
    Navigator.of(control('account-profile-import')!).pop();
    await frames();
    await trayAction('plugins');
    await snapshot('EKDYS_EMPTY_IMAGE');
    final executable = File(Platform.resolvedExecutable);
    final resources = '${executable.parent.parent.path}/Resources';
    await bridge.start((await locateSiblingCli())!);
    if (control('search-plugins') != null) {
      throw StateError('empty_search_shown');
    }
    await install('$resources/synthetic-plugin');
    if (bridge.library.items.length != 1 ||
        control('search-plugins') == null ||
        bridge.status != BridgeStatus.disconnected) {
      throw StateError('install_started_runtime_${bridge.library.error}');
    }
    final plugin = bridge.library.items.single;
    await tap('plugin-switch-${plugin.name}');
    await waitFor(BridgeStatus.consent);
    await tap('allow-session');
    await waitFor(BridgeStatus.active);
    if (bridge.view?.trayLabel != 'Counter') {
      throw StateError('tray_registration_missing');
    }
    if (await desktop.invokeMethod<bool>('configure', {
          ...trayMenu,
          'shortcuts': {
            ...trayShortcuts,
            'workspace': ['2', 8, 'Cmd+2'],
          },
          'entries': [
            {'id': 'entry:1', 'label': bridge.view!.trayLabel!},
          ],
        }) !=
        true) {
      throw StateError('native_plugin_tray_unavailable');
    }
    await trayAction('entry:1');
    if (bridge.view?.text != 'Count: 0') throw StateError('mount_mismatch');
    await tap('action-increment');
    await waitFor(BridgeStatus.active);
    if (bridge.view?.text != 'Count: 1' || bridge.view?.revision != 2) {
      throw StateError('action_mismatch');
    }
    final trayProcess = bridge.runtime.processId;
    final trayGeneration = bridge.widgetGeneration;
    final binding = WidgetsBinding.instance;
    binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    await Future<void>.delayed(Duration.zero);
    if (bridge.runtime.processId != trayProcess ||
        bridge.widgetGeneration != trayGeneration ||
        bridge.status != BridgeStatus.active) {
      throw StateError('tray_hide_released_plugin');
    }
    binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await trayAction('show');
    if (bridge.view?.revision != 2 || bridge.runtime.processId != trayProcess) {
      throw StateError('tray_restore_restarted_plugin');
    }
    await trayAction('settings');
    if (bridge.status != BridgeStatus.active) {
      throw StateError('settings_released_live_plugin_approval');
    }
    await trayAction('entry:1');
    if (control('toggle-plugin-status') == null ||
        bridge.view?.text != 'Count: 1' ||
        control('allow-session') != null) {
      throw StateError('workspace_requested_approval_again');
    }
    await tap('toggle-plugin-status');
    await tap('toggle-plugin-status');
    await tap('plugin-status-counter');
    await waitFor(BridgeStatus.active);
    if (bridge.view?.text != 'Count: 2' || bridge.view?.revision != 3) {
      throw StateError('status_action_mismatch');
    }
    if (control('navigation-${plugin.name}') != null) {
      throw StateError('unregistered_plugin_has_navigation');
    }
    await snapshot('EKDYS_UI_IMAGE');
    await trayAction('plugins');
    await tap('plugin-switch-${plugin.name}');
    await waitFor(BridgeStatus.disconnected);
    if (bridge.view != null || bridge.library.items.length != 1) {
      throw StateError('disable_removed_install_or_kept_runtime');
    }
    final originalRuntime = bridge.runtime.processId;
    await bridge.enable(plugin);
    if (bridge.runtime.processId != originalRuntime) {
      throw StateError('cli_unexpected_restart');
    }
    await waitFor(BridgeStatus.active);
    if (bridge.view?.text != 'Count: 0' || control('allow-session') != null) {
      throw StateError('same_cli_approval_was_not_reused');
    }
    await trayAction('settings');
    await trayAction('entry:1');
    if (!settingsVisible()) {
      throw StateError('stale_tray_entry_reopened_workspace');
    }
    await trayAction('entry:2');
    if (control('toggle-plugin-status') == null) {
      throw StateError('current_tray_entry_did_not_open_workspace');
    }
    await trayAction('plugins');
    await tap('plugin-menu-${plugin.name}');
    await tap('details-${plugin.name}');
    await tap('revoke-${plugin.name}');
    await waitFor(BridgeStatus.revoked);
    await bridge.enable(plugin);
    await waitFor(BridgeStatus.consent);
    await tap('deny-session');
    await waitFor(BridgeStatus.disconnected);
    await tap('plugin-menu-${plugin.name}');
    await tap('details-${plugin.name}');
    await tap('deny-session');
    await tap('plugin-menu-${plugin.name}');
    await tap('uninstall-${plugin.name}');
    await tap('confirm-uninstall-plugin');
    await frames();
    if (bridge.library.items.isNotEmpty || control('search-plugins') != null) {
      throw StateError(
        'uninstall_kept_installed_plugin_${bridge.library.error}',
      );
    }
    chatVerified = await chatJourney(resources, originalRuntime);
    await selectPage('settings');
    await tap('server-settings');
    if (bridge.runtime.status != RuntimeStatus.ready ||
        bridge.runtime.processId != originalRuntime) {
      throw StateError('server_settings_replaced_local_cli');
    }
    await tap('server-close');
    await frames();
    await tap('theme-dark');
    await tap('language-select');
    await snapshot('EKDYS_LANGUAGE_MENU_IMAGE');
    await tap('language-en');
    await tap('theme-light');
    // These are shared-layout previews inside a macOS window, not mobile
    // runtime or device qualifications. Keep automatic navigation unmodified.
    previewSize.value = const Size(390, 600);
    await frames();
    await selectPage('plugins');
    await snapshot('EKDYS_PHONE_IMAGE');
    await tap('account-entry');
    await snapshot('EKDYS_ACCOUNT_MENU_IMAGE');
    await tap('account-entry');
    previewSize.value = const Size(700, 320);
    await frames();
    await snapshot('EKDYS_LANDSCAPE_BOTTOM_IMAGE');
    previewSize.value = const Size(800, 390);
    await frames();
    await snapshot('EKDYS_LANDSCAPE_SIDEBAR_IMAGE');
    previewSize.value = null;
    await frames();
    await resizeEdge('resize-navigation-edge', const Offset(125, 0));
    final sidebar = (await reveal('account-entry'))
        .findAncestorWidgetOfExactType<ClientNavigation>();
    if (sidebar == null || sidebar.compact) {
      throw StateError('sidebar_edge_did_not_expand');
    }
    await snapshot('EKDYS_LIGHT_IMAGE');
    await selectPage('settings');
    Future<bool> privacyEnabled() async =>
        ((await reveal('settings-screen-privacy')).widget as Switch).value;
    if (await privacyEnabled()) throw StateError('screen_privacy_default_on');
    await tap('settings-screen-privacy');
    if (!await privacyEnabled()) throw StateError('screen_privacy_not_enabled');
    await tap('settings-screen-privacy');
    if (await privacyEnabled()) throw StateError('screen_privacy_not_disabled');
    await snapshot('EKDYS_SETTINGS_IMAGE');
    await tap('keyboard-shortcuts');
    await snapshot('EKDYS_KEYBOARD_IMAGE');
    await tap('record-shortcut-settings');
    await shortcut(LogicalKeyboardKey.keyK, PhysicalKeyboardKey.keyK);
    await tap('keyboard-shortcuts-save');
    await reveal('cli-version');
    await snapshot('EKDYS_VERSIONS_IMAGE');
    await themes.importPackages([
      ThemePackage.json(
        '{"name":"Forest","seedColor":"#087f5b","light":{"highlight":"#087f5b"},"navigation":{"sidebarWidth":224},"controls":{"buttons":{"radius":18},"inputs":{"radius":12},"cards":{"radius":20}}}',
      ),
      ThemePackage.json('{"name":"Rose","seedColor":"#be185d"}'),
    ]);
    await frames();
    await tap('theme-select');
    await tap('theme-option-1');
    final reopened = await loadTestThemes(
      await preferences.getString(themeKey),
      assets: themes.assets,
    );
    final restored = !reopened.loadFailed && reopened.activeId == 1;
    reopened.dispose();
    if (themes.canRemove(0) || themes.canRemove(1) || !restored) {
      throw StateError('theme_persistence_mismatch');
    }
    Element? settingsContext;
    void findSettings(Element element) {
      if (element.widget is SettingsPanel) settingsContext = element;
      element.visitChildren(findSettings);
    }

    findSettings(WidgetsBinding.instance.rootElement!);
    final buttonShape = Theme.of(settingsContext!)
        .filledButtonTheme
        .style!
        .shape!
        .resolve({});
    if (buttonShape is! RoundedRectangleBorder ||
        buttonShape.borderRadius != BorderRadius.circular(18)) {
      throw StateError('control_theme_not_applied');
    }
    await snapshot('EKDYS_THEME_IMAGE');
    await tap('theme-dark');
    await reveal('theme-select');
    await snapshot('EKDYS_THEME_SELECTED_IMAGE');
    await tap('theme-select');
    await snapshot('EKDYS_THEME_OPTIONS_IMAGE');
    await tap('theme-option-1');
    await tap('theme-light');
    await shortcut(LogicalKeyboardKey.digit1, PhysicalKeyboardKey.digit1);
    await shortcut(LogicalKeyboardKey.comma, PhysicalKeyboardKey.comma);
    if (settingsVisible()) throw StateError('old_shortcut_survived_edit');
    await shortcut(LogicalKeyboardKey.keyK, PhysicalKeyboardKey.keyK);
    if (!settingsVisible()) throw StateError('edited_shortcut_missing');
    await tap('theme-select');
    await tap('theme-option-0');
    await tap('theme-select');
    await tap('theme-remove-1');
    await tap('confirm-theme-remove');
    if (themes.themes.any((theme) => theme.id == 1)) {
      throw StateError('theme_remove_mismatch');
    }
    await themes.remove(2);
    final recorder = ui.PictureRecorder();
    final canvas = ui.Canvas(recorder);
    canvas.drawColor(const Color(0xff087f5b), ui.BlendMode.src);
    final picture = recorder.endRecording();
    final image = await picture.toImage(32, 32);
    final png = (await image.toByteData(format: ui.ImageByteFormat.png))!.buffer
        .asUint8List();
    image.dispose();
    picture.dispose();
    final archive = Archive()
      ..add(
        ArchiveFile.string(
          'theme.json',
          '{"name":"Picture","images":{"background":"assets/paper.png","settings":"assets/paper.png"}}',
        ),
      )
      ..add(ArchiveFile('assets/paper.png', png.length, png));
    await themes.importPackages([
      await ThemePackage.zip(Uint8List.fromList(ZipEncoder().encode(archive))),
    ]);
    await themes.apply(1);
    await frames();
    await snapshot('EKDYS_RESOURCE_IMAGE');
    await themes.apply(0);
    await themes.remove(1);
    if (imageDirectory.listSync().isNotEmpty) {
      throw StateError('theme_image_cleanup');
    }
    await selectPage('plugins');
    const minimum = NavigationAppearance.minSidebarWidth;
    final sidebarWidth = (await reveal('account-entry'))
        .findAncestorWidgetOfExactType<ClientNavigation>()!
        .sidebarWidth!;
    await resizeEdge(
      'resize-navigation-edge',
      Offset(minimum - sidebarWidth, 0),
    );
    final compact = (await reveal('account-entry'))
        .findAncestorWidgetOfExactType<ClientNavigation>()!;
    if (!compact.compact || compact.sidebarWidth != minimum) {
      throw StateError('sidebar_compact_width_mismatch');
    }
    await snapshot('EKDYS_COMPACT_IMAGE');
    await resizeEdge('resize-navigation-edge', const Offset(125, 0));
    if (originalRuntime == null ||
        bridge.runtime.processId != originalRuntime) {
      throw StateError('cli_changed_before_app_exit');
    }
    if (await WidgetsBinding.instance.handleRequestAppExit() !=
            ui.AppExitResponse.exit ||
        bridge.runtime.processId != null ||
        bridge.runtime.status != RuntimeStatus.disconnected) {
      throw StateError('app_exit_cli_cleanup_failed');
    }
    // Layout-only synthetic shortcuts exercise the shared navigation widget;
    // they are never admitted as plugin runtime contributions.
    final groups = ValueNotifier<List<NavigationFolder>>(const []);
    void editFolder(NavigationFolder? previous, NavigationFolder? replacement) {
      groups.value = [
        ...groups.value.where((folder) => !identical(folder, previous)),
        ?replacement,
      ];
    }

    final selection = ValueNotifier('Plugin workspace');
    final strings = ClientStrings.resolve(const Locale('en'));
    runApp(
      Center(
        child: SizedBox(
          width: 390,
          height: 600,
          child: RepaintBoundary(
            key: boundary,
            child: MaterialApp(
              home: NavigationFolderDropArea(
                onRemove: (folder, member) =>
                    editFolder(folder, folder.without(member)),
                child: Scaffold(
                  body: ValueListenableBuilder<String>(
                    valueListenable: selection,
                    builder: (_, value, _) => Center(child: Text(value)),
                  ),
                  bottomNavigationBar:
                      ValueListenableBuilder<List<NavigationFolder>>(
                        valueListenable: groups,
                        builder: (_, folders, _) => ClientNavigation(
                          folders: folders,
                          onEditFolder: editFolder,
                          strings: strings,
                          horizontal: true,
                          onAccountAction: () {},
                          builtInEntries: [
                            for (final id in ['plugins', 'settings'])
                              NavigationItem(
                                id: id,
                                label: id == 'plugins'
                                    ? strings.plugins
                                    : strings.settings,
                                icon: id == 'plugins'
                                    ? Icons.widgets_outlined
                                    : Icons.settings_outlined,
                                badge: id == 'plugins'
                                    ? const NavigationBadge(count: 3)
                                    : const NavigationBadge(),
                                onPressed: () => selection.value = id,
                              ),
                          ],
                          pluginEntries: [
                            for (var i = 0; i < 12; i++)
                              NavigationItem(
                                id: 'dev.example.tool-$i',
                                label: switch (i) {
                                  10 => '相册',
                                  11 => '笔记',
                                  _ => 'Tool $i',
                                },
                                icon: i.isEven
                                    ? null
                                    : Icons.extension_outlined,
                                badge: i == 0
                                    ? const NavigationBadge(count: 1000)
                                    : null,
                                onPressed: () => selection.value = 'Tool $i',
                              ),
                          ],
                        ),
                      ),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    await frames();
    await snapshot('EKDYS_SHORTCUTS_IMAGE');
    await scrollShortcutsToEnd();
    await tap('navigation-dev.example.tool-11');
    if (selection.value != 'Tool 11') throw StateError('shortcut_mismatch');
    await snapshot('EKDYS_SHORTCUTS_END_IMAGE');
    await tap('account-entry');
    await snapshot('EKDYS_SHORTCUTS_MENU_IMAGE');
    await tap('account-settings');
    if (selection.value != 'settings') {
      throw StateError('shortcut_menu_mismatch');
    }
    await dragShortcut(
      'navigation-dev.example.tool-10',
      onto: 'navigation-dev.example.tool-11',
    );
    final field = control('navigation-folder-name');
    EditableTextState? editor;
    void findEditor(Element element) {
      if (element is StatefulElement && element.state is EditableTextState) {
        editor = element.state as EditableTextState;
      }
      element.visitChildren(findEditor);
    }

    if (field == null) throw StateError('folder_dialog_missing');
    field.visitChildren(findEditor);
    editor!.updateEditingValue(const TextEditingValue(text: '常用工具'));
    await frames();
    await tap('save-navigation-folder');
    if (groups.value.single.members.length != 2) {
      throw StateError('folder_save_failed');
    }
    const folder = 'navigation-folder-dev.example.tool-11';
    const member = 'folder-member-dev.example.tool-10';
    const ungrouped = 'navigation-dev.example.tool-10';
    await tap(folder);
    await snapshot('EKDYS_NAVIGATION_FOLDER_IMAGE', pixelRatio: 2);
    await dragShortcut(member, displacement: const Offset(0, -200));
    if (groups.value.single.members.length != 1 || control(member) != null) {
      throw StateError('folder_member_drag_out_failed');
    }
    await dragShortcut(ungrouped, onto: folder);
    if (groups.value.single.members.length != 2 ||
        control('navigation-folder-name') != null) {
      throw StateError('folder_member_drag_back_failed');
    }
    await tap(folder);
    await tap(member);
    if (selection.value != 'Tool 10') {
      throw StateError('folder_member_not_opened');
    }
    await preferences.remove(themeKey);
    await imageDirectory.delete();
    await libraryDirectory.delete(recursive: true);
    stdout.writeln(
      'EKDYS_NATIVE_RESULT ${jsonEncode({'passed': true, 'journey': 'consent-action-revoke-reopen-deny-close', 'application_keyboard_shortcut_editing': true, 'tray_configure_show': true, 'tray_page_actions': true, 'tray_retains_active_plugin': true, 'plugin_tray_registration_and_stale_removal': true, 'plugin_status_collapse_and_action': true, 'theme_resource_render_and_cleanup': true, 'control_theme_overrides': true, 'tray_account_submenu_configured': true, 'explicit_application_exit': true, 'application_cli_connection': true, 'settings_one_server_configuration': true, if (chatVerified) 'workspace_window_detach_restore': true, if (chatVerified) 'workspace_window_plugin_status': true, 'native_tray_shortcut_configuration': true, 'installed_plugin_lifecycle': true, 'exit_cli_cleanup': true, 'navigation_folder_menu': true, 'navigation_folder_drag_out_and_back': true, if (chatVerified) 'chat_navigation_and_cleanup': true})}',
    );
    await stdout.flush();
    await SystemNavigator.pop();
  } catch (error, stack) {
    stderr.writeln(stack);
    await bridge.close();
    await preferences.remove(themeKey);
    if (await imageDirectory.exists()) {
      await imageDirectory.delete(recursive: true);
      await libraryDirectory.delete(recursive: true);
    }
    stdout.writeln(
      'EKDYS_NATIVE_RESULT ${jsonEncode({'passed': false, 'error': error.toString()})}',
    );
    await stdout.flush();
    exit(1);
  }
}
