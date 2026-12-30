import 'dart:async';
import 'dart:convert';
import 'dart:io';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/account/account_capability.dart';
import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/account_connection.dart';
import 'package:ekdys_client/platform/bundled_cli_command.dart';
import 'package:ekdys_client/bridge/cli_connection.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/https_request.dart';
import 'package:ekdys_client/bridge/plugin_attachments.dart';
import 'package:ekdys_client/transfer_page.dart';
import 'package:ekdys_client/bridge/plugin_inspection.dart';
import 'package:ekdys_client/bridge/plugin_library.dart';
import 'package:ekdys_client/bridge/plugin_metadata.dart';
import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/local_image.dart';
import 'package:ekdys_client/local_media.dart';
import 'package:ekdys_client/media_source.dart';
import 'package:ekdys_client/navigation/navigation_badge.dart';
import 'package:ekdys_client/navigation/navigation_folder.dart';
import 'package:ekdys_client/platform/attachment_picker.dart';
import 'package:ekdys_client/platform/plugin_file_picker.dart';
import 'package:ekdys_client/platform/screen_privacy.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/polling.dart';
import 'package:ekdys_client/preferences.dart';
import 'package:ekdys_client/presentation_preferences.dart';
import 'package:ekdys_client/shortcuts.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_config.dart';
import 'package:ekdys_client/theme/theme_library.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/widgets/account/account_entry.dart';
import 'package:ekdys_client/widgets/file_drop_target.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:ekdys_client/widgets/plugins/add_plugin_dialog.dart';
import 'package:ekdys_client/widgets/plugins/plugin_drop_target.dart';
import 'package:ekdys_client/widgets/plugins/plugin_list_card.dart';
import 'package:ekdys_client/widgets/plugins/plugin_manager_panel.dart';
import 'package:ekdys_client/widgets/workspace/plugin_attachment_panel.dart';
import 'package:ekdys_client/widgets/workspace/plugin_input_field.dart';
import 'package:ekdys_client/widgets/workspace/plugin_workspace.dart';
import 'package:flutter/foundation.dart'
    show TargetPlatform, debugDefaultTargetPlatformOverride;
import 'package:flutter/gestures.dart';
import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:image/image.dart' as image_codec;
import 'package:material_ui/material_ui.dart';

import 'support/client_theme.dart';
import 'support/drag.dart';
import 'support/keyboard.dart';
import 'support/server_connection.dart';
import 'support/widget_screenshots.dart';

class _PreferenceStore implements DisplayPreferences {
  final values = <String, Object>{};
  Set<String>? requested;

  @override
  Future<Map<String, Object?>> read(Set<String> keys) async {
    requested = keys;
    return {
      for (final entry in values.entries)
        if (keys.contains(entry.key)) entry.key: entry.value,
    };
  }

  @override
  Future<void> write(String key, Object value) async => values[key] = value;
}

class _WorkspaceBridge extends ClientBridge {
  _WorkspaceBridge({
    this.conversation = false,
    this.suggestions = const [],
    this.imageControls,
    this.usesAccount = false,
  }) {
    status = BridgeStatus.active;
    plugin = 'dev.example.conversations';
    show('alice');
  }

  final bool conversation;
  @override
  final bool usesAccount;
  final List<String> suggestions;
  final PluginAttachments? imageControls;
  String? dispatchedAction;
  (String, String)? messageAction;
  (String, String)? entryAction;
  (String, bool)? settingChange;
  PluginQuoteSelection? sentQuote;

  void show(
    String selected, {
    String navigation = 'choose',
    String? message,
    List<PluginListItem>? items,
    PluginAttachments? attachments,
    int? pending,
    Map<String, PluginLocalization> localizations = const {},
  }) {
    view = PluginView(
      (view?.revision ?? 0) + 1,
      '',
      conversation
          ? const [
              PluginAction(
                'add-friend',
                'Add friends',
                icon: PluginActionIcon.personAdd,
              ),
              PluginAction('conversation-options', 'Chat settings'),
            ]
          : const [],
      conversation: conversation,
      localizations: localizations,
      attachments: attachments ?? imageControls,
      statusItems: [
        if (pending != null)
          PluginStatusItem(
            'pending',
            'Add friends',
            action: 'add-friend',
            count: pending,
          ),
      ],
      navigation: PluginWorkspaceNavigation(
        navigation,
        'Conversations',
        'Empty',
        selected,
        [
          (
            id: 'alice',
            label: 'Alice',
            detail: 'First conversation',
            lastMessageAt: conversation ? DateTime(2020, 11, 25) : null,
            unreadCount: conversation ? 1007 : null,
            indicator: conversation
                ? (icon: PluginActionIcon.bellOff, label: 'Muted')
                : null,
            group: false,
          ),
          (
            id: 'bob',
            label: 'Bob',
            detail: 'Second conversation',
            lastMessageAt: null,
            unreadCount: conversation ? 0 : null,
            indicator: null,
            group: conversation,
          ),
        ],
        toolbarActions: conversation ? const ['add-friend'] : const [],
        headerActions: conversation ? const ['conversation-options'] : const [],
      ),
      items:
          items ??
          [PluginListItem('first', message ?? 'Message for $selected')],
      input: PluginTextInput('send', 'Message', 128, [
        for (final value in suggestions)
          (
            label: value == '@someone' ? 'Someone Else' : value.substring(1),
            value: value,
          ),
      ]),
    );
    notifyListeners();
  }

  @override
  Future<bool> select(PluginView observedView, String value) async {
    if (!identical(observedView, view)) return false;
    show(value);
    return true;
  }

  @override
  Future<bool> actOnItem(
    PluginView observedView,
    PluginListItem item, {
    bool followQuote = false,
  }) async {
    if (!identical(observedView, view) || !observedView.items.contains(item)) {
      return false;
    }
    messageAction = (
      followQuote ? item.quoteAction! : item.menuAction!.id,
      item.id,
    );
    return true;
  }

  @override
  Future<bool> actOnNavigationEntry(
    PluginView observedView,
    String action,
    String id,
  ) async {
    if (!identical(observedView, view)) return false;
    entryAction = (action, id);
    return true;
  }

  @override
  Future<void> dispatch(PluginAction action, {PluginView? observedView}) async {
    if (identical(observedView, view)) dispatchedAction = action.id;
  }

  @override
  Future<bool> changeSetting(
    PluginView observedView,
    PluginSetting setting,
    bool enabled,
  ) async {
    if (!identical(observedView, view) ||
        !observedView.settings.contains(setting)) {
      return false;
    }
    settingChange = (setting.id, enabled);
    return true;
  }

  @override
  Future<bool> submit(
    PluginView observedView,
    String value, {
    PluginQuoteSelection? quote,
    LocalExcerpt? excerpt,
  }) async {
    if (!identical(observedView, view)) return false;
    sentQuote = quote;
    return true;
  }
}

Future<ThemeLibrary?> _chatScreenshotTheme() async {
  if (screenshotDirectory.isEmpty) return null;
  final themes = await loadTestThemes(
    '{"active":1,"themes":[{"id":1,"theme":{"name":"Preview","fontFamily":"Preview"}}]}',
  );
  addTearDown(themes.dispose);
  return themes;
}

class _DroppedFile extends Fake implements File {
  _DroppedFile(this.path, this.bytes);

  @override
  final String path;
  final Uint8List bytes;

  @override
  Future<int> length() async => bytes.length;

  @override
  Stream<List<int>> openRead([int? start, int? end]) => Stream.value(bytes);
}

class _ImageWorkspaceBridge extends _WorkspaceBridge {
  _ImageWorkspaceBridge(
    this.bytes, {
    this.attachmentBytes = const {},
    super.imageControls,
  }) : super(conversation: true);

  final Uint8List bytes;
  final Map<String, Uint8List> attachmentBytes;

  @override
  Future<LocalMedia> inspectAttachment(
    MediaSource source,
    LocalMediaFormat format, {
    required bool upload,
    required bool Function() current,
  }) async {
    expect(current(), isTrue);
    expect(format, LocalMediaFormat.video);
    return LocalMedia(source, hasAudio: false, aspectRatio: 128 / 72);
  }

  bool get observed => hasListeners;
  int reads = 0;
  final cached = <String>{};
  final cacheQueries = <String>{};
  Completer<void>? downloadGate;
  int completedReads = 0;
  final previews = <AttachmentContent>[];
  bool denyReuse = false;

  @override
  bool hasCachedAttachment(PluginView observed, PluginListItem item) {
    cacheQueries.add(item.id);
    return identical(view, observed) && cached.contains(item.id);
  }

  final sent = <(String?, Uint8List, String?)>[];
  Completer<void>? uploadGate;
  Completer<void>? publishGate;

  @override
  Future<bool> sendAttachments(
    PluginView observed,
    List<({AttachmentContent content, String? name})> files, {
    required bool Function() current,
    void Function(AttachmentSendProgress)? onProgress,
    AttachmentTransferControl? control,
  }) async {
    if (!current() || !identical(view, observed)) return false;
    if (uploadGate != null) {
      final total = files.first.content.size;
      control?.report(total ~/ 2);
      onProgress?.call((
        file: 1,
        count: files.length,
        acknowledged: total ~/ 2,
        total: total,
        publishing: false,
      ));
      await uploadGate!.future;
      if (control != null && !await control.ready(current)) {
        return false;
      }
      control?.report(total, publishing: true);
      onProgress?.call((
        file: 1,
        count: files.length,
        acknowledged: total,
        total: total,
        publishing: true,
      ));
      await publishGate!.future;
    }
    for (final file in files) {
      sent.add((
        observed.navigation?.selected,
        Uint8List.fromList(file.content.bytes!),
        file.name,
      ));
    }
    return true;
  }

  @override
  Future<AttachmentContent?> readAttachment(
    PluginView observed,
    PluginListItem item, {
    required bool Function() current,
    AttachmentTransferControl? control,
    bool cacheOnly = false,
    AttachmentContent? preview,
  }) async {
    if (!current() || !identical(view, observed)) return null;
    if (cacheOnly && !hasCachedAttachment(observed, item)) return null;
    reads++;
    final data = attachmentBytes[item.id] ?? bytes;
    if (downloadGate case final gate?) {
      control?.report(data.length ~/ 2);
      await gate.future;
      if (control != null && !await control.ready(current)) {
        return null;
      }
    }
    if (!current()) return null;
    completedReads++;
    notifyListeners();
    if (preview != null) {
      previews.add(preview);
      return denyReuse ? null : preview.share();
    }
    return AttachmentContent.memory(Uint8List.fromList(data));
  }
}

class _ExcerptWorkspaceBridge extends ClientBridge {
  _ExcerptWorkspaceBridge() {
    status = BridgeStatus.active;
    showComposer();
  }

  @override
  int widgetGeneration = 1;
  @override
  ExcerptDestination excerptRecipient = ExcerptDestination((
    package: 'a' * 64,
    scope: 'example',
    recipient: 'https://example.test/ask',
    label: 'Example',
  ));
  String? nextNotice;
  LocalExcerpt? sentExcerpt;

  void showComposer({String? notice}) => _show(
    PluginPage(true, 'Compose', notice: notice),
    const PluginTextInput('ask', 'Question', 128, [], 'request'),
  );

  void showForm() => _show(
    const PluginPage(false, 'Form'),
    const PluginTextInput('ask', 'Form value', 128),
  );

  void showHistory() => _show(const PluginPage(false, 'History'));

  void _show(PluginPage page, [PluginTextInput? input]) {
    view = PluginView(
      (view?.revision ?? 0) + 1,
      '',
      const [],
      page: page,
      input: input,
    );
    notifyListeners();
  }

  @override
  Future<bool> submit(
    PluginView observedView,
    String value, {
    PluginQuoteSelection? quote,
    LocalExcerpt? excerpt,
  }) async {
    if (!identical(observedView, view)) return false;
    sentExcerpt = excerpt;
    if (observedView.page?.compose == true) {
      showComposer(notice: nextNotice);
      nextNotice = null;
    }
    return true;
  }
}

class _ExcerptDialogObserver extends NavigatorObserver {
  Completer<void> opened = Completer<void>();

  @override
  void didPush(Route<dynamic> route, Route<dynamic>? previousRoute) {
    if (route is DialogRoute<LocalExcerpt>) opened.complete();
  }
}

class _SettingsBridge extends ClientBridge {
  _SettingsBridge() {
    plugin = 'dev.example.plugin';
    library.items = [InstalledPlugin(plugin, '0.1.1', 'a' * 64, true)];
    show(false);
  }

  void show(bool enabled) {
    status = BridgeStatus.active;
    view = PluginView(
      (view?.revision ?? 0) + 1,
      'Plugin content',
      const [],
      settings: [PluginSetting('compact', 'Compact layout', enabled)],
    );
    notifyListeners();
  }

  @override
  Future<bool> changeSetting(
    PluginView observedView,
    PluginSetting setting,
    bool enabled,
  ) async {
    if (!identical(view, observedView)) return false;
    show(enabled);
    return true;
  }
}

String pluginAttachmentSha256(Uint8List bytes) =>
    sha256.convert(bytes).toString();

class _AttachmentPauseConnection extends CliConnection {
  _AttachmentPauseConnection({this.paged = false, this.length}) {
    status = RuntimeStatus.ready;
    capabilities = {'widget.echo'};
  }

  final bool paged;
  int get chunkBytes => attachmentPartBytes * (paged ? attachmentPageParts : 1);
  final int? length;
  late final bytes = Uint8List.fromList(
    List.filled(length ?? chunkBytes + 4, 65),
  );
  int revision = 1;
  bool denied = false;
  final firstReadStarted = Completer<void>();
  final firstRead = Completer<void>();
  final sendingText = Completer<void>();
  final sendText = Completer<void>();
  final actions = <String>[];
  String conversation = 'alice';
  bool pagesRevoked = false;

  Map<String, dynamic> _view(int revision) => {
    'sequence': revision,
    'status': 'view',
    'widgetId': 1,
    'revision': revision,
    'view': {
      'text': '',
      'actions': [],
      'layout': 'conversation',
      'input': {'id': 'write', 'label': 'Message', 'maxBytes': 2048},
      'attachments': {
        'send': 'upload',
        'read': 'download',
        'label': 'Attach',
        'pageTransfer': paged && !pagesRevoked,
        'maxCount': 2,
        'maxBytes': bytes.length,
        'formats': ['txt'],
      },
      'navigation': {
        'id': 'choose',
        'label': 'Conversations',
        'emptyText': 'Empty',
        'selected': conversation,
        'items': [
          {'id': 'alice', 'label': 'Alice'},
          {'id': 'bob', 'label': 'Bob'},
        ],
      },
      'items': [
        {
          'id': 'file',
          'text': 'note.txt',
          'side': 'incoming',
          'attachmentName': 'note.txt',
          'attachmentBytes': bytes.length,
          'attachmentSha256': pluginAttachmentSha256(bytes),
        },
      ],
    },
  };

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    if (operation == 'plugin_enable') {
      return {
        ..._view(1),
        'plugin': 'dev.example.fixture',
        'lifetimeSeconds': 60,
      };
    }
    expect(operation, 'action');
    final value = fields['value'] as String;
    actions.add(value);
    if (value == 'Hello') {
      sendingText.complete();
      await sendText.future;
      return _view(++revision);
    }
    final first = value == (paged ? 'file:0:page' : 'file:0');
    expect(fields['revision'], revision);
    if (first) {
      firstReadStarted.complete();
      await firstRead.future;
    }
    final start = int.parse(value.split(':')[1]) * attachmentPartBytes;
    final count = value.endsWith(':page') ? chunkBytes : attachmentPartBytes;
    return {
      'sequence': actions.length + 1,
      'status': denied ? 'action_rejected' : 'attachment_part',
      'widgetId': 1,
      'revision': revision,
      if (denied)
        'code': 'device_permission_denied'
      else
        'value': base64Encode(
          bytes.sublist(start, (start + count).clamp(0, bytes.length)),
        ),
    };
  }
}

class _NavigationShortcutConnection extends CliConnection {
  _NavigationShortcutConnection() {
    status = RuntimeStatus.ready;
    capabilities = {'plugin.library', 'widget.echo'};
  }

  static const plugin = 'dev.example.conversations';
  final actions = <String>[];
  var _sequence = 0;
  var _widgetId = 0;
  var _revision = 0;

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    final sequence = ++_sequence;
    final opening = operation == 'plugin_enable';
    if (opening) {
      expect(fields, {'sha256': 'a' * 64});
      _widgetId = sequence;
      _revision = 0;
    } else {
      expect(fields['widgetId'], _widgetId);
      if (operation == 'close') {
        return {'sequence': sequence, 'status': 'ready'};
      }
      expect(operation, 'action');
      expect(fields['revision'], _revision);
      actions.add(fields['action'] as String);
    }
    return {
      'sequence': sequence,
      'status': 'view',
      'widgetId': _widgetId,
      'revision': ++_revision,
      if (opening) 'plugin': plugin,
      if (opening) 'lifetimeSeconds': 60,
      'view': {
        'text': '',
        'layout': 'conversation',
        'actions': [
          {'id': 'create-group', 'label': 'Create group', 'icon': 'groupAdd'},
          {'id': 'add-contacts', 'label': 'Add friends', 'icon': 'personAdd'},
          {'id': 'requests', 'label': 'Friend requests', 'icon': 'inbox'},
        ],
        'shortcutActions': ['create-group', 'requests'],
        'navigation': {
          'id': 'choose',
          'label': 'Conversations',
          'emptyText': 'No conversations',
          'selected': 'alice',
          'items': [
            {'id': 'alice', 'label': 'Alice', 'detail': 'See you tomorrow.'},
          ],
          'toolbarActions': ['create-group', 'add-contacts', 'requests'],
        },
        'items': [
          {'id': 'message', 'text': 'See you tomorrow.', 'side': 'incoming'},
        ],
        'input': {'id': 'send', 'label': 'Write a message', 'maxBytes': 2048},
        'attachments': {
          'read': 'read-attachment',
          'send': 'send-attachment',
          'label': 'Add attachment',
          'maxBytes': null,
          'maxCount': maxPluginAttachmentCount,
          'pageTransfer': true,
          'formats': ['png', 'jpeg', 'txt'],
        },
      },
    };
  }
}

class _InstallConnection extends CliConnection {
  _InstallConnection() {
    capabilities = {'plugin.library'};
  }
  final operations = <String>[];
  Map<String, dynamic>? networkRequest;
  Map<String, dynamic>? localSelectionRequest;
  Map<String, dynamic>? localInstallRequest;
  List<Uint8List>? archiveBody;
  List<Uint8List>? borrowedArchive;
  bool invalidInspection = false;
  bool failDiscard = false;
  int? discardedSelection;
  String? localSelectionError;
  String? networkInstallError;
  String? uninstallError;
  bool failList = false;
  bool cleanupPending = false;
  Completer<void>? finishInstall;
  Completer<void>? finishRefresh;
  Completer<void>? finishEnable;
  void Function(PluginProgress)? reportProgress;

  void setBusy(bool value) {
    status = RuntimeStatus.ready;
    busy = value;
    notifyListeners();
  }

  @override
  Future<Map<String, dynamic>> request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function()? beforeSend,
    void Function(PluginProgress)? onProgress,
  }) async {
    operations.add(operation);
    if (operation == 'plugin_list') {
      await finishRefresh?.future;
      if (failList) throw const CliOperationError('plugin_list_failed');
      return {
        'sequence': 2,
        'status': 'plugin_list',
        'snapshot': sha256.convert(const <int>[]).toString(),
        'offset': 0,
        'total': 0,
        'plugins': [],
        if (cleanupPending) 'cleanupPending': true,
      };
    }
    if (operation == 'plugin_uninstall') {
      if (uninstallError case final error?) throw CliOperationError(error);
      return {'sequence': 1, 'status': 'plugin_changed'};
    }
    reportProgress = onProgress;
    if (operation == 'plugin_enable' && finishEnable != null) {
      await finishEnable!.future;
      throw const CliOperationError('package_reference_mismatch');
    }
    if (operation == 'plugin_install_network') {
      networkRequest = fields;
      await finishInstall?.future;
      expect(body, isEmpty);
      if (networkInstallError case final error?) {
        throw CliOperationError(error);
      }
      return {'sequence': 1, 'status': 'plugin_changed'};
    }
    if (operation == 'plugin_discard_selection') {
      discardedSelection = fields['selection'] as int;
      if (failDiscard) throw StateError('private path');
      return {'sequence': operations.length, 'status': 'plugin_discarded'};
    }
    if (operation == 'plugin_install_selection') {
      localInstallRequest = fields;
      expect(body, isEmpty);
      await finishInstall?.future;
      return {'sequence': operations.length, 'status': 'plugin_changed'};
    }
    localSelectionRequest = fields;
    if (localSelectionError case final error?) throw CliOperationError(error);
    if (operation == 'plugin_select_local') {
      expect(body, isEmpty);
    } else if (operation == 'plugin_select_archive') {
      expect(body, isEmpty);
      expect(input!.length, fields['archiveBytes']);
      borrowedArchive = [];
      archiveBody = [];
      while (input.remaining > 0) {
        final block = await input.read(
          input.remaining.clamp(1, pluginTransferBytes),
        );
        borrowedArchive!.add(block);
        archiveBody!.add(Uint8List.fromList(block));
        input.releaseBlock(block);
        onProgress?.call((
          stage: PluginStage.reading,
          received: input.length - input.remaining,
          total: input.length,
        ));
      }
    } else {
      expect(operation, 'plugin_select_files');
      expect(body, hasLength(2));
    }
    return {
      'sequence': operations.length,
      'status': 'plugin_selection',
      'package': invalidInspection
          ? null
          : {
              'name': 'dev.ekdys.chat-ts',
              'version': '0.1.1',
              'packageBytes': 74408,
              'navigationLabel': 'Chat',
              'navigationLabels': {'zh': '聊天'},
              'sha256': 'a' * 64,
              if (operation == 'plugin_select_archive')
                'archiveSha256': 'b' * 64,
            },
    };
  }
}

class _InspectionConnection extends CliConnection {
  _InspectionConnection() {
    status = RuntimeStatus.unavailable;
  }

  (String, bool, String?, String?)? selected;

  @override
  LocalPluginUpdateChecker? localPluginUpdateChecker;

  @override
  LocalPluginInspector get localPluginInspector =>
      (
        path, {
        required archive,
        expectedPackageSha256,
        expectedArchiveSha256,
      }) async {
        selected = (
          path,
          archive,
          expectedPackageSha256,
          expectedArchiveSha256,
        );
        final packageSha256 = 'a' * 64;
        final archiveSha256 = archive ? 'b' * 64 : null;
        if (expectedArchiveSha256 != null &&
            expectedArchiveSha256 != archiveSha256) {
          throw const FormatException('package_archive_reference_mismatch');
        }
        if (expectedPackageSha256 != null &&
            expectedPackageSha256 != packageSha256) {
          throw const FormatException('package_reference_mismatch');
        }
        return (
          name: 'dev.ekdys.fixture',
          version: '1.0.0',
          sha256: packageSha256,
          archiveSha256: archiveSha256,
          packageBytes: 1024,
          navigationLabel: null,
          navigationLabels: const <String, String>{},
        );
      };
}

Future<void> Function() _mockTraySignIn(WidgetTester tester) {
  const desktop = MethodChannel('app.ekdys/desktop');
  final messenger = tester.binding.defaultBinaryMessenger;
  late String action;
  messenger.setMockMethodCallHandler(desktop, (call) async {
    if (call.method != 'configure') return null;
    action = call.arguments['accountActionId'] as String;
    return true;
  });
  addTearDown(() => messenger.setMockMethodCallHandler(desktop, null));
  return () async {
    expect(action, startsWith('signIn:'));
    await messenger.handlePlatformMessage(
      desktop.name,
      desktop.codec.encodeMethodCall(MethodCall('action', action)),
      (_) {},
    );
  };
}

void main() {
  if (screenshotDirectory.isEmpty) {
    TestWidgetsFlutterBinding.ensureInitialized();
  } else {
    ScreenshotTestBinding();
  }

  test('attachment sizes use storage units', () {
    final strings = ClientStrings.resolve(const Locale('en'));
    expect(strings.storageSize(512), '512 B');
    expect(strings.storageSize(1024), '1 KiB');
    expect(strings.storageSize(1536), '1.5 KiB');
    expect(strings.storageSize(1024 * 1024), '1 MiB');
  });

  testWidgets(
    'plugin startup shows verification and launch alongside its row',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1100, 700);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      const id = 'dev.example.reader';
      final finish = Completer<void>();
      final runtime = _InstallConnection()
        ..setBusy(false)
        ..capabilities = {'plugin.library', 'widget.echo'}
        ..finishEnable = finish;
      final bridge = ClientBridge(connection: runtime);
      bridge.library.items = [
        InstalledPlugin(id, '0.1.1', 'a' * 64, true, navigationLabel: 'Reader'),
      ];
      await loadScreenshotFonts(tester);
      final root = GlobalKey();
      await tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: EkdysClient(
            bridge: bridge,
            themes: await _chatScreenshotTheme(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final toggle = find.byKey(const ValueKey('plugin-switch-$id'));
      final progress = find.byKey(
        const ValueKey('plugin-startup-progress-$id'),
      );
      await tester.tap(toggle);
      await tester.pump(const Duration(milliseconds: 200));
      expect(tester.widget<Switch>(toggle).onChanged, isNull);
      expect(progress, findsOneWidget);
      expect(find.text('Verifying the package'), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'plugin-verification-wide');
      tester.view.physicalSize = const Size(360, 640);
      await tester.pump(const Duration(milliseconds: 200));
      expect(progress.hitTestable(), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'plugin-verification-narrow');
      runtime.reportProgress!((
        stage: PluginStage.starting,
        received: null,
        total: null,
      ));
      await tester.pump(const Duration(milliseconds: 200));
      expect(find.text('Starting the plugin'), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'plugin-starting-narrow');
      finish.complete();
      await tester.pumpAndSettle();
      expect(progress, findsNothing);
      expect(bridge.error, 'package_reference_mismatch');
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'HTTPS composer keeps its draft across forms and unsuccessful replies',
    (tester) async {
      mockKeyboardPresence(false);
      final directory = Directory.systemTemp.createTempSync('ekdys-excerpt-');
      addTearDown(() => directory.deleteSync(recursive: true));
      final file = File('${directory.path}/example.txt')
        ..writeAsStringSync('Selected example\nOther line');
      const files = MethodChannel('plugins.flutter.io/file_selector');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(files, (call) async {
        expect(call.method, 'openFile');
        return [file.path];
      });
      addTearDown(() => messenger.setMockMethodCallHandler(files, null));
      final bridge = _ExcerptWorkspaceBridge();
      addTearDown(bridge.dispose);
      final navigation = _ExcerptDialogObserver();
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          navigatorObservers: [navigation],
          home: Scaffold(
            body: AnimatedBuilder(
              animation: bridge,
              builder: (context, _) =>
                  PluginWorkspace(bridge: bridge, strings: strings),
            ),
          ),
        ),
      );
      final attach = find.byKey(const ValueKey('plugin-compose-attach'));
      final input = find.byKey(const ValueKey('plugin-input'));
      final send = find.byKey(const ValueKey('plugin-submit'));
      final attachment = find.byTooltip(strings.excerptRemove);
      late Future<void> selection;
      Future<void> openExcerpt() async {
        await tester.runAsync(() async {
          navigation.opened = Completer<void>();
          selection = Function.apply(
            tester.widget<IconButton>(attach).onPressed!,
            const [],
          ) as Future<void>;
          await navigation.opened.future.timeout(const Duration(seconds: 5));
        });
        await tester.pumpAndSettle();
      }

      FilledButton excerptButton() => tester.widget<FilledButton>(
        find.widgetWithText(FilledButton, strings.excerptAttach),
      );

      Future<void> attachExcerpt() async {
        await openExcerpt();
        await tester.tap(find.byKey(const ValueKey(('excerpt-line', 1))));
        await tester.pumpAndSettle();
        await tester.runAsync(() async {
          excerptButton().onPressed!();
          await selection.timeout(const Duration(seconds: 5));
        });
        await tester.pumpAndSettle();
        expect(attachment, findsOneWidget);
      }

      String draft() => tester.widget<TextField>(input).controller!.text;
      await attachExcerpt();
      await tester.enterText(input, 'Question draft');
      bridge.showHistory();
      await tester.pumpAndSettle();
      expect(input, findsNothing);
      expect(attachment, findsNothing);
      bridge.showForm();
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);
      expect(attach, findsNothing);
      await tester.enterText(input, 'Form entry');
      await tester.pump();
      await tester.tap(send);
      await tester.pumpAndSettle();
      expect(bridge.sentExcerpt, isNull);
      bridge.showComposer();
      await tester.pumpAndSettle();
      expect(attachment, findsOneWidget);
      expect(draft(), 'Question draft');

      bridge.nextNotice = 'The response could not be used.';
      await tester.tap(send);
      await tester.pumpAndSettle();
      expect(find.text(bridge.view!.page!.notice!), findsOneWidget);
      expect(bridge.sentExcerpt?.text, 'Selected example');
      expect(attachment, findsOneWidget);
      expect(draft(), 'Question draft');
      await tester.tap(send);
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);
      expect(draft(), isEmpty);

      await attachExcerpt();
      final originalRecipient = bridge.excerptRecipient;
      bridge.excerptRecipient = ExcerptDestination(originalRecipient.profile);
      bridge.showComposer();
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);
      bridge.excerptRecipient = originalRecipient;
      bridge.showComposer();
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);

      await openExcerpt();
      await tester.tap(find.byKey(const ValueKey(('excerpt-line', 1))));
      await tester.pumpAndSettle();
      await tester.runAsync(() async {
        excerptButton().onPressed!();
        bridge.showHistory();
        await selection.timeout(const Duration(seconds: 5));
      });
      await tester.pumpAndSettle();
      expect(find.text(strings.excerptSelect), findsNothing);
      bridge.showComposer();
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);

      await attachExcerpt();
      bridge.widgetGeneration++;
      bridge.showComposer();
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);

      await attachExcerpt();
      bridge.status = BridgeStatus.revoked;
      bridge.showComposer();
      await tester.pumpAndSettle();
      bridge.status = BridgeStatus.active;
      bridge.showComposer();
      await tester.pumpAndSettle();
      expect(attachment, findsNothing);
    },
  );

  test(
    'uninstall reconciles the catalog and preserves its commit outcome',
    () async {
      final plugin = InstalledPlugin(
        'dev.example.plugin',
        '0.1.1',
        'a' * 64,
        true,
      );
      for (final cleanupFailed in [true, false]) {
        for (final refreshFailed in [true, false]) {
          final runtime = _InstallConnection()
            ..uninstallError = cleanupFailed
                ? 'plugin_uninstall_cleanup_failed'
                : null
            ..failList = refreshFailed;
          final library = PluginLibrary(runtime)..items = [plugin];
          await library.uninstall(plugin);
          expect(library.items, isEmpty);
          expect(library.catalogReadFailed, refreshFailed);
          expect(
            library.error,
            cleanupFailed
                ? 'plugin_uninstall_cleanup_failed'
                : refreshFailed
                ? 'plugin_change_refresh_failed'
                : null,
          );
          expect(runtime.operations, ['plugin_uninstall', 'plugin_list']);
          runtime.failList = false;
          await library.refresh();
          expect(library.error, isNull);
          expect(library.catalogReadFailed, isFalse);
          expect(runtime.operations, [
            'plugin_uninstall',
            'plugin_list',
            'plugin_list',
          ]);
          library.dispose();
          runtime.dispose();
        }
      }
    },
  );

  testWidgets(
    'unavailable catalog offers a read-only refresh before showing the empty state',
    (tester) async {
      final runtime = _InstallConnection()..failList = true;
      final bridge = ClientBridge(connection: runtime);
      final strings = ClientStrings.resolve(const Locale('en'));
      await bridge.library.refresh();
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginManagerPanel(
              bridge: bridge,
              strings: strings,
              onAdd: () {},
              onShowWorkspace: () {},
              badgeHidden: (_) => false,
            ),
          ),
        ),
      );
      expect(find.text(strings.emptyTitle), findsNothing);
      expect(find.text(strings.pluginListUnavailable), findsOneWidget);
      runtime.failList = false;
      runtime.cleanupPending = true;
      await tester.tap(find.text(strings.refreshPluginList));
      await tester.pumpAndSettle();
      expect(find.text(strings.emptyTitle), findsOneWidget);
      expect(find.text(strings.pluginCleanupFailed), findsOneWidget);
      expect(bridge.library.error, isNull);
      runtime.cleanupPending = false;
      await bridge.library.refresh();
      await tester.pumpAndSettle();
      expect(find.text(strings.pluginCleanupFailed), findsNothing);
      expect(runtime.operations, ['plugin_list', 'plugin_list', 'plugin_list']);
      await tester.pumpWidget(const SizedBox.shrink());
      bridge.dispose();
    },
  );

  testWidgets('plugin manager shares the empty page and source selection', (
    tester,
  ) async {
    const channel = MethodChannel('app.ekdys/client');
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'pluginDirectorySelection') return 'path';
      throw MissingPluginException();
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    mockKeyboardPresence(false);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1120, 680);
    final strings = ClientStrings.resolve(const Locale('en'));
    const action = ValueKey('add-plugin');
    late Rect headingBounds;
    late Rect actionBounds;
    for (final inspectOnly in [false, true]) {
      final runtime = inspectOnly
          ? _InspectionConnection()
          : (_InstallConnection()..status = RuntimeStatus.ready);
      await tester.pumpWidget(
        EkdysClient(bridge: ClientBridge(connection: runtime)),
      );
      await tester.pumpAndSettle();
      expect(find.text(strings.emptyTitle), findsOneWidget);
      expect(find.byKey(action), findsOneWidget);
      expect(find.text(strings.addPlugin), findsOneWidget);
      expect(
        find.descendant(
          of: find.byKey(action),
          matching: find.byIcon(Icons.add),
        ),
        findsOneWidget,
      );
      expect(find.byType(SegmentedButton<bool>), findsNothing);
      if (inspectOnly) {
        expect(tester.getRect(find.text(strings.emptyTitle)), headingBounds);
        expect(tester.getRect(find.byKey(action)), actionBounds);
      } else {
        headingBounds = tester.getRect(find.text(strings.emptyTitle));
        actionBounds = tester.getRect(find.byKey(action));
      }
      await tester.tap(find.byKey(action));
      await tester.pumpAndSettle();
      expect(find.byType(AddPluginDialog), findsOneWidget);
      expect(
        find.byType(SegmentedButton<bool>),
        inspectOnly ? findsNothing : findsOneWidget,
      );
      expect(
        find.text(strings.pluginExecutionUnavailable),
        inspectOnly ? findsOneWidget : findsNothing,
      );
      expect(
        find.text(strings.networkPlugin),
        inspectOnly ? findsNothing : findsOneWidget,
      );
      expect(find.byKey(const ValueKey('plugin-input-sha256')), findsOneWidget);
      expect(find.text(strings.choosePluginFile), findsOneWidget);
      expect(find.text(strings.chooseFolder), findsOneWidget);
      expect(find.text(strings.pluginLocalSelectionHint), findsNothing);
      await tester.tap(find.byTooltip(strings.pluginLocalSelectionHint));
      await tester.pumpAndSettle();
      expect(find.text(strings.pluginLocalSelectionHint), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.escape);
      await tester.pumpAndSettle();
      if (!inspectOnly) {
        await tester.tap(find.text(strings.networkPlugin));
        await tester.pumpAndSettle();
        expect(find.byTooltip(strings.pluginLocalSelectionHint), findsNothing);
        expect(find.byTooltip(strings.pluginNetworkUrlHint), findsOneWidget);
        expect(find.text(strings.pluginNetworkUrlHint), findsNothing);
      }
      await tester.tap(find.text(strings.cancel));
      await tester.pumpAndSettle();
      expect(find.byType(AddPluginDialog), findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();
    }
  });

  testWidgets('a checked plugin folder can query updates and cancel', (
    tester,
  ) async {
    final strings = ClientStrings.resolve(const Locale('en'));
    final runtime = _InspectionConnection();
    final library = PluginLibrary(runtime);
    addTearDown(runtime.dispose);
    addTearDown(library.dispose);
    final path = Directory.systemTemp.absolute.path;
    final pending = Completer<PluginUpdateCheck>();
    final digest = 'a' * 64;
    const tag = 'plugin-widget-v1.1.0';
    final candidate = (
      sha256: 'b' * 64,
      tag: tag,
      version: '1.1.0',
      repository: 'https://github.com/example/plugin',
    );
    final requests = <CliCommandCancellation>[];
    runtime.localPluginUpdateChecker = (directory, expected, cancellation) {
      expect(directory, path);
      expect(expected, digest);
      requests.add(cancellation);
      return requests.length == 1
          ? pending.future
          : Future.value((
              status: PluginUpdateStatus.available,
              candidate: candidate,
            ));
    };
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: AddPluginDialog(
            library: library,
            strings: strings,
            inspector: runtime.localPluginInspector,
            selection: localPluginPath(path, directory: true),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('submit-add-plugin')));
    await tester.pumpAndSettle();
    final action = find.byKey(const ValueKey('check-local-plugin-update'));
    expect(requests, isEmpty);
    await tester.tap(action);
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
    expect(requests.single.cancelled, isFalse);
    final progress = find.text(
      strings.pluginProgressLabel(PluginStage.checking),
    );
    expect(progress, findsOneWidget);
    final updateDialog = find.ancestor(
      of: progress,
      matching: find.byType(AlertDialog),
    );
    await tester.tap(
      find.descendant(of: updateDialog, matching: find.text(strings.close)),
    );
    await tester.pumpAndSettle();
    expect(requests.single.cancelled, isTrue);
    pending.complete((status: PluginUpdateStatus.current, candidate: null));
    await tester.pumpAndSettle();
    expect(find.text(strings.pluginUpdateCurrent), findsNothing);

    await tester.tap(action);
    await tester.pumpAndSettle();
    expect(
      find.text(strings.pluginUpdateVersion('1.1.0', tag)),
      findsOneWidget,
    );
    expect(find.text(strings.pluginInstallUpdate), findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
    await tester.pumpAndSettle();
  });

  testWidgets('a dropped plugin archive can verify expected digests', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    const channel = MethodChannel('app.ekdys/file-drop');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    int? destination;
    messenger.setMockMethodCallHandler(channel, (call) async {
      if (call.method == 'payload') return 'path';
      final values = call.arguments as List;
      if (call.method == 'region' &&
          values.length == 7 &&
          values[1] == 'plugin') {
        destination = values.first as int;
      }
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    final runtime = _InspectionConnection()
      ..localPluginUpdateChecker = (_, _, _) =>
          throw StateError('Archives do not query directory updates');
    await tester.pumpWidget(
      EkdysClient(bridge: ClientBridge(connection: runtime)),
    );
    await tester.pumpAndSettle();
    expect(destination, isNotNull);
    final path =
        '${Directory.systemTemp.path}${Platform.pathSeparator}插件包.tar.gz';
    final reply = messenger.handlePlatformMessage(
      channel.name,
      const StandardMethodCodec().encodeMethodCall(
        MethodCall('drop', {
          'id': destination,
          'path': path,
          'directory': false,
        }),
      ),
      null,
    );
    await tester.pumpAndSettle();
    expect(find.byType(AddPluginDialog), findsOneWidget);
    final strings = ClientStrings.resolve(const Locale('en'));
    final submit = find.byKey(const ValueKey('submit-add-plugin'));
    final digest = find.byKey(const ValueKey('plugin-input-sha256'));
    expect(
      find.text(strings.pluginPackageDigest(strings.pluginArchiveSha256)),
      findsOneWidget,
    );
    await tester.enterText(digest, 'invalid');
    await tester.tap(submit);
    await tester.pumpAndSettle();
    expect(runtime.selected, (path, true, null, null));
    expect(find.text(strings.pluginDigestInvalid), findsOneWidget);
    await tester.enterText(digest, 'c' * 64);
    await tester.tap(submit);
    await tester.pumpAndSettle();
    expect(runtime.selected, (path, true, null, null));
    expect(find.text(strings.pluginVerificationWarning), findsOneWidget);
    await tester.tap(find.text(strings.close));
    await tester.pumpAndSettle();
    await tester.enterText(digest, 'b' * 64);
    await tester.tap(submit);
    await tester.pumpAndSettle();
    expect(runtime.selected, (path, true, null, null));
    expect(find.text(strings.pluginDigestVerified), findsOneWidget);
    expect(
      find.byKey(const ValueKey('check-local-plugin-update')),
      findsNothing,
    );
    await tester.tap(find.text(strings.close));
    await tester.pumpAndSettle();
    await tester.tap(find.text(strings.cancel));
    await tester.pumpAndSettle();
    await reply;
  });

  for (final stored in [false, true]) {
    testWidgets(
      'macOS upgrade reuses the prior profile when Keychain read-back ${stored ? 'succeeds' : 'fails'}',
      (tester) async {
        mockKeyboardPresence(false);
        final locale = Locale(screenshotDirectory.isEmpty ? 'en' : 'zh');
        tester.binding.platformDispatcher.localeTestValue = locale;
        tester.view.devicePixelRatio = 1;
        tester.view.physicalSize = const Size(1160, 760);
        addTearDown(tester.binding.platformDispatcher.clearLocaleTestValue);
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);
        final strings = ClientStrings.resolve(locale);
        final runtime = TestServerRuntime()..passwordOnly = true;
        final profile = jsonEncode({'origin': runtime.origin});
        final storage = TestServerPreferences();
        await storage.setString('server.public-profile', profile);
        await storage.setString(
          'account.recent-id',
          '${runtime.digest}:test@example.net',
        );
        final messenger =
            TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
        const account = MethodChannel('app.ekdys/account');
        const traffic = {'uploaded': 0, 'downloaded': 0, 'elapsedMicros': 1};
        final calls = <String>[];
        var owner = 0;
        messenger.setMockMethodCallHandler(account, (call) async {
          calls.add(call.method);
          switch (call.method) {
            case 'canSetUpSession':
              return true;
            case 'signIn':
              final arguments = call.arguments as Map;
              expect(arguments['initialAccount'], 'test@example.net');
              expect(arguments['connectionSha256'], runtime.digest);
              expect(arguments['publicProfile'], profile);
              owner = arguments['attempt'] as int;
              return {'id': 'user:${'1' * 32}', 'traffic': traffic};
            case 'profile':
              return {
                'nickname': 'Sample',
                'mailbox': 'test@example.net',
                'pixels': null,
                'moderation': {
                  'avatar': 'none',
                  'nickname': 'none',
                  'avatarWait': 0,
                  'nicknameWait': 0,
                  'submission': null,
                },
                'traffic': traffic,
              };
            case 'verifySavedSession':
              expect(call.arguments, owner);
              return stored;
            default:
              return null;
          }
        });
        addTearDown(() => messenger.setMockMethodCallHandler(account, null));
        final frame = GlobalKey();
        await loadScreenshotFonts(tester);
        await tester.pumpWidget(
          RepaintBoundary(
            key: frame,
            child: EkdysClient(
              bridge: ClientBridge(connection: runtime),
              accountCapabilities: const {
                ...testAccountCapabilities,
                AccountCapability.sessionUpgrade,
              },
              accountStorage: storage,
              themes: await _chatScreenshotTheme(),
            ),
          ),
        );
        await tester.pumpAndSettle();
        expect(find.text(strings.accountUpgradeTitle), findsOneWidget);
        expect(find.text(runtime.origin), findsOneWidget);
        expect(calls, isNot(contains('signIn')));
        if (stored) {
          await captureWidgetScreenshot(tester, frame, 'macos-account-upgrade');
        }
        await tester.tap(find.text(strings.accountUpgradeLater));
        await tester.pumpAndSettle();
        expect(
          await storage.getString('account.macos-upgrade-deferred'),
          runtime.digest,
        );
        expect(storage.profile, profile);
        expect(calls, isNot(contains('signIn')));

        await tester.tap(find.byKey(const ValueKey('navigation-settings')));
        await tester.pumpAndSettle();
        final upgradeAction = find.byKey(
          const ValueKey('settings-account-upgrade'),
        );
        await tester.scrollUntilVisible(
          upgradeAction,
          150,
          scrollable: find.descendant(
            of: find.byKey(const ValueKey('settings-scroll')),
            matching: find.byType(Scrollable),
          ),
        );
        await tester.pumpAndSettle();
        if (stored) {
          await captureWidgetScreenshot(
            tester,
            frame,
            'macos-account-upgrade-settings',
          );
        }
        await tester.tap(upgradeAction);
        await tester.pumpAndSettle();
        await tester.tap(
          find.widgetWithText(FilledButton, strings.accountUpgradeContinue),
        );
        await tester.pumpAndSettle();
        expect(
          calls.where(
            (method) => method == 'signIn' || method == 'verifySavedSession',
          ),
          ['signIn', 'verifySavedSession'],
        );
        expect(
          await storage.getString('account.macos-upgrade-complete'),
          stored ? runtime.digest : null,
        );
        expect(storage.profile, profile);
        if (stored) {
          expect(find.text(strings.accountUpgradeComplete), findsOneWidget);
          await captureWidgetScreenshot(
            tester,
            frame,
            'macos-account-upgrade-complete',
          );
        } else {
          expect(find.text(strings.accountUpgradeComplete), findsNothing);
          expect(
            find.text(strings.accountSessionStorageUnavailable),
            findsOneWidget,
          );
        }
        await tester.pumpWidget(const SizedBox.shrink());
      },
    );
  }

  for (final administrator in [false, true]) {
    testWidgets(
      '${administrator ? 'Administrator' : 'Ordinary'} sign-in checks the selected account server',
      (tester) async {
        final s = ClientStrings.resolve(const Locale('en'));
        final runtime = TestServerRuntime()
          ..passwordOnly = true
          ..administrator = administrator;
        const profile = '{"origin":"https://localhost:59720"}';
        final storage = TestServerPreferences();
        if (administrator) {
          await storage.setString('server.public-profile', profile);
        }

        const account = MethodChannel('app.ekdys/account');
        final traySignIn = _mockTraySignIn(tester);
        final messenger =
            TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
        final signInRequests = <Map>[];
        messenger.setMockMethodCallHandler(account, (call) async {
          if (call.method == 'resumeAdministrator') return null;
          expect(call.method, administrator ? 'signInAdministrator' : 'signIn');
          signInRequests.add(call.arguments as Map);
          return null;
        });
        addTearDown(() => messenger.setMockMethodCallHandler(account, null));
        await tester.pumpWidget(
          EkdysClient(
            bridge: ClientBridge(connection: runtime),
            accountCapabilities: testAccountCapabilities,
            accountStorage: storage,
          ),
        );
        await tester.pumpAndSettle();

        Future<void> avatarSignIn() async {
          await tester.tap(find.byKey(const ValueKey('account-entry')));
          await tester.pumpAndSettle();
          expect(
            find.byKey(const ValueKey('account-details-switch')),
            findsNothing,
          );
          await tester.tap(find.byKey(const ValueKey('account-signIn')));
          await tester.pump();
        }

        runtime.errorCode = 'peer_transport_failed';
        if (!administrator) {
          runtime.errorCode = null;
          await avatarSignIn();
          await tester.pumpAndSettle();
          final import = find.byKey(const ValueKey('account-profile-import'));
          final target = tester.widget<FileDropTarget>(
            find.descendant(of: import, matching: find.byType(FileDropTarget)),
          );
          final drop = target.onDropped(
            DroppedFile.bytes(utf8.encode(profile)),
          );
          await tester.pumpAndSettle();
          // Import checks the public file locally. The live check starts after save.
          runtime.beforeCheck = () async {
            throw const CliOperationError('peer_transport_failed');
          };
          await tester.tap(find.byKey(const ValueKey('server-confirm-import')));
          await tester.pumpAndSettle();
          await drop;
          runtime.beforeCheck = null;
        } else {
          await avatarSignIn();
          await tester.pumpAndSettle();
        }
        expect(signInRequests, isEmpty);
        expect(runtime.checks, [null, runtime.origin]);
        expect(storage.profile, profile);
        expect(find.text(s.serverCheckFailed), findsOneWidget);
        await tester.tap(
          find.descendant(
            of: find.byType(AlertDialog),
            matching: find.text(s.close),
          ),
        );
        await tester.pumpAndSettle();

        final response = Completer<void>();
        runtime
          ..errorCode = null
          ..beforeCheck = () => response.future;
        await traySignIn();
        await tester.pump(const Duration(milliseconds: 300));
        expect(
          find.text(s.serverStatusLabel(ServerStatus.checking)),
          findsOneWidget,
        );
        expect(signInRequests, isEmpty);
        await tester.tap(find.text(s.cancel));
        await tester.pumpAndSettle();
        response.complete();
        await tester.pumpAndSettle();
        expect(signInRequests, isEmpty);

        runtime.beforeCheck = null;
        await avatarSignIn();
        await tester.pumpAndSettle();
        expect(runtime.checks, [null, ...List.filled(3, runtime.origin)]);
        expect(signInRequests.single['connectionSha256'], runtime.digest);
        expect(signInRequests.single['publicProfile'], profile);
        expect(signInRequests.single['password'], s.signInLabels['password']);
        await tester.pumpWidget(const SizedBox.shrink());
      },
    );
  }

  testWidgets(
    'the pinned server opens a single form with a same-host administrator route',
    (tester) async {
      final runtime = TestServerBundleRuntime()
        ..services = {
          'registration': {
            'fields': {
              'registration_authority': '1' * 64,
              'registration_port': '59721',
            },
            'connectionSha256': '5' * 64,
            'mailConfigured': true,
            'approvalRequired': true,
          },
          'administrator': {
            'fields': {
              'origin': 'https://localhost:59723',
              'account_authority': '3' * 64,
              'account_role': 'administrator',
            },
            'connectionSha256': '3' * 64,
            'selectors': ['4' * 64],
          },
        };
      final storage = TestServerPreferences();
      const account = MethodChannel('app.ekdys/account');
      final traySignIn = _mockTraySignIn(tester);
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final requests = <MethodCall>[];
      final bundle = jsonEncode({
        'formatVersion': 1,
        'account': {
          'origin': 'https://localhost:59720',
          'certificate': 'a' * 64,
          'account_authority': '1' * 64,
          'account_deployment': 'd' * 64,
        },
      });
      await storage.setString('server.public-profile', bundle);
      messenger.setMockMethodCallHandler(account, (call) async {
        if (call.method == 'resume') return null;
        requests.add(call);
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(account, null));
      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(connection: runtime),
          accountCapabilities: testAccountCapabilities,
          accountStorage: storage,
        ),
      );
      await tester.pumpAndSettle();

      Future<void> openSignIn() async {
        await traySignIn();
        await tester.pumpAndSettle();
      }

      await openSignIn();
      expect(find.byKey(const ValueKey('sign-in-entry-account')), findsNothing);
      expect(
        find.byKey(const ValueKey('sign-in-entry-administrator')),
        findsNothing,
      );
      expect(storage.profile, bundle);
      expect(
        runtime.checks.whereType<String>().last,
        'https://localhost:59720',
      );
      expect(requests.single.method, 'signIn');
      final arguments = requests.single.arguments as Map;
      expect(arguments['connectionSha256'], '5' * 64);
      expect(arguments['emailLabels'], isA<Map>());
      expect(arguments['mailConfigured'], isTrue);
      expect(arguments['approvalRequired'], isTrue);
      final management = arguments['management'] as Map;
      expect(management['selectors'], ['4' * 64]);
      expect(management.containsKey('label'), isFalse);
      expect(management['digest'], '3' * 64);
      expect(
        jsonDecode(management['profile'] as String)['account_role'],
        'administrator',
      );
      runtime.services = {
        ...runtime.services,
        'registration': {
          'fields': {
            'registration_authority': '1' * 64,
            'registration_port': '59721',
          },
          'connectionSha256': '5' * 64,
          'mailConfigured': false,
          'approvalRequired': false,
        },
      };
      await openSignIn();
      expect(requests.last.arguments['mailConfigured'], isFalse);
      expect(requests.last.arguments['approvalRequired'], isFalse);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'administrator pending count reaches account and server settings',
    (tester) async {
      tester.view.physicalSize = const Size(1200, 800);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final runtime = TestServerRuntime()
        ..passwordOnly = true
        ..administrator = true;
      final storage = TestServerPreferences();
      await storage.setString(
        'server.public-profile',
        jsonEncode({
          'origin': runtime.origin,
          'account_role': 'administrator',
          'account_authority': '1' * 64,
          'account_deployment': '2' * 64,
        }),
      );
      final bridge = ClientBridge(connection: runtime);
      const channel = MethodChannel('app.ekdys/account');
      const desktop = MethodChannel('app.ekdys/desktop');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final restoring = Completer<void>();
      messenger.setMockMethodCallHandler(
        desktop,
        (call) async => call.method == 'configure' ? true : null,
      );
      addTearDown(() => messenger.setMockMethodCallHandler(desktop, null));
      var pending = 2;
      var reads = 0;
      var avatars = ['a' * 32];
      final notifications = <MethodCall>[];
      const notificationChannel = MethodChannel('app.ekdys/client');
      messenger.setMockMethodCallHandler(notificationChannel, (call) async {
        notifications.add(call);
        return switch (call.method) {
          'notificationPermission' || 'showClientNotification' => true,
          _ => null,
        };
      });
      addTearDown(
        () => messenger.setMockMethodCallHandler(notificationChannel, null),
      );
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'resumeAdministrator') {
          await restoring.future;
          return {
            'id': 'user:${'a' * 32}',
            'role': 'administrator',
            'status': {
              'state': 'stopped',
              'generation': 1,
              'plugins': null,
              'packageSelection': null,
              'resources': null,
              'registrationApprovals': true,
              'userDirectory': true,
              'maintenancePending': true,
            },
          };
        }
        if (call.method == 'manageAdministrator') {
          final action = call.arguments['action'] as Map;
          if (action['profile-moderation'] != null) {
            expectSync(action['profile-moderation'], {'operation': 'pending'});
            return {'submissions': avatars};
          }
          expectSync(action['registration'], {
            'operation': 'get-pending-count',
          });
          reads++;
          return {'state': 'pending-count', 'pending': pending};
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      await tester.pumpWidget(
        EkdysClient(
          bridge: bridge,
          accountCapabilities: testAccountCapabilities,
          accountStorage: storage,
        ),
      );
      await tester.pumpAndSettle();
      final strings = ClientStrings.resolve(const Locale('en'));
      Future<void> signOutFromTray(String user) async {
        unawaited(
          messenger.handlePlatformMessage(
            desktop.name,
            const StandardMethodCodec().encodeMethodCall(
              MethodCall('restoreAction', [
                'signOut',
                [user, runtime.digest],
              ]),
            ),
            (_) {},
          ),
        );
        await tester.pumpAndSettle();
      }

      final dialog = find.byType(AlertDialog);
      await signOutFromTray('user:${'b' * 32}');
      expect(dialog, findsNothing);
      restoring.complete();
      await tester.pumpAndSettle();
      expect(dialog, findsNothing);
      await signOutFromTray('user:${'a' * 32}');
      expect(dialog, findsOneWidget);
      await tester.tap(
        find.descendant(of: dialog, matching: find.text(strings.cancel)),
      );
      await tester.pumpAndSettle();
      expect(bridge.account?.administrator, isTrue);
      await tester.pump();
      await tester.pumpAndSettle();
      expect(reads, 1);
      expect(find.text(strings.avatarReviewNotice), findsOneWidget);
      final account = find.byKey(const ValueKey('account-entry'));
      final settings = find.byKey(const ValueKey('navigation-settings'));
      expect(
        find.descendant(of: account, matching: find.text('4')),
        findsOneWidget,
      );
      expect(
        find.descendant(of: settings, matching: find.text('2')),
        findsOneWidget,
      );
      expect(
        notifications
            .where((call) => call.method == 'showClientNotification')
            .map((call) => call.arguments),
        [
          [
            'registration',
            strings.registrationApplications,
            strings.registrationNotificationPrompt,
          ],
          ['avatarReview', strings.avatarReview, strings.avatarReviewNotice],
        ],
      );
      expect(find.text(strings.registrationNotificationPrompt), findsNothing);
      await tester.tap(settings);
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('settings-background-announcements')),
        findsNothing,
      );
      final configure = find.byKey(const ValueKey('server-settings'));
      await tester.ensureVisible(configure);
      await tester.tap(configure);
      await tester.pumpAndSettle();
      final applications = find.byKey(
        const ValueKey('server-settings-registrations'),
      );
      expect(
        find.descendant(of: applications, matching: find.text('2')),
        findsOneWidget,
      );
      pending = 0;
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(reads, 2);
      expect(applications, findsNothing);
      expect(notifications.last.method, 'clearClientNotification');
      expect(notifications.last.arguments, 'registration');
      final avatarNotices = notifications.where(
        (call) =>
            call.method == 'showClientNotification' &&
            (call.arguments as List).first == 'avatarReview',
      );
      expect(avatarNotices, hasLength(1));
      avatars = ['b' * 32];
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(avatarNotices, hasLength(2));
      avatars = [];
      await tester.pump(const Duration(seconds: 30));
      await tester.pumpAndSettle();
      expect(
        (bridge.account!.management?.pendingAvatarSubmissions ??
            const <String>{}),
        isEmpty,
      );
      expect(notifications.last.method, 'clearClientNotification');
      expect(notifications.last.arguments, 'avatarReview');
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'signing in after a profile import reopens the selected server workspace',
    (tester) async {
      const profile = '{"origin":"https://localhost:59720"}';
      const id = 'user:1234567890abcdef1234567890abcdef';
      const traffic = {'uploaded': 10, 'downloaded': 30, 'elapsedMicros': 1000};
      final runtime = TestServerRuntime(pluginDirectory: '/fixture/plugins')
        ..passwordOnly = true
        ..capabilities = {'widget.echo'};
      final bridge = ClientBridge(connection: runtime);
      final plugin = InstalledPlugin(
        'dev.test.chat',
        '0.1.1',
        'b' * 64,
        true,
        serverConnection: true,
      );
      bridge.library.items = [plugin];
      bridge
        ..status = BridgeStatus.active
        ..plugin = plugin.name
        ..view = PluginView(
          1,
          'Chat service is offline',
          const [],
          conversation: true,
          navigation: PluginWorkspaceNavigation(
            'conversations',
            'Conversations',
            'No conversations',
            null,
            const [],
          ),
        );
      const account = MethodChannel('app.ekdys/account');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      const desktop = MethodChannel('app.ekdys/desktop');
      messenger.setMockMethodCallHandler(desktop, (call) async {
        if (call.method == 'configure') return true;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(desktop, null));
      final operations = <String>[];
      final strings = ClientStrings.resolve(const Locale('en'));
      const device = MethodChannel('app.ekdys/device');
      const notification = 'client.notification.show';
      final delivery = <String>[];
      messenger.setMockMethodCallHandler(device, (call) async {
        delivery.add(call.method);
        if (call.method == 'available') return call.arguments == notification;
        expectSync(call.arguments['passive'], isTrue);
        expectSync(call.arguments['capability'], notification);
        if (call.method == 'authorize') return {'status': 'authorized'};
        if (call.method == 'perform') {
          expectSync(call.arguments['notification'], [
            strings.pluginNotificationTitle,
            strings.pluginNotificationPrompt,
          ]);
          return {'status': 'ok'};
        }
        throw StateError(call.method);
      });
      addTearDown(() => messenger.setMockMethodCallHandler(device, null));
      Map<String, Object> chatView({bool notify = false}) => {
        'text': 'Signed-in chat directory',
        'actions': [
          if (notify)
            {'id': 'notify', 'label': 'New message', 'device': notification},
        ],
        'layout': 'conversation',
        'syncAction': 'sync',
        if (notify) 'notificationAction': 'notify',
        'navigation': {
          'id': 'conversations',
          'label': 'Conversations',
          'emptyText': 'No conversations',
          'selected': null,
          'items': [],
        },
      };
      var denied = true;
      messenger.setMockMethodCallHandler(account, (call) async {
        switch (call.method) {
          case 'signIn':
            expect(call.arguments['pluginLibrary'], '/fixture/plugins');
            expect(call.arguments['publicProfile'], profile);
            return {'id': id, 'traffic': traffic};
          case 'profile':
            return {
              'nickname': 'Sample',
              'mailbox': 'member@example.test',
              'moderation': {
                'avatar': 'none',
                'nickname': 'none',
                'avatarWait': 0,
                'nicknameWait': 0,
                'submission': null,
              },
              'pixels': null,
              'traffic': traffic,
            };
          case 'announcement':
          case 'cancel':
          case 'resume':
            return null;
          case 'workspace':
            final requested = call.arguments['request'] as Map;
            final operation = requested['operation'] as String;
            if (operation == 'presence') {
              return jsonEncode({
                'status': 'presence',
                'listing': {
                  'visible': requested['platform'] != null,
                  'devices': [],
                },
              });
            }
            operations.add(operation);
            if (operation == 'close') {
              return jsonEncode({
                'sequence': 3,
                'widgetId': 1,
                'status': 'closed',
              });
            }
            if (operation == 'open') {
              expect(requested['sha256'], plugin.sha256);
              return jsonEncode({
                'sequence': 1,
                'widgetId': 1,
                'status': 'consent',
                'plugin': plugin.name,
                'confirmationSeconds': 60,
                'lifetimeSeconds': 1800,
                'permissions': [
                  {
                    'capability': 'client.account.invoke',
                    'scope': 'self',
                    'purpose': 'Connect',
                    'required': false,
                  },
                  {
                    'capability': 'client.background.run',
                    'scope': 'self',
                    'purpose': 'Sync messages in the tray',
                    'required': false,
                  },
                  {
                    'capability': notification,
                    'scope': 'self',
                    'purpose': 'New messages',
                    'required': false,
                  },
                ],
              });
            }
            if (operation == 'consent') {
              expectSync(requested['selected'], [
                'client.account.invoke',
                'client.background.run',
                notification,
              ]);
              return jsonEncode({
                'sequence': 2,
                'widgetId': 1,
                'status': 'view',
                'revision': 1,
                'pluginConnection': denied
                    ? {'reason': 'package_not_selected'}
                    : {'traffic': traffic, 'background': true},
                'view': !denied
                    ? chatView()
                    : {
                        'text': denied
                            ? 'Chat service is offline'
                            : 'Signed-in chat directory',
                        'actions': [],
                        if (denied) 'layout': 'conversation',
                        if (denied)
                          'navigation': {
                            'id': 'conversations',
                            'label': 'Conversations',
                            'emptyText': 'No conversations',
                            'selected': null,
                            'items': [],
                          },
                      },
              });
            }
            if (operation == 'action') {
              const requestId = '1234567890abcdef1234567890abcdef';
              final action = requested['action'];
              expectSync(requested['background'], isTrue);
              if (action == 'sync') {
                expectSync(requested['revision'], 1);
                return jsonEncode({
                  'sequence': 3,
                  'status': 'view',
                  'widgetId': 1,
                  'revision': 2,
                  'pluginConnection': {'traffic': null, 'background': true},
                  'view': chatView(notify: true),
                });
              }
              expectSync(action, 'notify');
              expectSync(requested['revision'], 2);
              final reply = requested['device'] as Map?;
              return jsonEncode(switch (reply?['result']['status']) {
                null => {
                  'sequence': 4,
                  'status': 'device_request',
                  'widgetId': 1,
                  'revision': 2,
                  'timeoutMs': 1000,
                  'request': requestId,
                  'capability': notification,
                },
                'authorized' => {
                  'sequence': 5,
                  'status': 'device_ready',
                  'widgetId': 1,
                  'revision': 2,
                  'timeoutMs': 1000,
                  'request': requestId,
                },
                'ok' => {
                  'sequence': 6,
                  'status': 'view',
                  'widgetId': 1,
                  'revision': 3,
                  'pluginConnection': {'traffic': null, 'background': true},
                  'view': chatView(),
                },
                final status => throw StateError('$status'),
              });
            }
            return null;
          default:
            throw StateError(call.method);
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(account, null));
      await tester.pumpWidget(
        EkdysClient(
          bridge: bridge,
          accountCapabilities: {
            ...testAccountCapabilities,
            AccountCapability.traySync,
          },
          accountStorage: TestServerPreferences(),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-account-setup')));
      await tester.pumpAndSettle();
      final import = find.byKey(const ValueKey('account-profile-import'));
      final target = tester.widget<FileDropTarget>(
        find.descendant(of: import, matching: find.byType(FileDropTarget)),
      );
      final dropping = target.onDropped(
        DroppedFile.bytes(utf8.encode(profile)),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('server-confirm-import')));
      await tester.pumpAndSettle();
      await dropping;
      expect(runtime.checks, [null, runtime.origin]);
      expect(bridge.status, BridgeStatus.consent, reason: bridge.error);
      await tester.pumpAndSettle();
      expect(operations, ['open']);
      expect(bridge.busy, isFalse);
      await tester.tap(find.byKey(const ValueKey('permissions-select-all')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('allow-session')));
      await tester.pumpAndSettle();
      expect(operations, ['open', 'consent']);
      expect(bridge.pluginConnected, isFalse);
      expect(
        bridge.pluginConnectionIssue,
        PluginConnectionIssue.packageNotSelected,
      );
      expect(find.text(strings.pluginPackageNotSelected), findsOneWidget);
      denied = false;
      await tester.tap(find.byKey(const ValueKey('plugin-account-setup')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('permissions-select-all')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('allow-session')));
      await tester.pumpAndSettle();
      expect(operations, ['open', 'consent', 'close', 'open', 'consent']);
      expect(bridge.pluginConnected, isTrue);
      expect(bridge.pluginConnectionIssue, isNull);
      expect(find.text('Signed-in chat directory'), findsOneWidget);
      final session = bridge.account!.session;
      final generation = bridge.widgetGeneration;
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      await tester.pump(const Duration(seconds: 29));
      expect(bridge.usesAccount, isTrue);
      expect(bridge.canSyncInTray, isTrue);
      expect(delivery, isEmpty);
      await tester.pump(const Duration(seconds: 1));
      await tester.pump();
      expect(
        delivery,
        ['available', 'authorize', 'perform'],
        reason:
            'operations: $operations, revision: ${bridge.view?.revision}, '
            'busy: ${bridge.busy}, error: ${bridge.error}',
      );
      expect(bridge.view!.notificationAction, isNull);
      expect(bridge.view!.revision, 3);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pump();
      expect(bridge.account!.session, session);
      expect(bridge.widgetGeneration, generation);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
      await messenger.handlePlatformMessage(
        desktop.name,
        desktop.codec.encodeMethodCall(
          const MethodCall('trayAvailabilityChanged', false),
        ),
        null,
      );
      await tester.pump(const Duration(minutes: 1));
      expect(bridge.usesAccount, isFalse);
      expect(bridge.account!.session, isNull);
      expect(delivery, ['available', 'authorize', 'perform']);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
      tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'switching accounts keeps the prior login and checks the saved target',
    (tester) async {
      const ordinary = 'user:11111111111111111111111111111111';
      const admin = 'user:22222222222222222222222222222222';
      const ordinaryOrigin = 'https://localhost:59720';
      const adminOrigin = 'https://localhost:59721';
      const ordinaryProfile = '{"origin":"$ordinaryOrigin"}';
      const adminProfile = '{"origin":"$adminOrigin"}';
      final runtime = TestServerRuntime()..passwordOnly = true;
      final storage = TestServerPreferences();
      await storage.setString('server.public-profile', ordinaryProfile);
      await storage.setStringList('account.recent-logins', [
        jsonEncode({
          'account': admin,
          'loginName': 'admin@example.test',
          'origin': adminOrigin,
          'administrator': true,
          'digest': 'b' * 64,
          'profile': adminProfile,
        }),
        jsonEncode({
          'account': 'user:${'3' * 32}',
          'loginName': 'old@example.test',
          'origin': adminOrigin,
          'administrator': true,
          'digest': 'b' * 64,
          'profile': adminProfile,
        }),
      ]);
      const account = MethodChannel('app.ekdys/account');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final requests = <String>[];
      const sample = {'uploaded': 1, 'downloaded': 1, 'elapsedMicros': 1};
      Map<String, Object> ordinaryReceipt() => {
        'id': ordinary,
        'traffic': sample,
      };
      const administratorStatus = {
        'state': 'stopped',
        'generation': 0,
        'plugins': null,
        'resources': null,
        'packageSelection': null,
      };
      messenger.setMockMethodCallHandler(account, (call) async {
        if (call.method == 'announcement') return null;
        if (call.method == 'workspace') {
          expect(call.arguments['request']['operation'], 'presence');
          return jsonEncode({
            'status': 'rejected',
            'code': 'account_presence_unavailable',
          });
        }
        requests.add(call.method);
        switch (call.method) {
          case 'resume':
            return ordinaryReceipt();
          case 'profile':
            return {
              'nickname': '',
              'mailbox': 'member@example.test',
              'moderation': {
                'avatar': 'none',
                'nickname': 'none',
                'avatarWait': 0,
                'nicknameWait': 0,
                'submission': null,
              },
              'pixels': null,
              'traffic': sample,
            };
          case 'forgetRecentLogin':
            expect(call.arguments['id'], 'user:${'3' * 32}');
            expect(call.arguments['digest'], 'b' * 64);
            return null;
          case 'cancel':
            return null;
          case 'signInAdministrator':
            expect(runtime.checks.last, adminOrigin);
            expect(call.arguments['initialAccount'], 'admin@example.test');
            expect(call.arguments['publicProfile'], adminProfile);
            expect(call.arguments['switchFrom'], isA<int>());
            expect(call.arguments['restoreUser'], admin);
            return {
              'id': admin,
              'role': 'administrator',
              'status': administratorStatus,
            };
          case 'manageAdministrator':
            expect(call.arguments['action'], 'status');
            return administratorStatus;
          case 'signIn':
            expect(runtime.checks.last, ordinaryOrigin);
            expect(call.arguments['initialAccount'], ordinary);
            expect(call.arguments['publicProfile'], ordinaryProfile);
            expect(call.arguments['switchFrom'], isA<int>());
            expect(call.arguments['restoreUser'], ordinary);
            return ordinaryReceipt();
          default:
            fail('Unexpected account method ${call.method}');
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(account, null));

      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(connection: runtime),
          accountCapabilities: testAccountCapabilities,
          accountStorage: storage,
        ),
      );
      await tester.pumpAndSettle();
      Future<void> tap(Finder target) async {
        await tester.tap(target);
        await tester.pumpAndSettle();
      }

      Future<void> chooseAccount() async {
        await tap(find.byKey(const ValueKey('account-entry')));
        expect(
          find.byKey(const ValueKey('account-user-details')),
          findsNothing,
        );
        final switchAccount = find.byKey(
          const ValueKey('account-details-switch'),
        );
        final signOut = find.byKey(const ValueKey('account-details-sign-out'));
        expect(
          tester.getRect(switchAccount).bottom,
          lessThan(tester.getRect(signOut).top),
        );
        await tap(switchAccount);
      }

      await chooseAccount();
      final currentRow = find.widgetWithText(ListTile, ordinary);
      final currentTile = tester.widget<ListTile>(currentRow);
      expect(currentTile.selected, isTrue);
      expect(currentTile.onTap, isNull);
      expect(find.textContaining('Current account'), findsOneWidget);
      final oldAccount = find.widgetWithText(ListTile, 'old@example.test');
      final remove = find.descendant(
        of: oldAccount,
        matching: find.byTooltip('Remove from list'),
      );
      void expectAlignedAccountIcons() {
        final currentIcon = find.descendant(
          of: currentRow,
          matching: find.byIcon(Icons.check_circle_outline),
        );
        final currentAvatar = find.descendant(
          of: currentRow,
          matching: find.byIcon(Icons.person_outline),
        );
        final currentLabel = find.descendant(
          of: currentRow,
          matching: find.text(ordinary),
        );
        final removeIcon = find.descendant(
          of: oldAccount,
          matching: find.byIcon(Icons.remove_circle_outline),
        );
        expect(
          tester.getCenter(currentIcon).dx,
          closeTo(tester.getCenter(removeIcon).dx, 0.5),
        );
        expect(tester.getSize(removeIcon), tester.getSize(currentIcon));
        for (final action in [
          find.byIcon(Icons.person_add_outlined),
          find.byIcon(Icons.file_open_outlined),
        ]) {
          expect(
            tester.getCenter(action).dx,
            closeTo(tester.getCenter(currentAvatar).dx, 0.5),
          );
        }
        expect(
          tester.getTopLeft(find.text('Use another account')).dx,
          closeTo(tester.getTopLeft(currentLabel).dx, 0.5),
        );
        expect(
          tester.getCenter(currentIcon).dy,
          closeTo(tester.getCenter(currentAvatar).dy, 0.5),
        );
      }

      expectAlignedAccountIcons();
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 630);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      await tester.pumpAndSettle();
      expectAlignedAccountIcons();
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      await tester.pumpAndSettle();
      await tap(remove);
      await tap(find.widgetWithText(FilledButton, 'Remove'));
      expect(oldAccount, findsNothing);
      await tap(find.text('Cancel'));
      expect(requests, ['resume', 'profile', 'forgetRecentLogin']);

      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(360, 630);
      await tester.pumpAndSettle();
      await tap(find.byKey(const ValueKey('account-entry')));
      expect(find.byKey(const ValueKey('account-signOut')), findsOneWidget);
      await tap(find.byKey(const ValueKey('account-user-details')));
      expect(
        find.byKey(const ValueKey('account-details-switch')),
        findsOneWidget,
      );
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
      await tester.pumpAndSettle();

      await chooseAccount();
      runtime
        ..origin = adminOrigin
        ..digest = 'b' * 64
        ..administrator = true;
      expect(oldAccount, findsNothing);
      await tap(find.text('admin@example.test'));
      expect(storage.profile, adminProfile);
      expect(requests, [
        'resume',
        'profile',
        'forgetRecentLogin',
        'signInAdministrator',
      ]);

      await tap(find.byKey(const ValueKey('account-entry')));
      final manage = find.byKey(const ValueKey('account-server-management'));
      final users = find.byKey(const ValueKey('open-serverUsers'));
      await tester.ensureVisible(manage);
      await tap(manage);
      await tester.ensureVisible(users);
      await tap(users);
      expect(
        find.byKey(const ValueKey('breadcrumb-serverManagement')),
        findsOneWidget,
      );
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(users, findsOneWidget);
      await tester.binding.handlePopRoute();
      await tester.pumpAndSettle();
      expect(manage, findsOneWidget);
      expect(requests.skip(4), ['manageAdministrator', 'manageAdministrator']);

      final beforeSwitch = requests.length;
      await chooseAccount();
      runtime
        ..origin = ordinaryOrigin
        ..digest = 'a' * 64
        ..administrator = false;
      await tap(find.text(ordinary));
      expect(storage.profile, ordinaryProfile);
      expect(requests.skip(beforeSwitch), ['signIn', 'profile']);
      expect(manage, findsNothing);

      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('settings opens the official repository and reports a refusal', (
    tester,
  ) async {
    const launcher = MethodChannel('plugins.flutter.io/url_launcher');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    var opened = 0;
    messenger.setMockMethodCallHandler(launcher, (call) async {
      expect(call.method, 'launch');
      expect(call.arguments['url'], 'https://github.com/verloren-droom/Ekdys');
      expect(call.arguments['useWebView'], isFalse);
      expect(call.arguments['useSafariVC'], isFalse);
      return ++opened == 1;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(launcher, null));
    await tester.pumpWidget(EkdysClient(bridge: ClientBridge()));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('navigation-settings')));
    await tester.pumpAndSettle();
    final repository = find.byKey(const ValueKey('open-source-repository'));
    await tester.ensureVisible(repository);
    await tester.pumpAndSettle();
    await tester.tap(repository);
    await tester.pumpAndSettle();
    expect(opened, 1);
    expect(find.byType(SnackBar), findsNothing);
    await tester.tap(repository);
    await tester.pumpAndSettle();
    expect(opened, 2);
    expect(find.text('Could not open the source repository.'), findsOneWidget);
  });

  testWidgets(
    'network installation shows real download progress at both widths',
    (tester) async {
      final capturing = screenshotDirectory.isNotEmpty;
      final strings = ClientStrings.resolve(Locale(capturing ? 'zh' : 'en'));
      await loadScreenshotFonts(tester);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      tester.view.devicePixelRatio = 1;
      const url = 'https://plugins.example.org/chat-client-v1.0.0.tar.gz';
      for (final width in [390.0, 1024.0]) {
        tester.view.physicalSize = Size(width, 640);
        final runtime = _InstallConnection()..finishInstall = Completer<void>();
        final library = PluginLibrary(runtime);
        final frame = GlobalKey();
        await tester.pumpWidget(
          MaterialApp(
            theme: clientTheme(
              Brightness.light,
              ThemeDocument.read({
                'name': 'Preview',
                'fontFamily': capturing ? 'Preview' : null,
              }),
            ),
            builder: (context, child) =>
                RepaintBoundary(key: frame, child: child!),
            home: Builder(
              builder: (context) => Scaffold(
                body: Center(
                  child: TextButton(
                    onPressed: () => showDialog<void>(
                      context: context,
                      builder: (_) =>
                          AddPluginDialog(library: library, strings: strings),
                    ),
                    child: Text(strings.addPlugin),
                  ),
                ),
              ),
            ),
          ),
        );
        await tester.tap(find.text(strings.addPlugin));
        await tester.pumpAndSettle();
        expect(find.byType(SegmentedButton<bool>), findsOneWidget);
        await tester.tap(find.text(strings.networkPlugin));
        await tester.pumpAndSettle();
        final submit = find.byKey(const ValueKey('submit-add-plugin'));
        expect(tester.widget<FilledButton>(submit).onPressed, isNull);
        await tester.enterText(
          find.byKey(const ValueKey('plugin-input-url')),
          url,
        );
        await tester.pump();
        expect(tester.widget<FilledButton>(submit).onPressed, isNotNull);
        await tester.tap(submit);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 250));
        expect(runtime.networkRequest, {'url': url});
        runtime.reportProgress!((
          stage: PluginStage.manifest,
          received: 29,
          total: 100,
        ));
        await tester.pump();
        expect(find.text('29%'), findsOneWidget);
        runtime.reportProgress!((
          stage: PluginStage.archive,
          received: 5 * 1024 * 1024,
          total: 8 * 1024 * 1024,
        ));
        await tester.pump();
        expect(find.text('62%'), findsOneWidget);
        expect(find.text('5 MiB / 8 MiB'), findsOneWidget);
        expect(
          tester
              .widget<LinearProgressIndicator>(
                find.byType(LinearProgressIndicator),
              )
              .value,
          .625,
        );
        await captureWidgetScreenshot(
          tester,
          frame,
          width < 500 ? 'plugin-download-mobile' : 'plugin-download-desktop',
        );
        runtime.reportProgress!((
          stage: PluginStage.verifying,
          received: null,
          total: null,
        ));
        await tester.pump();
        expect(find.text('62%'), findsNothing);
        expect(
          find.text(strings.pluginProgressLabel(PluginStage.verifying)),
          findsOneWidget,
        );
        runtime.finishInstall!.complete();
        await tester.pumpAndSettle();
        expect(find.byType(AddPluginDialog), findsNothing);
        await tester.pumpWidget(const SizedBox.shrink());
        await tester.pumpAndSettle();
        library.dispose();
      }
    },
  );

  for (final scenario in ['selected', 'rejected', 'closed']) {
    testWidgets('a failed input release after plugin selection ($scenario)', (
      tester,
    ) async {
      const platform = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final release = Completer<void>();
      final releases = <int>[];
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'pluginDirectorySelection') return 'scoped';
        if (call.method == 'readPluginInput') return Uint8List(3);
        expect(call.method, 'releasePluginInput');
        releases.add(call.arguments as int);
        await release.future;
        throw PlatformException(code: 'release_failed');
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      final runtime = _InstallConnection();
      if (scenario == 'rejected') {
        runtime.localSelectionError = 'package_archive_reference_mismatch';
      }
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: AddPluginDialog(
            library: library,
            strings: strings,
            selection: localPluginFiles('fixture.tgz', {
              'pluginInput': 37,
              'archiveBytes': 3,
            }),
          ),
        ),
      );
      await tester.pump();
      expect(runtime.operations, ['plugin_select_archive']);
      expect(releases, [37]);
      if (scenario == 'closed') {
        await tester.pumpWidget(const SizedBox.shrink());
      }
      release.complete();
      await tester.pumpAndSettle();
      expect(
        tester.takeException(),
        isA<StateError>().having(
          (error) => error.message,
          'code',
          'plugin_input_release_failed',
        ),
      );
      if (scenario != 'closed') {
        final code = runtime.localSelectionError ?? 'package_unreadable';
        expect(find.text(strings.pluginLibraryError(code)), findsOneWidget);
        expect(find.text('Chat'), findsNothing);
        await tester.pumpWidget(const SizedBox.shrink());
      }
      expect(releases, [37]);
      expect(runtime.operations, [
        'plugin_select_archive',
        if (scenario != 'rejected') 'plugin_discard_selection',
      ]);
      expect(runtime.discardedSelection, scenario == 'rejected' ? null : 1);
    });
  }

  testWidgets('a rejected install releases its unconsumed CLI selection', (
    tester,
  ) async {
    final runtime = _InstallConnection();
    final library = PluginLibrary(runtime);
    addTearDown(runtime.dispose);
    addTearDown(library.dispose);
    final strings = ClientStrings.resolve(const Locale('en'));
    await tester.pumpWidget(
      MaterialApp(
        home: AddPluginDialog(
          library: library,
          strings: strings,
          selection: localPluginPath('/fixture', directory: true),
        ),
      ),
    );
    await tester.pumpAndSettle();
    expect(runtime.operations, ['plugin_select_local']);
    library.busy = true;
    await tester.tap(find.byKey(const ValueKey('submit-add-plugin')));
    await tester.pumpAndSettle();
    expect(
      find.text(strings.pluginLibraryError('plugin_library_busy')),
      findsOneWidget,
    );
    expect(runtime.operations, [
      'plugin_select_local',
      'plugin_discard_selection',
    ]);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(runtime.discardedSelection, 1);
  });

  testWidgets(
    'closing a selected package reports a failed discard without exposing private details',
    (tester) async {
      final runtime = _InstallConnection()..failDiscard = true;
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: AddPluginDialog(
            library: library,
            strings: ClientStrings.resolve(const Locale('en')),
            selection: localPluginPath('/fixture', directory: true),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(runtime.operations, ['plugin_select_local']);
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();
      expect(runtime.discardedSelection, 1);
      expect(
        tester.takeException(),
        isA<StateError>().having(
          (error) => error.message,
          'code',
          'plugin_selection_discard_failed',
        ),
      );
    },
  );

  testWidgets(
    'cancelling a large plugin import revokes its reader and drops late bytes',
    (tester) async {
      const channel = MethodChannel('app.ekdys/client');
      const total = 2 * pluginTransferBytes;
      final pending = Completer<Uint8List>();
      final released = <Object?>[];
      final reads = <Object?>[];
      final messenger = tester.binding.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(channel, (call) async {
        switch (call.method) {
          case 'pluginDirectorySelection':
            return 'folder';
          case 'releasePluginInput':
            released.add(call.arguments);
            return null;
          case 'readPluginInput':
            reads.add(call.arguments);
            return reads.length == 1
                ? Uint8List(pluginTransferBytes)
                : pending.future;
          default:
            throw MissingPluginException();
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final runtime = _InstallConnection();
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (context) => Scaffold(
              body: TextButton(
                onPressed: () => showDialog<void>(
                  context: context,
                  builder: (_) => AddPluginDialog(
                    library: library,
                    strings: strings,
                    selection: localPluginFiles('fixture.tgz', {
                      'pluginInput': 37,
                      'archiveBytes': total,
                    }),
                  ),
                ),
                child: const Text('Open installation'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('Open installation'));
      await tester.pumpAndSettle();
      expect(find.text('50%'), findsOneWidget);
      expect(
        find.text(
          '${strings.storageSize(pluginTransferBytes)} / ${strings.storageSize(total)}',
        ),
        findsOneWidget,
      );
      expect(reads, [
        [37, -1, total, 0, pluginTransferBytes],
        [37, -1, total, pluginTransferBytes, pluginTransferBytes],
      ]);
      await tester.tap(find.text(strings.cancel));
      await tester.pump();
      expect(released, [37]);
      pending.complete(Uint8List(pluginTransferBytes));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      expect(find.byType(AddPluginDialog), findsNothing);
      expect(find.byType(AlertDialog), findsNothing);
      expect(released, [37]);
      expect(runtime.archiveBody, hasLength(1));
      expect(runtime.operations, ['plugin_select_archive']);
    },
  );

  testWidgets(
    'closing a picker cancels its own request and releases any late grant',
    (tester) async {
      const platform = MethodChannel('app.ekdys/client');
      final messenger = tester.binding.defaultBinaryMessenger;
      final completion = Completer<Object?>();
      final cancelled = <Object?>[];
      final released = <Object?>[];
      Object? selected;
      messenger.setMockMethodCallHandler(platform, (call) async {
        switch (call.method) {
          case 'pluginDirectorySelection':
            return 'folder';
          case 'selectLocalPlugin':
            selected = call.arguments;
            return completion.future;
          case 'cancelLocalPluginSelection':
            cancelled.add(call.arguments);
            return null;
          case 'releasePluginInput':
            released.add(call.arguments);
            return null;
          default:
            throw MissingPluginException();
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      final runtime = _InstallConnection();
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (context) => Scaffold(
              body: TextButton(
                onPressed: () => showDialog<void>(
                  context: context,
                  builder: (_) =>
                      AddPluginDialog(library: library, strings: strings),
                ),
                child: const Text('Open installation'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('Open installation'));
      await tester.pumpAndSettle();
      await tester.tap(find.text(strings.choosePluginFile));
      await tester.pumpAndSettle();
      await tester.tap(find.text(strings.cancel));
      await tester.pumpAndSettle();
      expect(find.byType(AddPluginDialog), findsNothing);
      expect(selected, {'selection': isPositive, 'timeoutMs': 10000});
      expect(cancelled, [(selected as Map)['selection']]);
      completion.complete({
        'name': 'late.tgz',
        'files': {'pluginInput': 34, 'archiveBytes': 1},
      });
      await tester.pumpAndSettle();
      expect(released, [34]);
      expect(runtime.operations, isEmpty);
    },
  );

  testWidgets(
    'desktop archive selection sends only the chosen bytes and archive digest',
    (tester) async {
      const platform = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final archive = Uint8List.fromList([1, 2, 3]);
      var selections = 0;
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'pluginDirectorySelection') return 'scoped';
        if (call.method == 'readPluginInput') {
          expect(call.arguments, [31, -1, 3, 0, 3]);
          return archive;
        }
        if (call.method == 'releasePluginInput') {
          expect(call.arguments, 31);
          return null;
        }
        expect(call.method, 'selectLocalPlugin');
        expect(call.arguments, {'selection': isPositive, 'timeoutMs': 10000});
        return ++selections == 1
            ? null
            : {
                'name': 'fixture.tgz',
                'files': {'pluginInput': 31, 'archiveBytes': archive.length},
              };
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      final runtime = _InstallConnection();
      final library = PluginLibrary(runtime);
      addTearDown(library.dispose);
      addTearDown(runtime.dispose);
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: Builder(
            builder: (context) => Scaffold(
              body: TextButton(
                onPressed: () => showDialog<void>(
                  context: context,
                  builder: (_) =>
                      AddPluginDialog(library: library, strings: strings),
                ),
                child: const Text('Open installation'),
              ),
            ),
          ),
        ),
      );
      await tester.tap(find.text('Open installation'));
      await tester.pumpAndSettle();
      final submit = find.byKey(const ValueKey('submit-add-plugin'));
      final choose = find.text(strings.chooseLocalPlugin);
      final digest = find.byKey(const ValueKey('plugin-input-sha256'));
      expect(tester.widget<FilledButton>(submit).onPressed, isNull);
      await tester.enterText(digest, 'b' * 64);
      await tester.tap(choose);
      await tester.pumpAndSettle();
      expect(runtime.operations, isEmpty);
      expect(find.text('b' * 64), findsOneWidget);
      await tester.tap(choose);
      await tester.pumpAndSettle();
      expect(find.text('Chat'), findsOneWidget);
      expect(find.text('dev.ekdys.chat-ts'), findsNothing);
      expect(find.text('0.1.1'), findsNothing);
      expect(find.textContaining('fixture.tgz'), findsNothing);
      await tester.tap(find.byTooltip(strings.showPluginDetails));
      await tester.pumpAndSettle();
      expect(find.text('dev.ekdys.chat-ts'), findsOneWidget);
      expect(find.text('0.1.1'), findsOneWidget);
      expect(find.text(strings.storageSize(archive.length)), findsOneWidget);
      expect(find.textContaining('fixture.tgz'), findsOneWidget);
      await tester.tap(find.byTooltip(strings.hidePluginDetails));
      await tester.pumpAndSettle();
      expect(find.text('0.1.1'), findsNothing);
      expect(find.text('b' * 64), findsOneWidget);
      await tester.tap(submit);
      await tester.pumpAndSettle();
      expect(selections, 2);
      expect(runtime.operations, [
        'plugin_select_archive',
        'plugin_install_selection',
        'plugin_list',
      ]);
      expect(runtime.archiveBody, [archive]);
      expect(runtime.borrowedArchive!.single, [0, 0, 0]);
      expect(runtime.localSelectionRequest, {
        'archiveBytes': 3,
        'sha256': 'b' * 64,
      });
      expect(runtime.localInstallRequest, {'selection': 1, 'sha256': 'b' * 64});
      expect(find.byType(AddPluginDialog), findsNothing);
    },
  );

  testWidgets(
    'a folder or archive drop opens only the applicable installation confirmation',
    (tester) async {
      mockKeyboardPresence(false);
      const platform = MethodChannel('app.ekdys/file-drop');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      final regions = <int, String>{};
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'payload') return 'files';
        expect(call.method, 'region');
        final arguments = call.arguments as List;
        final id = arguments.first as int;
        if (arguments.length == 1) {
          regions.remove(id);
        } else {
          final kind = arguments[1] as String;
          regions[id] = kind;
        }
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      final runtime = _InstallConnection();
      await tester.pumpWidget(
        EkdysClient(bridge: ClientBridge(connection: runtime)),
      );
      await tester.pumpAndSettle();
      int pluginRegion() =>
          regions.entries.singleWhere((entry) => entry.value == 'plugin').key;
      final destination = pluginRegion();

      Future<void> highlight(List<int> ids) async {
        await messenger.handlePlatformMessage(
          platform.name,
          const StandardMethodCodec().encodeMethodCall(
            MethodCall('highlights', ids),
          ),
          null,
        );
        await tester.pumpAndSettle();
      }

      final pluginHighlight = find.byKey(
        const ValueKey('file-drop-highlight-plugin'),
      );
      await highlight([destination]);
      expect(pluginHighlight, findsOneWidget);
      await highlight([]);
      expect(pluginHighlight, findsNothing);
      final bytes = Uint8List.fromList([1, 2, 3]);
      final manifest = utf8.encode('{"name":"dev.ekdys.chat-ts"}');
      const client = MethodChannel('app.ekdys/client');
      messenger.setMockMethodCallHandler(client, (call) async {
        if (call.method == 'readPluginInput') return bytes;
        if (call.method == 'releasePluginInput') return null;
        throw MissingPluginException();
      });
      addTearDown(() => messenger.setMockMethodCallHandler(client, null));
      for (final archive in [false, true]) {
        final current = pluginRegion();
        if (archive) expect(current, isNot(destination));
        final response = messenger.handlePlatformMessage(
          platform.name,
          const StandardMethodCodec().encodeMethodCall(
            MethodCall('drop', {
              'id': current,
              'files': archive
                  ? {'pluginInput': 39, 'archiveBytes': bytes.length}
                  : {'manifest': manifest, 'source': bytes},
            }),
          ),
          null,
        );
        await tester.pumpAndSettle();
        expect(regions[current], isNull);
        final strings = ClientStrings.resolve(const Locale('en'));
        final digest = find.byKey(const ValueKey('plugin-input-sha256'));
        expect(
          find.text(
            strings.pluginPackageDigest(
              archive
                  ? strings.pluginArchiveSha256
                  : strings.pluginContentSha256,
            ),
          ),
          findsOneWidget,
        );
        await tester.enterText(digest, (archive ? 'b' : 'a') * 64);
        runtime.finishInstall = Completer<void>();
        final submit = find.byKey(const ValueKey('submit-add-plugin'));
        await tester.tap(submit);
        await tester.pump();
        await tester.pump(const Duration(milliseconds: 250));
        expect(
          find.text(strings.pluginProgressLabel(PluginStage.reading)),
          findsOneWidget,
        );
        expect(find.byType(LinearProgressIndicator), findsNothing);
        for (final stage in [PluginStage.verifying, PluginStage.installing]) {
          runtime.reportProgress!((stage: stage, received: null, total: null));
          await tester.pump();
          expect(find.text(strings.pluginProgressLabel(stage)), findsOneWidget);
          expect(find.byType(LinearProgressIndicator), findsNothing);
        }
        runtime.finishRefresh = Completer<void>();
        runtime.finishInstall!.complete();
        await tester.pump();
        expect(runtime.operations.last, 'plugin_list');
        runtime.finishRefresh!.complete();
        await tester.pumpAndSettle();
        await response;
        expect(runtime.operations.sublist(runtime.operations.length - 3), [
          archive ? 'plugin_select_archive' : 'plugin_select_files',
          'plugin_install_selection',
          'plugin_list',
        ]);
      }
      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      expect(regions[destination], isNull);
      final theme = regions.entries
          .singleWhere((entry) => entry.value == 'theme')
          .key;
      final themeHighlight = find.byKey(
        const ValueKey('file-drop-highlight-theme'),
      );
      await highlight([theme, destination]);
      expect(themeHighlight, findsOneWidget);
      expect(pluginHighlight, findsNothing);
      await highlight([]);
      expect(themeHighlight, findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'a native folder drop uses the installed library after confirmation',
    (tester) async {
      const channel = MethodChannel('app.ekdys/file-drop');
      final messenger = tester.binding.defaultBinaryMessenger;
      int? destination;
      messenger.setMockMethodCallHandler(channel, (call) async {
        if (call.method == 'payload') return 'path';
        expect(call.method, 'region');
        final region = call.arguments as List;
        destination = region.length == 7 ? region.first as int : null;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final strings = ClientStrings.resolve(const Locale('en'));
      final runtime = _InstallConnection()..status = RuntimeStatus.ready;
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginDropTarget(
              strings: strings,
              library: library,
              child: const SizedBox(width: 200, height: 200),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(destination, isNotNull);
      final folder =
          '${Directory.systemTemp.absolute.path}${Platform.pathSeparator}example-plugin';
      final dropped = messenger.handlePlatformMessage(
        channel.name,
        const StandardMethodCodec().encodeMethodCall(
          MethodCall('drop', {
            'id': destination,
            'path': '$folder${Platform.pathSeparator}plugin.json',
            'directory': false,
          }),
        ),
        null,
      );
      await tester.pumpAndSettle();
      expect(find.text('Chat'), findsOneWidget);
      expect(find.text('plugin.json'), findsNothing);
      await tester.tap(find.byTooltip(strings.showPluginDetails));
      await tester.pumpAndSettle();
      expect(find.text(strings.storageSize(74408)), findsOneWidget);
      expect(find.textContaining('plugin.json'), findsOneWidget);
      await tester.enterText(
        find.byKey(const ValueKey('plugin-input-sha256')),
        'a' * 64,
      );
      await tester.tap(find.byKey(const ValueKey('submit-add-plugin')));
      await tester.pumpAndSettle();
      await dropped;
      expect(runtime.localSelectionRequest, {'path': folder, 'archive': false});
      expect(runtime.localInstallRequest, {'selection': 1, 'sha256': 'a' * 64});
      expect(runtime.operations, [
        'plugin_select_local',
        'plugin_install_selection',
        'plugin_list',
      ]);
    },
  );
  testWidgets(
    'plugin settings live in the management menu and follow the current view',
    (tester) async {
      mockKeyboardPresence(false);
      final bridge = _SettingsBridge();
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('navigation-plugins')));
      await tester.pumpAndSettle();
      await tester.tap(
        find.byKey(const ValueKey('plugin-menu-dev.example.plugin')),
      );
      await tester.pumpAndSettle();
      expect(
        tester.getTopLeft(find.text('Plugin permissions')).dx,
        closeTo(tester.getTopLeft(find.text('Hide navigation badge')).dx, 1),
      );
      await tester.tap(
        find.byKey(const ValueKey('settings-dev.example.plugin')),
      );
      await tester.pumpAndSettle();
      final toggle = find.byKey(const ValueKey('plugin-setting-compact'));
      expect(tester.widget<Switch>(toggle).value, isFalse);
      await tester.tap(find.text('Compact layout'));
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle).value, isFalse);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle).value, isTrue);
      await bridge.stop();
      await tester.pumpAndSettle();
      expect(toggle, findsNothing);
      expect(find.text('Plugin settings are unavailable.'), findsOneWidget);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'opening a plugin menu reads visibility preferences for that row only',
    (tester) async {
      final bridge = ClientBridge(connection: _InstallConnection());
      addTearDown(bridge.dispose);
      final plugins = List.generate(
        64,
        (i) => InstalledPlugin(
          'dev.example.tool$i',
          '0.1.1',
          i.toRadixString(16).padLeft(64, '0'),
          true,
          navigationLabel: 'Tool $i',
        ),
      );
      bridge.library.items = plugins;
      final badgeReads = <String>[];
      final entryReads = <String>[];
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginManagerPanel(
              bridge: bridge,
              strings: ClientStrings.resolve(const Locale('en')),
              onAdd: () {},
              onShowWorkspace: () {},
              navigationHidden: (id) {
                entryReads.add(id);
                return false;
              },
              badgeHidden: (id) {
                badgeReads.add(id);
                return false;
              },
              onNavigationHidden: (_, _) {},
              onBadgeHidden: (_, _) {},
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      expect(badgeReads, isEmpty);
      expect(entryReads, isEmpty);
      final id = plugins.first.name;
      await tester.tap(find.byKey(ValueKey('plugin-menu-$id')));
      await tester.pumpAndSettle();
      expect(badgeReads, [id]);
      expect(entryReads, [id]);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  test('discard failure does not replace an invalid inspection or expose provider details', () async {
    final runtime = _InstallConnection()
      ..invalidInspection = true
      ..failDiscard = true;
    final library = PluginLibrary(runtime);
    addTearDown(runtime.dispose);
    addTearDown(library.dispose);
    final previous = FlutterError.onError;
    final errors = <FlutterErrorDetails>[];
    FlutterError.onError = errors.add;
    addTearDown(() => FlutterError.onError = previous);
    await expectLater(
      library.selectPackage(const PluginPath('/fixture')),
      throwsFormatException,
    );
    expect(runtime.discardedSelection, 1);
    expect(
      errors.single.exceptionAsString(),
      contains('plugin_selection_discard_failed'),
    );
    expect(
      errors.single.stack.toString(),
      contains('_InstallConnection.request'),
    );
    expect(errors.single.toString(), isNot(contains('private path')));
  });

  test(
    'an invalid inspection releases the newly allocated CLI selection',
    () async {
      final runtime = _InstallConnection()..invalidInspection = true;
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      await expectLater(
        library.selectPackage(const PluginPath('/fixture')),
        throwsFormatException,
      );
      expect(runtime.operations, [
        'plugin_select_local',
        'plugin_discard_selection',
      ]);
      expect(runtime.discardedSelection, 1);
    },
  );

  test(
    'a retired dialog cannot transfer a selection or start a queued install',
    () async {
      final runtime = _InstallConnection()..setBusy(true);
      final library = PluginLibrary(runtime);
      addTearDown(runtime.dispose);
      addTearDown(library.dispose);
      var active = true;
      final select = library.selectPackage(
        const PluginPath('/fixture'),
        current: () => active,
      );
      active = false;
      runtime.setBusy(false);
      await expectLater(select, throwsA(isA<CliOperationError>()));
      expect(runtime.operations, isEmpty);
      final candidate = await library.selectPackage(const PluginPath('/new'));
      runtime.setBusy(true);
      active = true;
      final install = library.installSelection(
        candidate,
        null,
        current: () => active,
      );
      active = false;
      runtime.setBusy(false);
      await install;
      expect(runtime.operations, ['plugin_select_local']);
      await library.discardSelection(candidate);
      expect(runtime.discardedSelection, 1);
    },
  );

  test('a late CLI selection is discarded by its original session', () async {
    final runtime = _InstallConnection()..setBusy(false);
    final library = PluginLibrary(runtime);
    addTearDown(runtime.dispose);
    addTearDown(library.dispose);
    var active = true;
    final candidate = library.selectPackage(
      const PluginPath('/fixture'),
      current: () => active,
    );
    active = false;
    await expectLater(candidate, throwsA(isA<CliOperationError>()));
    expect(runtime.operations, [
      'plugin_select_local',
      'plugin_discard_selection',
    ]);
    expect(runtime.discardedSelection, 1);
  });

  test('closing the plugin library cancels a waiting installation', () async {
    final runtime = _InstallConnection()..setBusy(true);
    final library = PluginLibrary(runtime);
    addTearDown(runtime.dispose);
    final install = library.installNetwork(
      'https://example.test/fixture.tgz',
      null,
    );
    library.dispose();
    runtime.setBusy(false);
    await install;
    expect(runtime.operations, isEmpty);
  });

  test('archive installation waits for the current CLI request', () async {
    final runtime = _InstallConnection()..setBusy(false);
    final library = PluginLibrary(runtime);
    addTearDown(runtime.dispose);
    addTearDown(library.dispose);
    final selection = await library.selectPackage(
      PluginArchive(PluginPayload.bytes(Uint8List.fromList([1]))),
    );
    runtime.setBusy(true);
    final install = library.installSelection(selection, 'b' * 64);
    expect(library.busy, isTrue);
    expect(runtime.operations, ['plugin_select_archive']);
    runtime.setBusy(false);
    await install;
    expect(runtime.operations, [
      'plugin_select_archive',
      'plugin_install_selection',
      'plugin_list',
    ]);
    expect(library.error, isNull);
  });

  testWidgets('plugin card follows the runtime without leaving the page', (
    tester,
  ) async {
    final bridge = _WorkspaceBridge();
    addTearDown(bridge.dispose);
    final mountedView = bridge.view!;
    final id = bridge.plugin;
    bridge.library.items = [InstalledPlugin(id, '0.1.1', 'a' * 64, true)];
    bridge.status = BridgeStatus.connecting;
    bridge.view = null;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: PluginManagerPanel(
            bridge: bridge,
            strings: ClientStrings.resolve(const Locale('en')),
            onAdd: () {},
            onShowWorkspace: () {},
            badgeHidden: (_) => false,
          ),
        ),
      ),
    );
    final toggle = find.byKey(ValueKey('plugin-switch-$id'));
    expect(tester.widget<Switch>(toggle).value, isFalse);
    bridge
      ..status = BridgeStatus.active
      ..view = mountedView
      ..notifyListeners();
    await tester.pump();
    expect(tester.widget<Switch>(toggle).value, isTrue);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('installed plugin search and row styling use the active theme', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    final themes = ThemeLibrary();
    addTearDown(themes.dispose);
    await themes.importPackages([
      ThemePackage.json(
        '{"name":"List","controls":{"pluginList":{"background":"#EDF6FA","border":"#8B9299","activeBorder":"#5266EB","radius":18,"spacing":16}}}',
      ),
    ]);
    await themes.apply(themes.themes.last.id);
    final bridge = ClientBridge();
    bridge.library.items = [
      InstalledPlugin('dev.example.reader', '0.1.1', 'a' * 64, true),
      InstalledPlugin('dev.example.writer', '0.1.1', 'b' * 64, false),
    ];
    Widget page() => EkdysClient(bridge: bridge, themes: themes);
    await tester.pumpWidget(page());
    await tester.pumpAndSettle();
    final search = find.byKey(const ValueKey('search-plugins'));
    expect(search, findsOneWidget);
    final reader = find.byKey(const ValueKey('installed-dev.example.reader'));
    final writer = find.byKey(const ValueKey('installed-dev.example.writer'));
    expect(
      tester
          .widget<Switch>(
            find.byKey(const ValueKey('plugin-switch-dev.example.reader')),
          )
          .value,
      isFalse,
    );
    expect(
      find.byKey(const ValueKey('plugin-switch-dev.example.writer')),
      findsNothing,
    );
    final styled = tester.widget<Card>(reader);
    expect(styled.color, const Color(0xffedf6fa));
    expect(find.text('Enabled'), findsNothing);
    expect(find.text('Disabled'), findsNothing);
    expect(
      (styled.shape! as RoundedRectangleBorder).borderRadius,
      BorderRadius.circular(18),
    );
    expect(
      (styled.shape! as RoundedRectangleBorder).side.color,
      const Color(0xff8b9299),
    );
    bridge
      ..status = BridgeStatus.active
      ..plugin = 'dev.example.reader'
      ..view = const PluginView(1, 'Reader', []);
    await tester.pumpWidget(page());
    await tester.pumpAndSettle();
    expect(
      (tester.widget<Card>(reader).shape! as RoundedRectangleBorder).side.color,
      const Color(0xff5266eb),
    );
    expect(find.text('Enabled'), findsNothing);
    await tester.tap(
      find.byKey(const ValueKey('plugin-menu-dev.example.reader')),
    );
    await tester.pumpAndSettle();
    expect(find.text('Plugin settings'), findsNothing);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    await tester.enterText(search, 'WRITER');
    await tester.pumpAndSettle();
    expect(reader, findsNothing);
    expect(writer, findsOneWidget);
    await tester.enterText(search, 'missing');
    await tester.pumpAndSettle();
    expect(writer, findsNothing);
    expect(find.text('No matching plugins.'), findsOneWidget);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test('folder storage rejects conflicting members and failed writes keep the last layout', () async {
    final ids = {'dev.test.first', 'dev.test.second', 'dev.test.third'};
    final group = NavigationFolder('Work', ids.take(2));
    var fail = false;
    final p = PresentationPreferences(
      persist: (_, _) async {
        if (fail) throw StateError('write failed');
      },
    );
    addTearDown(p.dispose);
    expect(
      () => NavigationFolder('Invalid', ['settings', ids.first]),
      throwsFormatException,
    );
    expect(
      () => NavigationFolder.decode(
        '[{"name":"X","members":["plugins","settings"]}]',
      ),
      throwsFormatException,
    );
    await p.editFolder(null, group, registered: ids);
    expect(
      () => p.editFolder(
        null,
        NavigationFolder('Dup', ids.skip(1)),
        registered: ids,
      ),
      throwsFormatException,
    );
    fail = true;
    await expectLater(
      p.editFolder(group, null, registered: ids),
      throwsStateError,
    );
    expect(p.folders.single, same(group));
  });

  for (final width in [1100.0, 360.0]) {
    testWidgets(
      'disabled workspace leads to its management switch at width $width',
      (tester) async {
        mockKeyboardPresence(false);
        tester.view.devicePixelRatio = 1;
        tester.view.physicalSize = Size(width, 800);
        addTearDown(tester.view.resetDevicePixelRatio);
        addTearDown(tester.view.resetPhysicalSize);
        const id = 'dev.example.reader';
        const otherId = 'dev.example.other';
        final runtime = _InstallConnection();
        final bridge = ClientBridge(connection: runtime);
        final reader = InstalledPlugin(
          id,
          '0.1.1',
          'b' * 64,
          true,
          navigationLabel: 'Reader',
        );
        final other = InstalledPlugin(
          otherId,
          '0.1.1',
          'c' * 64,
          true,
          navigationLabel: 'Other',
        );
        bridge.library.items = [other, reader];
        await tester.pumpWidget(EkdysClient(bridge: bridge));
        await tester.pumpAndSettle();
        final before = bridge.widgetGeneration;
        Future<void> tap(String key) async {
          await tester.tap(find.byKey(ValueKey(key)));
          await tester.pumpAndSettle();
        }

        void checkWorkspace(String id) {
          expect(
            find.byKey(ValueKey('workspace-disabled-$id')),
            findsOneWidget,
          );
          expect(find.text('Plugin is disabled'), findsOneWidget);
          final enable = find.byKey(ValueKey('workspace-enable-$id'));
          expect(enable.hitTestable(), findsOneWidget);
          expect(tester.widget<FilledButton>(enable).onPressed, isNotNull);
          expect(find.byType(PluginWorkspace), findsNothing);
          expect(find.text('Other private workspace'), findsNothing);
          expect(find.byKey(const ValueKey('allow-session')), findsNothing);
          expect(bridge.widgetGeneration, before);
          expect(runtime.operations, isEmpty);
          expect(tester.takeException(), isNull);
        }

        final highlight = find.byWidgetPredicate(
          (widget) => widget is PluginListCard && widget.highlighted,
        );
        final readerRow = find.byKey(const ValueKey('installed-$id'));
        final otherRow = find.byKey(const ValueKey('installed-$otherId'));
        void checkOrder() => expect(
          tester.getTopLeft(otherRow).dy,
          lessThan(tester.getTopLeft(readerRow).dy),
        );

        void checkManagement(String targetId) {
          expect(find.byType(PluginManagerPanel), findsOneWidget);
          checkOrder();
          expect(highlight.hitTestable(), findsOneWidget);
          final toggle = find.byKey(ValueKey('plugin-switch-$targetId'));
          expect(
            find.descendant(of: highlight, matching: toggle),
            findsOneWidget,
          );
          expect(toggle.hitTestable(), findsOneWidget);
          expect(tester.widget<Switch>(toggle).value, isFalse);
          expect(find.byKey(const ValueKey('allow-session')), findsNothing);
          expect(bridge.widgetGeneration, before);
          expect(runtime.operations, isEmpty);
        }

        await tap('navigation-$id');
        checkWorkspace(id);
        await tap('workspace-enable-$id');
        checkManagement(id);

        await tap('navigation-$otherId');
        checkWorkspace(otherId);
        await tap('workspace-enable-$otherId');
        checkManagement(otherId);

        bridge
          ..status = BridgeStatus.active
          ..plugin = otherId
          ..view = const PluginView(1, 'Other private workspace', []);
        await tap('plugin-menu-$id');
        await tap('workspace-$id');
        checkWorkspace(id);
        await tap('workspace-enable-$id');
        checkManagement(id);
        expect(bridge.view!.text, 'Other private workspace');

        await tap('navigation-settings');
        await tap('navigation-plugins');
        checkOrder();
        expect(highlight, findsNothing);
      },
    );
  }

  testWidgets('go to enable reveals a distant plugin in a narrow list', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(360, 640);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    const id = 'dev.example.reader';
    final runtime = _InstallConnection();
    final bridge = ClientBridge(connection: runtime);
    bridge.library.items = [
      for (var index = 0; index < 40; index++)
        InstalledPlugin(
          'dev.example.plugin-$index',
          '0.1.1',
          index.toRadixString(16).padLeft(64, '0'),
          true,
        ),
      InstalledPlugin(id, '0.1.1', 'b' * 64, true, navigationLabel: 'Reader'),
    ];
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final firstRow = find.byKey(
      const ValueKey('installed-dev.example.plugin-0'),
    );
    final targetRow = find.byKey(const ValueKey('installed-$id'));
    expect(firstRow.hitTestable(), findsOneWidget);
    expect(targetRow.hitTestable(), findsNothing);

    await tester.tap(find.byKey(const ValueKey('navigation-$id')));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('workspace-enable-$id')));
    await tester.pumpAndSettle();

    final highlight = find.byWidgetPredicate(
      (widget) => widget is PluginListCard && widget.highlighted,
    );
    final toggle = find.byKey(const ValueKey('plugin-switch-$id'));
    expect(highlight.hitTestable(), findsOneWidget);
    expect(targetRow.hitTestable(), findsOneWidget);
    expect(find.descendant(of: highlight, matching: toggle), findsOneWidget);
    expect(toggle.hitTestable(), findsOneWidget);
    expect(firstRow.hitTestable(), findsNothing);
    expect(tester.widget<Switch>(toggle).value, isFalse);

    await tester.pump(const Duration(seconds: 2));
    expect(highlight.hitTestable(), findsOneWidget);
    await tester.pump(const Duration(seconds: 2));
    await tester.pumpAndSettle();
    expect(highlight, findsNothing);
    expect(targetRow.hitTestable(), findsOneWidget);
    expect(toggle.hitTestable(), findsOneWidget);
    expect(tester.widget<Switch>(toggle).value, isFalse);
    expect(runtime.operations, isEmpty);
    expect(tester.takeException(), isNull);
  });

  test(
    'locale selection round trips by tag and can return to system settings',
    () async {
      final store = _PreferenceStore();
      Future<PresentationPreferences> load() async {
        final preferences = await PresentationPreferences.load(storage: store);
        addTearDown(preferences.dispose);
        return preferences;
      }

      final settings = await load();
      expect(store.requested, contains('appearance.locale-tag'));
      expect(store.requested, isNot(contains('appearance.theme-catalog')));
      expect(store.requested, isNot(contains('account.recent-logins')));
      expect(store.requested, isNot(contains('server.public-profile')));
      expect(settings.language, isNull);
      final language = ClientStrings.resolve(const Locale('zh'))
          .selectedLanguage;
      await settings.selectLanguage(language);
      expect(store.values, {'appearance.locale-tag': language.tag});
      final restored = await load();
      expect(restored.language, language);
      await restored.selectLanguage(null);
      expect((await load()).language, isNull);
    },
  );

  testWidgets(
    'sync settings validate, store one draft and return to automatic',
    (tester) async {
      final store = _PreferenceStore();
      Future<PresentationPreferences> load() async {
        final value = await PresentationPreferences.load(storage: store);
        addTearDown(value.dispose);
        return value;
      }

      final preferences = await load();
      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(connection: _InstallConnection()),
          preferences: preferences,
        ),
      );
      await tester.pumpAndSettle();
      Future<void> tap(String key) async {
        final finder = find.byKey(ValueKey(key));
        await tester.ensureVisible(finder);
        await tester.pumpAndSettle();
        await tester.tap(finder);
        await tester.pumpAndSettle();
      }

      Future<void> enter(PollPeriod period, String value) async {
        final field = find.byKey(ValueKey('sync-${period.name}'));
        await tester.ensureVisible(field);
        await tester.enterText(field, value);
        await tester.pumpAndSettle();
      }

      bool canSave() =>
          tester
              .widget<FilledButton>(find.byKey(const ValueKey('sync-save')))
              .onPressed !=
          null;
      await tap('navigation-settings');
      await tap('sync-intervals');
      expect(canSave(), isFalse);
      final s = ClientStrings.resolve(const Locale('en'));
      expect(find.text(s.syncIntervalGuide), findsNothing);
      await tester.tap(find.byTooltip(s.syncIntervalGuide));
      await tester.pumpAndSettle();
      expect(find.text(s.syncIntervalGuide), findsOneWidget);
      await tester.tapAt(const Offset(4, 4));
      await tester.pumpAndSettle();
      expect(find.text(s.syncIntervalGuide), findsNothing);
      expect(canSave(), isFalse);
      final reset = find.byKey(const ValueKey('sync-reset'));
      expect(tester.widget<TextButton>(reset).onPressed, isNull);
      for (final value in ['0', '-2', '1.5', '${PollPeriod.maxSeconds + 1}']) {
        await enter(PollPeriod.workspaceForeground, value);
        expect(canSave(), isFalse);
      }
      await enter(PollPeriod.workspaceForeground, '45');
      expect(find.text('Automatic · 45 s'), findsOneWidget);
      expect(find.text(s.syncSecondsUnit), findsOneWidget);
      await enter(PollPeriod.workspaceBackground, '44');
      expect(canSave(), isFalse);
      await enter(PollPeriod.workspaceBackground, '65');
      await enter(PollPeriod.approvalForeground, '10');
      await enter(PollPeriod.approvalBackground, '22');
      expect(store.values, isEmpty);
      await tap('sync-save');
      expect(store.values.keys, ['sync.intervals']);
      expect((await load()).polling.overrides, {
        PollPeriod.workspaceForeground: 45,
        PollPeriod.workspaceBackground: 65,
        PollPeriod.approvalForeground: 10,
        PollPeriod.approvalBackground: 22,
      });
      await tap('sync-intervals');
      expect(canSave(), isFalse);
      await enter(PollPeriod.workspaceBackground, '');
      await tap('sync-save');
      final reloaded = (await load()).polling;
      expect(
        reloaded.overrides,
        isNot(contains(PollPeriod.workspaceBackground)),
      );
      expect(reloaded.workspaces.background.inSeconds, 45);
      await tap('sync-intervals');
      await tap('sync-reset');
      expect(canSave(), isTrue);
      expect(tester.widget<TextButton>(reset).onPressed, isNull);
      expect(preferences.polling.overrides, isNotEmpty);
      await tap('sync-save');
      expect((await load()).polling.overrides, isEmpty);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('pending sync changes survive back, dismissal and save failure', (
    tester,
  ) async {
    final pending = Completer<void>();
    final preferences = PresentationPreferences(
      persist: (_, _) => pending.future,
    );
    addTearDown(preferences.dispose);
    await tester.pumpWidget(
      EkdysClient(
        bridge: ClientBridge(connection: _InstallConnection()),
        preferences: preferences,
      ),
    );
    await tester.pumpAndSettle();
    for (final key in ['navigation-settings', 'sync-intervals']) {
      final entry = find.byKey(ValueKey(key));
      await tester.ensureVisible(entry);
      await tester.pumpAndSettle();
      await tester.tap(entry);
      await tester.pumpAndSettle();
    }

    final field = find.byKey(const ValueKey('sync-workspaceForeground'));
    final save = find.byKey(const ValueKey('sync-save'));
    await tester.enterText(field, '45');
    await tester.pumpAndSettle();
    await tester.tap(save);
    await tester.pump();
    expect(preferences.busy, isTrue);
    expect(tester.widget<FilledButton>(save).onPressed, isNull);
    await tester.tapAt(const Offset(1, 1));
    await tester.pumpAndSettle();
    expect(field, findsOneWidget);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(field, findsOneWidget);
    pending.completeError(StateError('write_failed'));
    await tester.pumpAndSettle();
    expect(
      find.textContaining('Could not save this preference'),
      findsOneWidget,
    );
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(preferences.polling.overrides, isEmpty);
    expect(tester.widget<TextField>(field).controller!.text, '45');
    expect(tester.widget<FilledButton>(save).onPressed, isNotNull);
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(field, findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test('sync settings publish only durable, valid intervals', () async {
    final store = _PreferenceStore();
    store.values['appearance.locale-tag'] = 'zh';
    for (final invalid in [
      '[]',
      '{',
      '{"approvalForeground":"5"}',
      '{"workspaceForeground":1.5}',
      '{"workspaceBackground":1}',
      '{"approvalForeground":0}',
      '{"approvalBackground":${PollPeriod.maxSeconds + 1}}',
    ]) {
      store.values['sync.intervals'] = invalid;
      final settings = await PresentationPreferences.load(storage: store);
      expect(settings.language?.tag, 'zh');
      expect(settings.polling.overrides, isEmpty);
      settings.dispose();
    }
    final pending = Completer<void>();
    final settings = PresentationPreferences(persist: (_, _) => pending.future);
    addTearDown(settings.dispose);
    final previous = settings.polling;
    final write = settings.savePolling(
      PollingSettings({PollPeriod.workspaceForeground: 45}),
    );
    expect(settings.polling, same(previous));
    expect(settings.busy, isTrue);
    pending.completeError(StateError('write_failed'));
    await expectLater(write, throwsStateError);
    expect(settings.polling, same(previous));
    expect(settings.busy, isFalse);
  });

  testWidgets('plugin folders, pins and visibility share saved preferences', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1280, 900);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final store = _PreferenceStore();
    final preferences = await PresentationPreferences.load(storage: store);
    addTearDown(preferences.dispose);
    const zebra = 'dev.example.zebra';
    const alpha = 'dev.example.alpha';
    const delta = 'dev.example.delta';
    final bridge = ClientBridge(connection: _InstallConnection());
    bridge.library.items = [
      for (final (id, label) in [
        (zebra, 'Zebra'),
        (alpha, 'Alpha'),
        (delta, 'delta'),
      ])
        InstalledPlugin(id, '0.1.1', 'a' * 64, true, navigationLabel: label),
    ];
    await tester.pumpWidget(
      EkdysClient(bridge: bridge, preferences: preferences),
    );
    await tester.pumpAndSettle();
    Finder entry(String id) => find.byKey(ValueKey('navigation-$id'));
    void order(List<String> ids) {
      final actual = ids.map((id) => tester.getCenter(entry(id)).dy).toList();
      expect(actual, [...actual]..sort());
    }

    order([zebra, alpha, delta, 'plugins', 'settings']);
    await tester.tap(entry('settings'));
    await tester.pumpAndSettle();
    expect(
      find.byKey(const ValueKey('settings-navigation-sort')),
      findsNothing,
    );
    await tester.longPress(entry(zebra));
    await tester.pumpAndSettle();
    final pin = find.byKey(const ValueKey('navigation-pin-entry'));
    expect(tester.getSize(pin).width, inInclusiveRange(144, 208));
    expect(tester.getSize(pin).height, 40);
    expect(
      find.descendant(of: pin, matching: find.byIcon(Icons.push_pin_outlined)),
      findsOneWidget,
    );
    await tester.tap(pin);
    await tester.pumpAndSettle();
    expect(
      find.descendant(
        of: entry(zebra),
        matching: find.byKey(const ValueKey('navigation-pin-indicator')),
      ),
      findsOneWidget,
    );
    final name = find.byKey(const ValueKey('navigation-folder-name'));
    final save = find.byKey(const ValueKey('save-navigation-folder'));
    Future<void> tap(Finder control) async {
      await tester.tap(control);
      await tester.pumpAndSettle();
    }

    // Dropping at the edge reorders. A centre drop over built-ins cannot group.
    final gesture = await tester.startGesture(tester.getCenter(entry(delta)));
    await tester.pump(const Duration(milliseconds: 650));
    await gesture.moveTo(tester.getTopLeft(entry(alpha)) + const Offset(20, 3));
    await tester.pump();
    await gesture.up();
    await tester.pumpAndSettle();
    order([zebra, delta, alpha, 'plugins', 'settings']);
    await longPressDrag(tester, entry(delta), entry('settings'));
    expect(name, findsNothing);
    await longPressDrag(tester, entry(delta), entry(alpha));
    expect(tester.widget<FilledButton>(save).onPressed, isNull);
    await tester.enterText(name, '\u200b');
    await tester.pump();
    await tap(save);
    expect(
      find.text('Enter a visible name of up to 24 characters'),
      findsOneWidget,
    );
    await tap(find.widgetWithText(TextButton, 'Close'));
    await tap(find.text('Cancel'));
    expect(preferences.folders, isEmpty);
    await longPressDrag(tester, entry(delta), entry(alpha));
    await tester.enterText(name, '  常用  ');
    await tester.pump();
    await tap(save);
    expect(preferences.folders.single.name, '常用');
    expect(preferences.folders.single.members, [alpha, delta]);
    expect(entry(delta), findsNothing);
    final loaded = await PresentationPreferences.load(storage: store);
    expect(loaded.folders.single.members, [alpha, delta]);
    expect(loaded.folders.single.name, '常用');
    loaded.dispose();
    final folderButton = entry('folder-$alpha');
    await tap(folderButton);
    expect(find.byKey(const ValueKey('folder-member-$delta')), findsOneWidget);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();

    // Add a third plugin in the bottom bar and edit through the group menu.
    tester.view.physicalSize = const Size(440, 720);
    await tester.pumpAndSettle();
    await longPressDrag(tester, entry(zebra), folderButton);
    expect(name, findsNothing);
    expect(preferences.folders.single.members, [alpha, delta, zebra]);
    await preferences.hideNavigation(alpha, true);
    await tester.pumpAndSettle();
    expect(folderButton, findsOneWidget);
    await tap(folderButton);
    expect(find.byKey(const ValueKey('folder-member-$alpha')), findsNothing);
    await tester.sendKeyEvent(LogicalKeyboardKey.escape);
    await tester.pumpAndSettle();
    await preferences.hideNavigation(alpha, false);
    await preferences.hideNavigation(delta, true);
    await tester.pumpAndSettle();
    await tap(folderButton);
    expect(find.byKey(const ValueKey('folder-member-$delta')), findsNothing);
    await tap(find.byKey(const ValueKey('edit-navigation-folder')));
    await tester.enterText(name, 'Work');
    await tap(find.byKey(const ValueKey('folder-include-$zebra')));
    await tap(save);
    expect(preferences.folders.single.members, [alpha, delta]);
    expect(preferences.folders.single.name, 'Work');
    expect(entry(zebra), findsOneWidget);
    await preferences.hideNavigation(delta, false);
    await tester.pumpAndSettle();
    await tap(folderButton);
    await tap(find.byKey(const ValueKey('edit-navigation-folder')));
    await tap(find.byKey(const ValueKey('dissolve-navigation-folder')));
    expect(preferences.folders, isEmpty);
    expect(entry(delta), findsOneWidget);
    tester.view.physicalSize = const Size(1280, 900);
    await tester.pumpAndSettle();
    await tester.tap(entry('plugins'));
    await tester.pumpAndSettle();
    final pluginMenu = find.byKey(const ValueKey('plugin-menu-$zebra'));
    final hideNavigation = find.byKey(
      const ValueKey('hide-plugin-navigation-$zebra'),
    );
    await tester.tap(pluginMenu);
    await tester.pumpAndSettle();
    expect(
      find.descendant(
        of: hideNavigation,
        matching: find.byIcon(Icons.visibility_off_outlined),
      ),
      findsOneWidget,
    );
    await tester.tap(hideNavigation);
    await tester.pumpAndSettle();
    expect(entry(zebra), findsNothing);
    await tester.tap(pluginMenu);
    await tester.pumpAndSettle();
    expect(find.text('Show navigation entry'), findsOneWidget);
    expect(
      find.descendant(
        of: hideNavigation,
        matching: find.byIcon(Icons.visibility_outlined),
      ),
      findsOneWidget,
    );
    expect(
      find.descendant(of: hideNavigation, matching: find.byIcon(Icons.check)),
      findsNothing,
    );
    await tester.tap(hideNavigation);
    await tester.pumpAndSettle();
    expect(entry(zebra), findsOneWidget);
    bridge
      ..status = BridgeStatus.active
      ..plugin = zebra
      ..pluginConnectionIssue = PluginConnectionIssue.packageNotSelected
      ..view = const PluginView(1, '', [], badge: NavigationBadge(count: 11))
      ..notifyListeners();
    await tester.pumpAndSettle();
    final warningBadge = find.descendant(
      of: entry(zebra),
      matching: find.byIcon(Icons.priority_high_rounded),
    );
    final countBadge = find.descendant(
      of: entry(zebra),
      matching: find.text('11'),
    );
    expect(warningBadge, findsOneWidget);
    await tester.tap(pluginMenu);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Hide navigation badge'));
    await tester.pumpAndSettle();
    expect(warningBadge, findsNothing);
    final hidden = await PresentationPreferences.load(storage: store);
    expect(hidden.hidesBadge(zebra), isTrue);
    hidden.dispose();
    bridge
      ..pluginConnectionIssue = null
      ..notifyListeners();
    await tester.pumpAndSettle();
    expect(countBadge, findsNothing);
    await tester.tap(pluginMenu);
    await tester.pumpAndSettle();
    final showBadgeItem = find.byKey(
      const ValueKey('hide-plugin-badge-$zebra'),
    );
    expect(find.text('Show navigation badge'), findsOneWidget);
    expect(
      find.descendant(
        of: showBadgeItem,
        matching: find.byIcon(Icons.notifications_outlined),
      ),
      findsOneWidget,
    );
    await tester.tap(showBadgeItem);
    await tester.pumpAndSettle();
    expect(countBadge, findsOneWidget);
    expect(preferences.hidesBadge(zebra), isFalse);
    await tester.tap(pluginMenu);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Hide plugin status'));
    await tester.pumpAndSettle();
    expect(preferences.hidesPluginStatus(zebra), isTrue);
    expect(preferences.hidesPluginStatus(alpha), isFalse);
    expect(preferences.hidesBadge(zebra), isFalse);
    final restored = await PresentationPreferences.load(storage: store);
    expect(restored.hidesPluginStatus(zebra), isTrue);
    await tester.tap(pluginMenu);
    await tester.pumpAndSettle();
    await tester.tap(find.text('Show plugin status'));
    await tester.pumpAndSettle();
    expect(preferences.hidesPluginStatus(zebra), isFalse);
    expect(restored.isPinned(zebra), isTrue);
    expect(restored.order('nav-plugins'), [zebra, delta, alpha]);
    restored.dispose();
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'plugin navigation shows revision-bound shortcuts and enable state',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1120, 720);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      await loadScreenshotFonts(tester);
      final connection = _NavigationShortcutConnection();
      final bridge = ClientBridge(connection: connection);
      const id = _NavigationShortcutConnection.plugin;
      bridge.library.items = [
        InstalledPlugin(id, '0.1.1', 'a' * 64, true, navigationLabel: 'Chat'),
      ];
      final root = GlobalKey();
      await tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: EkdysClient(
            bridge: bridge,
            themes: await _chatScreenshotTheme(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final entry = find.byKey(ValueKey('navigation-$id'));
      final toggle = find.byKey(ValueKey('navigation-toggle-$id'));
      final custom = find.byKey(
        const ValueKey('navigation-plugin-action-requests'),
      );
      final plus = find.byKey(const ValueKey('plugin-send-attachment'));
      final strings = ClientStrings.resolve(const Locale('en'));
      final menuItems = find.byWidgetPredicate(
        (widget) => widget is PopupMenuItem<VoidCallback>,
      );
      void expectMenu(List<String> expected) {
        expect(
          tester
              .widgetList<Text>(
                find.descendant(of: menuItems, matching: find.byType(Text)),
              )
              .map((text) => text.data),
          orderedEquals(expected),
        );
      }

      Future<void> open({bool secondary = false}) async {
        if (secondary) {
          await tester.tap(
            entry,
            buttons: kSecondaryMouseButton,
            kind: PointerDeviceKind.mouse,
          );
        } else {
          await tester.longPress(entry);
        }
        await tester.pumpAndSettle();
      }

      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      await open(secondary: true);
      expectMenu([strings.pinNavigation, strings.enablePlugin]);
      expect(custom, findsNothing);
      expect(
        find.descendant(of: toggle, matching: find.text(strings.enablePlugin)),
        findsOneWidget,
      );
      await captureWidgetScreenshot(
        tester,
        root,
        'navigation-plugin-menu-disabled',
      );
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(bridge.status, BridgeStatus.active, reason: bridge.error);
      expect(plus, findsOneWidget);

      await open();
      expectMenu([
        strings.pinNavigation,
        strings.disablePlugin,
        'Create group',
        'Friend requests',
      ]);
      expect(find.byKey(const ValueKey('navigation-plugins')), findsOneWidget);
      expect(
        find.descendant(of: toggle, matching: find.text(strings.disablePlugin)),
        findsOneWidget,
      );
      expect(custom, findsOneWidget);
      expect(find.text('Create group'), findsOneWidget);
      expect(find.text('Plugin management'), findsNothing);
      expect(find.text('Add friends'), findsNothing);
      await captureWidgetScreenshot(
        tester,
        root,
        'navigation-plugin-menu-enabled',
      );
      final observed = bridge.view!;
      await bridge.dispatch(observed.actions.first, observedView: observed);
      await tester.pump();
      await tester.tap(custom);
      await tester.pumpAndSettle();
      expect(connection.actions, ['create-group']);

      await open(secondary: true);
      expectMenu([
        strings.pinNavigation,
        strings.disablePlugin,
        'Create group',
        'Friend requests',
      ]);
      await tester.tap(custom);
      await tester.pumpAndSettle();
      expect(connection.actions, ['create-group', 'requests']);

      await tester.tap(plus);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('plugin-choose-image')), findsOneWidget);
      expect(find.byKey(const ValueKey('plugin-choose-file')), findsOneWidget);
      await captureWidgetScreenshot(
        tester,
        root,
        'navigation-chat-attachment-menu',
      );
      await tester.tap(plus);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-toolbar-menu')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('plugin-toolbar-add-contacts')),
        findsOneWidget,
      );
      await tester.tapAt(const Offset(800, 400));
      await tester.pumpAndSettle();

      await open();
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(bridge.status, BridgeStatus.disconnected);
      expect(plus, findsNothing);
      await open(secondary: true);
      expectMenu([strings.pinNavigation, strings.enablePlugin]);
      expect(custom, findsNothing);
      expect(
        find.descendant(of: toggle, matching: find.text(strings.enablePlugin)),
        findsOneWidget,
      );
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('folder members drag out and back with mouse and touch', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    const alpha = 'dev.example.alpha';
    const beta = 'dev.example.beta';
    final store = _PreferenceStore();
    final preferences = await PresentationPreferences.load(storage: store);
    addTearDown(preferences.dispose);
    await preferences.editFolder(
      null,
      NavigationFolder('Work', [alpha, beta]),
      registered: {alpha, beta},
    );
    final bridge = ClientBridge(connection: _InstallConnection());
    bridge.library.items = [
      for (final (id, title) in [(alpha, 'Alpha'), (beta, 'Beta')])
        InstalledPlugin(id, '0.1.1', 'a' * 64, true, navigationLabel: title),
    ];
    final folder = find.byKey(const ValueKey('navigation-folder-$alpha'));
    final member = find.byKey(const ValueKey('folder-member-$beta'));
    final shortcut = find.byKey(const ValueKey('navigation-$beta'));
    for (final (size, kind) in [
      (const Size(1280, 900), PointerDeviceKind.mouse),
      (const Size(390, 720), PointerDeviceKind.touch),
    ]) {
      tester.view.physicalSize = size;
      await tester.pumpWidget(
        EkdysClient(bridge: bridge, preferences: preferences),
      );
      await tester.pumpAndSettle();
      await tester.tap(folder);
      await tester.pumpAndSettle();
      final start = tester.getCenter(member);
      final outside = Offset(size.width / 2, size.height / 4);

      Future<TestGesture> dragOut() async {
        final drag = await tester.startGesture(start, kind: kind);
        await tester.pump(const Duration(milliseconds: 650));
        await drag.moveTo(outside);
        await tester.pump();
        return drag;
      }

      final returned = await dragOut();
      await returned.moveTo(start);
      await tester.pump();
      await returned.up();
      await tester.pumpAndSettle();
      final cancelled = await dragOut();
      await cancelled.cancel();
      await tester.pumpAndSettle();
      expect(member, findsOneWidget);
      expect(preferences.folders.single.members, [alpha, beta]);
      expect(shortcut, findsNothing);

      final ontoFolder = await dragOut();
      await ontoFolder.moveTo(tester.getCenter(folder));
      await tester.pump();
      await ontoFolder.up();
      await tester.pumpAndSettle();
      expect(preferences.folders.single.members, [alpha, beta]);
      if (member.evaluate().isEmpty) {
        await tester.tap(folder);
        await tester.pumpAndSettle();
      }

      final moved = await dragOut();
      await moved.up();
      await tester.pumpAndSettle();
      expect(member, findsNothing);
      expect(shortcut, findsOneWidget);
      expect(preferences.folders.single.members, [alpha]);
      final saved = await PresentationPreferences.load(storage: store);
      expect(saved.folders.single.members, [alpha]);
      saved.dispose();

      await longPressDrag(tester, shortcut, folder);
      expect(
        find.byKey(const ValueKey('navigation-folder-name')),
        findsNothing,
      );
      expect(preferences.folders.single.members, [alpha, beta]);
      expect(shortcut, findsNothing);
    }
    final saved = await PresentationPreferences.load(storage: store);
    expect(saved.folders.single.members, [alpha, beta]);
    saved.dispose();
  });

  testWidgets('navigation and status orders persist across app relaunch', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1280, 900);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final store = _PreferenceStore();
    Future<void> start(String plugin) async {
      final preferences = await PresentationPreferences.load(storage: store);
      addTearDown(preferences.dispose);
      final bridge = ClientBridge()
        ..status = BridgeStatus.active
        ..plugin = plugin
        ..view = const PluginView(
          1,
          'Content',
          [PluginAction('increment', 'Increment')],
          statusItems: [
            PluginStatusItem('count', 'Count: 0', action: 'increment'),
            PluginStatusItem('ready', 'Ready'),
          ],
        );
      await tester.pumpWidget(
        EkdysClient(bridge: bridge, preferences: preferences),
      );
      await tester.pumpAndSettle();
    }

    Future<void> restart(String plugin) async {
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();
      await start(plugin);
    }

    final server = find.byKey(const ValueKey('status-server'));
    final bandwidth = find.byKey(const ValueKey('status-bandwidth'));
    final count = find.byKey(const ValueKey('plugin-status-count'));
    final ready = find.byKey(const ValueKey('plugin-status-ready'));
    final plugins = find.byKey(const ValueKey('navigation-plugins'));
    final settings = find.byKey(const ValueKey('navigation-settings'));
    final toggle = find.byKey(const ValueKey('toggle-plugin-status'));
    double x(Finder item) => tester.getCenter(item).dx;
    double y(Finder item) => tester.getCenter(item).dy;

    await start('dev.ekdys.first');
    expect(bandwidth, findsOneWidget);
    expect(x(toggle), lessThan(x(count)));
    expect(x(ready), lessThan(x(server)));
    expect(x(server), lessThan(x(bandwidth)));
    expect(
      find.descendant(
        of: settings,
        matching: find.byIcon(Icons.settings_outlined),
      ),
      findsOneWidget,
    );
    expect(x(count), lessThan(x(ready)));
    expect(y(plugins), lessThan(y(settings)));
    final toggleBefore = x(toggle);
    final bandwidthBefore = x(bandwidth);
    await longPressDrag(tester, ready, count);
    await longPressDrag(tester, plugins, settings);
    expect(x(toggle), toggleBefore);
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(count, findsNothing);
    expect(ready, findsNothing);
    expect(x(toggle), toggleBefore);
    expect(x(bandwidth), bandwidthBefore);
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(server, findsOneWidget);
    expect(x(ready), lessThan(x(count)));
    expect(y(settings), lessThan(y(plugins)));
    await tester.tap(settings);
    await tester.pumpAndSettle();
    expect(count, findsNothing);
    expect(ready, findsNothing);

    final persisted = await PresentationPreferences.load(storage: store);
    await persisted.hidePluginStatus('dev.ekdys.first', true);
    await restart('dev.ekdys.first');
    expect(count, findsNothing);
    expect(toggle, findsNothing);
    expect(server, findsOneWidget);
    expect(bandwidth, findsOneWidget);
    await persisted.hidePluginStatus('dev.ekdys.first', false);
    persisted.dispose();
    await restart('dev.ekdys.second');
    expect(bandwidth, findsOneWidget);
    expect(x(count), lessThan(x(ready)));
    expect(y(settings), lessThan(y(plugins)));
    await restart('dev.ekdys.first');
    expect(x(ready), lessThan(x(count)));
    tester.view.physicalSize = const Size(390, 640);
    await tester.pumpAndSettle();
    expect(server, findsNothing);
    expect(bandwidth, findsNothing);
    expect(x(settings), lessThan(x(plugins)));
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
  });
  testWidgets(
    'language, theme mode, sidebar, privacy and shortcuts restore on relaunch',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 900);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final store = _PreferenceStore();
      final before = await PresentationPreferences.load(storage: store);
      addTearDown(before.dispose);
      expect(before.screenPrivacy, isFalse);
      await before.saveKeymap(
        ClientKeymap.read({'settings': 'Primary+K', 'plugins': ''}),
      );

      final privacyChanges = <bool>[];
      const native = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(native, (call) async {
        switch (call.method) {
          case 'screenPrivacyCoverage':
            return 'scene';
          case 'setScreenPrivacy':
            privacyChanges.add(call.arguments as bool);
            return null;
          default:
            throw MissingPluginException();
        }
      });
      addTearDown(() => messenger.setMockMethodCallHandler(native, null));
      final initialPrivacy = await ScreenPrivacy.restore(before.screenPrivacy);
      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(),
          preferences: before,
          screenPrivacy: initialPrivacy,
        ),
      );
      await tester.drag(
        find.byKey(const ValueKey('resize-navigation-edge')),
        const Offset(-98, 0),
      );
      await tester.pumpAndSettle();
      expect(before.sidebarWidth, 110);
      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      final toggle = find.byKey(const ValueKey('settings-screen-privacy'));
      final shield = find.byKey(const ValueKey('status-screen-privacy'));
      expect(shield, findsNothing);
      expect(toggle.hitTestable(), findsOneWidget);
      expect(tester.widget<Switch>(toggle).value, isFalse);
      final title = ClientStrings.resolve(const Locale('en')).screenPrivacy;
      await tester.tap(find.text(title));
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle).value, isFalse);
      expect(privacyChanges, [false]);
      final help = find.byTooltip(
        ClientStrings.resolve(const Locale('en')).screenPrivacyScene,
      );
      await tester.tap(help);
      await tester.pumpAndSettle();
      expect(
        find.textContaining('Screenshots are still possible.'),
        findsOneWidget,
      );
      await tester.tapAt(const Offset(8, 8));
      await tester.pumpAndSettle();
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle).value, isTrue);
      expect(privacyChanges, [false, true]);
      expect(shield, findsOneWidget);
      expect(find.byTooltip('Screen privacy on'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('theme-dark')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('language-select')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('简体中文').last);
      await tester.pumpAndSettle();
      expect(find.text('外观'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('toggle-navigation')));
      await tester.pumpAndSettle();
      expect(before.sidebarHidden, isTrue);
      tester.view.physicalSize = const Size(390, 640);
      await tester.pumpAndSettle();
      expect(shield, findsNothing);
      expect(find.text('防窥模式').hitTestable(), findsOneWidget);
      expect(toggle.hitTestable(), findsOneWidget);
      tester.view.physicalSize = const Size(1280, 900);
      await tester.pumpWidget(const SizedBox.shrink());
      await tester.pumpAndSettle();

      final after = await PresentationPreferences.load(storage: store);
      addTearDown(after.dispose);
      expect(
        after.keymap.bindings[ClientCommand.settings]!.source,
        'Primary+K',
      );
      expect(after.keymap.bindings[ClientCommand.plugins], isNull);
      expect(after.sidebarWidth, 110);
      expect(after.sidebarHidden, isTrue);
      expect(after.screenPrivacy, isTrue);

      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(),
          preferences: after,
          screenPrivacy: await ScreenPrivacy.restore(after.screenPrivacy),
        ),
      );
      await tester.pumpAndSettle();
      final app = tester.widget<MaterialApp>(find.byType(MaterialApp));
      expect(app.locale?.toLanguageTag(), 'zh');
      expect(app.themeMode, ThemeMode.dark);
      expect(find.byType(ClientNavigation), findsNothing);
      await tester.sendKeyDownEvent(LogicalKeyboardKey.controlLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyB);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.controlLeft);
      await tester.pumpAndSettle();
      expect(after.sidebarHidden, isFalse);
      expect(
        tester.widget<ClientNavigation>(find.byType(ClientNavigation)).compact,
        isTrue,
      );
      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle).value, isTrue);
      expect(shield, findsOneWidget);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(tester.widget<Switch>(toggle).value, isFalse);
      expect(shield, findsNothing);
      expect(privacyChanges, [false, true, true, false]);
      final disabled = await PresentationPreferences.load(storage: store);
      addTearDown(disabled.dispose);
      expect(disabled.screenPrivacy, isFalse);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );
  testWidgets('Linux hides screen privacy without native protection', (
    tester,
  ) async {
    debugDefaultTargetPlatformOverride = TargetPlatform.linux;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1280, 900);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    const native = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    addTearDown(() => messenger.setMockMethodCallHandler(native, null));
    final preferences = PresentationPreferences();
    addTearDown(preferences.dispose);
    await preferences.setScreenPrivacy(true, (_) async {});
    final commands = <Object?>[];
    for (final result in ['unsupported', null, 'missing']) {
      messenger.setMockMethodCallHandler(native, (call) async {
        if (call.method == 'setScreenPrivacy') commands.add(call.arguments);
        if (call.method == 'screenPrivacyCoverage' && result != 'missing') {
          return result;
        }
        throw MissingPluginException();
      });
      final privacy = await ScreenPrivacy.restore(preferences.screenPrivacy);
      expect(privacy, isNull);
      if (result != 'missing') continue;
      await tester.pumpWidget(
        EkdysClient(
          bridge: ClientBridge(),
          preferences: preferences,
          screenPrivacy: privacy,
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('settings-screen-privacy')),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('status-screen-privacy')), findsNothing);
      expect(find.text('Screen privacy could not be confirmed.'), findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    }
    expect(commands, isEmpty);
    expect(preferences.screenPrivacy, isTrue);
  });

  testWidgets('screen privacy retries an unconfirmed startup restore', (
    tester,
  ) async {
    const native = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    final preferences = PresentationPreferences();
    addTearDown(preferences.dispose);
    await preferences.setScreenPrivacy(true, (_) async {});

    var available = false;
    var calls = 0;
    messenger.setMockMethodCallHandler(native, (call) async {
      switch (call.method) {
        case 'screenPrivacyCoverage':
          return available ? 'window' : null;
        case 'setScreenPrivacy':
          expect(call.arguments, true);
          if (++calls == 1) {
            throw PlatformException(code: 'screen_privacy_unavailable');
          }
          return null;
        default:
          throw MissingPluginException();
      }
    });
    addTearDown(() => messenger.setMockMethodCallHandler(native, null));
    expect(await ScreenPrivacy.restore(preferences.screenPrivacy), isNull);
    expect(preferences.screenPrivacy, isTrue);
    available = true;
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1280, 900);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final privacy = await ScreenPrivacy.restore(preferences.screenPrivacy);
    await tester.pumpWidget(
      EkdysClient(
        bridge: ClientBridge(),
        preferences: preferences,
        screenPrivacy: privacy,
      ),
    );
    await tester.pumpAndSettle();
    final shield = find.byKey(const ValueKey('status-screen-privacy'));
    expect(shield, findsNothing);
    await tester.tap(find.byKey(const ValueKey('navigation-settings')));
    await tester.pumpAndSettle();
    final toggle = find.byKey(const ValueKey('settings-screen-privacy'));
    expect(tester.widget<Switch>(toggle).value, isFalse);
    expect(find.text('Screen privacy could not be confirmed.'), findsWidgets);
    expect(preferences.screenPrivacy, isTrue);
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(tester.widget<Switch>(toggle).value, isTrue);
    expect(shield, findsOneWidget);
    expect(calls, 2);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test('plugin contributions agree with the shared widget fixtures', () {
    final fixtures = jsonDecode(
      File('../../tests/fixtures/widgets.json').readAsStringSync(),
    ) as List;
    for (final fixture in fixtures.where(
      (entry) =>
          (entry['name'] as String).startsWith('tray ') ||
          (entry['name'] as String).startsWith('status ') ||
          (entry['name'] as String).startsWith('badge ') ||
          (entry['name'] as String).startsWith('input ') ||
          (entry['name'] as String).startsWith('items ') ||
          (entry['name'] as String).startsWith('conversation ') ||
          (entry['name'] as String).startsWith('dialog ') ||
          (entry['name'] as String).startsWith('navigation '),
    )) {
      final snapshot =
          jsonDecode(fixture['text'] as String) as Map<String, dynamic>;
      PluginView parse() =>
          PluginView.parse({'revision': 1, 'view': snapshot['view']});
      if (fixture['valid'] == true) {
        expect(parse, returnsNormally, reason: fixture['name'] as String);
      } else {
        expect(parse, throwsFormatException, reason: fixture['name'] as String);
      }
    }
  });
  WidgetController.hitTestWarningShouldBeFatal = true;
  testWidgets('plugin pages split on wide screens and open inline on phones', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1280, 800);
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = _WorkspaceBridge();
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final workspace = find.byType(PluginWorkspace);
    final pages = find.byKey(const ValueKey('plugin-pages'));
    final input = find.byKey(const ValueKey('plugin-input'));
    final bob = find.byKey(const ValueKey('plugin-page-bob'));
    final back = find.byKey(const ValueKey('plugin-page-back'));
    expect(find.text('Message for alice'), findsOneWidget);
    expect(tester.getRect(pages).right, lessThan(tester.getRect(input).left));
    expect(
      tester.getRect(workspace).bottom - tester.getRect(input).bottom,
      closeTo(12, 2),
    );
    await tester.tap(bob);
    await tester.pumpAndSettle();
    expect(find.text('Message for bob'), findsOneWidget);
    expect(tester.widget<ListTile>(bob).selected, isTrue);

    tester.view.physicalSize = const Size(390, 700);
    await tester.pumpAndSettle();
    expect(back, findsOneWidget);
    await tester.tap(back);
    await tester.pumpAndSettle();
    expect(pages, findsOneWidget);
    expect(input, findsNothing);
    expect(find.text('Message for bob'), findsNothing);
    await tester.tap(bob);
    await tester.pumpAndSettle();
    expect(pages, findsNothing);
    expect(find.text('Message for bob'), findsOneWidget);
    expect(
      tester.getRect(workspace).bottom - tester.getRect(input).bottom,
      closeTo(12, 2),
    );
    await tester.binding.handlePopRoute();
    await tester.pumpAndSettle();
    expect(pages, findsOneWidget);
    expect(tester.takeException(), isNull);
  });
  testWidgets(
    'plugin list actions remain reachable with no selected row at both widths',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 640);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final bridge = _WorkspaceBridge()
        ..view = PluginView.parse({
          'revision': 1,
          'view': {
            'text': 'Received requests',
            'actions': [
              {'id': 'sent-friend-requests', 'label': 'Sent requests'},
              {'id': 'refresh-friend-requests', 'label': 'Refresh requests'},
              {'id': 'close-dialog', 'label': 'Close'},
            ],
            'navigation': {
              'id': 'show-request',
              'label': 'Received requests',
              'emptyText': 'No received requests',
              'selected': null,
              'items': [],
            },
          },
        });
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: PluginWorkspace(
              bridge: bridge,
              strings: ClientStrings.resolve(const Locale('en')),
            ),
          ),
        ),
      );
      for (final width in [320.0, 1120.0]) {
        tester.view.physicalSize = Size(width, 640);
        await tester.pumpAndSettle();
        expect(find.text('Received requests'), findsOneWidget);
        expect(find.text('No received requests'), findsOneWidget);
        for (final action in [
          'sent-friend-requests',
          'refresh-friend-requests',
          'close-dialog',
        ]) {
          await tester.tap(find.byKey(ValueKey('action-$action')));
          expect(bridge.dispatchedAction, action);
        }
      }
      expect(tester.takeException(), isNull);
    },
  );
  testWidgets(
    'conversation toolbar filters and keeps the phone composer compact',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = _WorkspaceBridge(
        conversation: true,
        imageControls: (
          read: 'open-image',
          send: 'send-attachment',
          label: 'Send image',
          maxBytes: 4608,
          maxCount: 4,
          pageTransfer: false,
          formats: ['png', 'txt', 'csv', 'json'],
        ),
      );
      final store = _PreferenceStore();
      final preferences = await PresentationPreferences.load(storage: store);
      addTearDown(preferences.dispose);
      await tester.pumpWidget(
        EkdysClient(bridge: bridge, preferences: preferences),
      );
      await tester.pumpAndSettle();

      final search = find.byKey(const ValueKey('plugin-page-search'));
      final clearSearch = find.byKey(const ValueKey('plugin-clear-search'));
      final toolbar = find.byKey(const ValueKey('plugin-toolbar-menu'));
      final headerAction = find.byKey(
        const ValueKey('plugin-header-conversation-options'),
      );
      final alice = find.byKey(const ValueKey('plugin-page-alice'));
      final bob = find.byKey(const ValueKey('plugin-page-bob'));
      final input = find.byKey(const ValueKey('plugin-input'));
      final sendOptions = find.byKey(const ValueKey('plugin-send-attachment'));
      final send = find.byKey(const ValueKey('plugin-submit'));
      final edge = find.byKey(const ValueKey('resize-conversation-edge'));
      final editorGrip = find.byKey(
        const ValueKey('resize-conversation-editor'),
      );
      final unread = find.descendant(of: alice, matching: find.text('999+'));
      final date = MaterialLocalizations.of(tester.element(alice))
          .formatShortDate(DateTime(2020, 11, 25));
      final time = find.descendant(of: alice, matching: find.text(date));
      expect(unread, findsOneWidget);
      expect(time, findsOneWidget);
      final semantics = tester.ensureSemantics();
      try {
        expect(
          find.bySemanticsLabel(RegExp('Unread messages: 1007')),
          findsOneWidget,
        );
      } finally {
        semantics.dispose();
      }
      expect(find.descendant(of: bob, matching: find.text('0')), findsNothing);
      final desktopHeight = tester.getSize(input).height;
      await tester.enterText(input, 'Keep editing during resize');
      await tester.drag(
        editorGrip,
        const Offset(0, -1200),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      final expandedHeight = tester.getSize(input).height;
      expect(expandedHeight, greaterThan(desktopHeight + 100));
      expect(expandedHeight, lessThanOrEqualTo(320));
      expect(
        tester.widget<TextField>(input).controller!.text,
        'Keep editing during resize',
      );
      expect(find.text('Message for alice'), findsOneWidget);
      final savedExpansion = preferences.conversationEditorExpansion;
      tester.view.physicalSize = const Size(1280, 420);
      await tester.pumpAndSettle();
      expect(tester.getSize(input).height, lessThan(expandedHeight));
      expect(preferences.conversationEditorExpansion, savedExpansion);
      await tester.drag(
        editorGrip,
        const Offset(0, 800),
        kind: PointerDeviceKind.touch,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(input).height, desktopHeight);
      expect(preferences.conversationEditorExpansion, 0);
      tester.view.physicalSize = const Size(1280, 800);
      await tester.pumpAndSettle();
      await tester.drag(editorGrip, const Offset(0, -105));
      await tester.pumpAndSettle();
      expect(
        tester.getRect(input).bottom,
        lessThanOrEqualTo(tester.getRect(send).top),
      );
      expect(
        tester.getRect(sendOptions).right,
        lessThanOrEqualTo(tester.getRect(send).left),
      );
      expect(
        tester.getRect(search).right,
        lessThan(tester.getRect(toolbar).left),
      );
      expect(find.byKey(const ValueKey('action-add-friend')), findsNothing);
      expect(
        find.byKey(const ValueKey('action-conversation-options')),
        findsNothing,
      );
      expect(
        find.byKey(const ValueKey('entry-indicator-alice')),
        findsOneWidget,
      );
      expect(find.byKey(const ValueKey('entry-indicator-bob')), findsNothing);
      final aliceName = find.descendant(
        of: alice,
        matching: find.text('Alice'),
      );
      final preview = find.descendant(
        of: alice,
        matching: find.text('First conversation'),
      );
      expect(
        tester.getCenter(preview).dy,
        greaterThan(tester.getCenter(aliceName).dy),
      );
      expect(
        tester.getCenter(time).dy,
        closeTo(tester.getCenter(aliceName).dy, 2),
      );
      expect(
        tester.getRect(headerAction).bottom,
        lessThan(tester.getRect(input).top),
      );
      expect(
        tester.getRect(headerAction).left,
        greaterThan(tester.getRect(toolbar).right),
      );
      expect(
        find.descendant(
          of: headerAction,
          matching: find.byIcon(Icons.more_horiz_rounded),
        ),
        findsOneWidget,
      );
      await tester.tap(headerAction);
      expect(bridge.dispatchedAction, 'conversation-options');
      await tester.tap(toolbar);
      await tester.pumpAndSettle();
      final toolbarItem = find.byKey(
        const ValueKey('plugin-toolbar-add-friend'),
      );
      expect(
        find.descendant(
          of: toolbarItem,
          matching: find.byIcon(Icons.person_add_alt_1_outlined),
        ),
        findsOneWidget,
      );
      expect(tester.getSize(toolbarItem).width, greaterThanOrEqualTo(160));
      expect(
        tester.getRect(toolbarItem).right,
        closeTo(tester.getRect(toolbar).right, 12),
      );
      await tester.tap(toolbarItem);
      await tester.pumpAndSettle();
      expect(bridge.dispatchedAction, 'add-friend');
      bridge.pluginConnection = PluginConnectionMode.foreground;
      bridge.show('alice', pending: 2);
      await tester.pumpAndSettle();
      expect(
        find.descendant(of: toolbar, matching: find.text('2')),
        findsOneWidget,
      );
      final plus = find.descendant(
        of: toolbar,
        matching: find.byIcon(Icons.add_rounded),
      );
      final plusBadge = find.descendant(of: toolbar, matching: find.text('2'));
      expect(
        tester.getCenter(plusBadge).dx,
        greaterThan(tester.getCenter(plus).dx + 8),
      );
      expect(
        tester.getCenter(plusBadge).dy,
        lessThan(tester.getCenter(plus).dy - 5),
      );
      expect(find.text('Add friends · 2 pending'), findsNothing);
      await tester.tap(toolbar);
      await tester.pumpAndSettle();
      final badge = find.byKey(
        const ValueKey('plugin-toolbar-badge-add-friend'),
      );
      expect(
        find.descendant(of: badge, matching: find.text('2')),
        findsOneWidget,
      );
      await tester.tap(toolbarItem);
      await tester.pumpAndSettle();
      bridge.show('alice', pending: 0);
      await tester.pumpAndSettle();
      expect(
        find.descendant(of: toolbar, matching: find.text('2')),
        findsNothing,
      );
      expect(find.text('Add friends · 2 pending'), findsNothing);
      await tester.enterText(search, 'absent');
      await tester.pumpAndSettle();
      expect(find.text('No matching conversations'), findsOneWidget);
      expect(find.text('Message for alice'), findsOneWidget);
      expect(find.byTooltip('Clear conversation search'), findsOneWidget);
      await tester.enterText(search, '  BOB  ');
      await tester.pumpAndSettle();
      expect(alice, findsNothing);
      expect(bob, findsOneWidget);
      final pages = find.byKey(const ValueKey('plugin-pages'));
      await tester.drag(
        edge,
        const Offset(-400, 0),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(pages).width, 200);
      await tester.drag(
        edge,
        const Offset(600, 0),
        kind: PointerDeviceKind.touch,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(pages).width, 420);
      final restored = await PresentationPreferences.load(storage: store);
      addTearDown(restored.dispose);
      expect(restored.conversationListWidth, 420);
      expect(restored.conversationEditorExpansion, closeTo(105, 1));
      expect(alice, findsNothing);
      expect(bob, findsOneWidget);
      expect(
        find.byKey(const ValueKey('conversation-group-bob')),
        findsOneWidget,
      );

      tester.view.physicalSize = const Size(390, 700);
      await tester.pumpAndSettle();
      expect(edge, findsNothing);
      expect(editorGrip, findsNothing);
      expect(search, findsOneWidget);
      expect(alice, findsNothing);
      expect(input, findsNothing);
      expect(
        find.byKey(const ValueKey('conversation-group-bob')),
        findsOneWidget,
      );
      await tester.tap(bob);
      await tester.pumpAndSettle();
      expect(search, findsNothing);
      expect(headerAction, findsOneWidget);
      expect(find.text('Message for bob'), findsOneWidget);
      final compactHeight = tester.getSize(input).height;
      expect(compactHeight, lessThan(desktopHeight));
      expect(tester.widget<TextField>(input).maxLines, 3);
      final composer = find.byKey(const ValueKey('plugin-compact-composer'));
      expect(composer, findsOneWidget);
      await tester.enterText(input, List.filled(12, 'draft').join(' '));
      await tester.pumpAndSettle();
      expect(tester.getSize(input).height, greaterThan(compactHeight));
      expect(find.text('Message for bob'), findsOneWidget);
      expect(tester.getRect(composer).contains(tester.getCenter(send)), isTrue);
      expect(tester.widget<IconButton>(send).onPressed, isNotNull);
      expect(editorGrip, findsNothing);
      final editorBounds = tester.getRect(input);
      final attachmentBounds = tester.getRect(sendOptions);
      final sendBounds = tester.getRect(send);
      expect(tester.getSize(composer).width, 382);
      expect(editorBounds.left, attachmentBounds.right);
      expect(editorBounds.right, sendBounds.left);
      expect(editorBounds.bottom, attachmentBounds.bottom);
      expect(editorBounds.bottom, sendBounds.bottom);
      expect(attachmentBounds.size, const Size.square(44));
      expect(sendBounds.size, const Size.square(44));
      expect(tester.widget<IconButton>(sendOptions).onPressed, isNotNull);
      await tester.tap(find.byKey(const ValueKey('plugin-page-back')));
      await tester.pumpAndSettle();
      expect(search, findsOneWidget);
      expect(headerAction, findsNothing);
      expect(alice, findsNothing);
      expect(bob, findsOneWidget);
      await tester.tap(clearSearch);
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(search).controller!.text, isEmpty);
      expect(clearSearch, findsNothing);
      expect(alice, findsOneWidget);
      expect(bob, findsOneWidget);
      expect(unread, findsOneWidget);
      expect(time, findsOneWidget);
      expect(tester.takeException(), isNull);
    },
  );
  testWidgets(
    'conversation entry actions and recent order use the current list',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(390, 700);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = _WorkspaceBridge(conversation: true);

      void list({required bool alicePinned}) {
        bridge.view = PluginView.parse({
          'revision': bridge.view!.revision + 1,
          'view': {
            'text': '',
            'actions': [],
            'layout': 'conversation',
            'navigation': {
              'id': 'choose',
              'label': 'Conversations',
              'emptyText': 'Empty',
              'selected': null,
              'recentFirst': true,
              'pinned': ['group', if (alicePinned) 'alice'],
              'items': [
                {'id': 'new-friend', 'label': 'New friend'},
                {
                  'id': 'alice',
                  'label': 'Alice',
                  'lastMessageAt': 1720000000000,
                },
                {
                  'id': 'group',
                  'label': 'Project',
                  'lastMessageAt': 1710000000000,
                },
                {'id': 'bob', 'label': 'Bob', 'lastMessageAt': 1730000000000},
              ],
              'entryActions': [
                {
                  'id': alicePinned ? 'unpin' : 'pin',
                  'label': alicePinned ? 'Unpin' : 'Pin',
                  'items': ['alice'],
                },
                {
                  'id': 'remove',
                  'label': 'Delete friend',
                  'items': ['alice', 'new-friend'],
                  'destructive': true,
                },
              ],
            },
          },
        });
        bridge.notifyListeners();
      }

      Finder row(String id) => find.byKey(ValueKey('plugin-page-$id'));
      Finder action(String id) =>
          find.byKey(ValueKey('plugin-entry-$id-alice'));
      final confirm = find.byKey(const ValueKey('plugin-confirm-entry-action'));
      final revealed = find.byKey(
        const ValueKey('plugin-revealed-entry-alice'),
      );
      double top(String id) => tester.getTopLeft(row(id)).dy;

      Future<void> swipe(Finder target) async {
        await tester.drag(target, const Offset(-100, 0));
        await tester.pumpAndSettle();
      }

      list(alicePinned: false);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      expect(top('group'), lessThan(top('bob')));
      expect(top('bob'), lessThan(top('alice')));
      expect(top('alice'), lessThan(top('new-friend')));
      expect(tester.getSize(row('alice')).height, greaterThanOrEqualTo(62));
      await tester.drag(row('alice'), const Offset(100, 0));
      await tester.pumpAndSettle();
      expect(revealed, findsNothing);
      await swipe(row('group'));
      expect(
        find.byKey(const ValueKey('plugin-entry-remove-group')),
        findsNothing,
      );
      expect(tester.widget<FilledButton>(action('remove')).onPressed, isNull);
      await swipe(row('alice'));
      expect(bridge.entryAction, isNull);
      expect(
        tester.getRect(revealed).right,
        lessThan(tester.getRect(action('pin')).left),
      );
      await tester.tap(revealed);
      await tester.pumpAndSettle();
      expect(revealed, findsNothing);
      expect(tester.widget<FilledButton>(action('remove')).onPressed, isNull);
      await swipe(row('alice'));
      expect(
        tester.getRect(action('pin')).right,
        closeTo(tester.getRect(action('remove')).left, 1),
      );
      await tester.tap(action('remove'));
      await tester.pumpAndSettle();
      expect(confirm, findsOneWidget);
      await tester.tap(find.text('Cancel'));
      await tester.pumpAndSettle();
      expect(bridge.entryAction, isNull);
      await swipe(row('alice'));
      await tester.tap(action('pin'));
      await tester.pumpAndSettle();
      expect(bridge.entryAction, ('pin', 'alice'));
      list(alicePinned: true);
      tester.view.physicalSize = const Size(1120, 740);
      await tester.pumpAndSettle();
      expect(top('alice'), lessThan(top('group')));
      expect(top('group'), lessThan(top('bob')));

      await swipe(row('alice'));
      expect(
        tester.getRect(revealed).right,
        lessThan(tester.getRect(action('unpin')).left),
      );
      await tester.tap(action('remove'));
      await tester.pumpAndSettle();
      list(alicePinned: true);
      await tester.pumpAndSettle();
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      expect(bridge.entryAction, ('pin', 'alice'));

      await swipe(row('alice'));
      await tester.tap(action('remove'));
      await tester.pumpAndSettle();
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      expect(bridge.entryAction, ('remove', 'alice'));
      expect(tester.takeException(), isNull);
    },
  );

  test(
    'hiding interrupts reads without a control and blocks new user actions',
    () async {
      final runtime = _AttachmentPauseConnection(paged: true);
      final bridge = ClientBridge(connection: runtime);
      addTearDown(bridge.dispose);
      await bridge.enable(
        InstalledPlugin('dev.example.fixture', '0.1.1', 'a' * 64, true),
      );
      final view = bridge.view!;
      Future<AttachmentContent?> read() =>
          bridge.readAttachment(view, view.items.single, current: () => true);
      final download = read();
      await runtime.firstReadStarted.future.timeout(const Duration(seconds: 2));
      bridge.hidden = true;
      bridge.hidden = false;
      runtime.firstRead.complete();
      expect(await download, isNull);
      bridge.hidden = true;
      expect(await read(), isNull);
      expect(await bridge.submit(view, 'Hello'), isFalse);
      expect(runtime.actions, ['file:0:page']);
      expect(bridge.status, BridgeStatus.active);
      expect(bridge.busy, isFalse);
    },
  );

  for (final outcome in [
    'resume',
    'page',
    'revoke',
    'cancel',
    'dispose',
    'switch',
  ]) {
    test('a paused download yields to text then handles $outcome', () async {
      final runtime = _AttachmentPauseConnection(
        paged: outcome == 'page' || outcome == 'revoke',
      );
      final first = runtime.paged ? 'file:0:page' : 'file:0';
      final bridge = ClientBridge(connection: runtime);
      final control = AttachmentTransferControl();
      addTearDown(bridge.dispose);
      if (outcome != 'dispose') addTearDown(control.dispose);
      await bridge.enable(
        InstalledPlugin('dev.example.fixture', '0.1.1', 'a' * 64, true),
      );
      expect(bridge.status, BridgeStatus.active);
      final view = bridge.view!;
      final idle = Completer<void>();
      bridge.addListener(() {
        if (!bridge.busy && bridge.attachmentInProgress && !idle.isCompleted) {
          idle.complete();
        }
      });
      final download = bridge.readAttachment(
        view,
        view.items.single,
        current: () => true,
        control: control,
      );
      await runtime.firstReadStarted.future.timeout(const Duration(seconds: 2));
      control.togglePause();
      runtime.firstRead.complete();
      await idle.future.timeout(const Duration(seconds: 2));
      expect(control.progress.bytes, runtime.chunkBytes);
      expect(
        await bridge.readAttachment(
          view,
          view.items.single,
          current: () => true,
        ),
        isNull,
      );
      final sent = bridge.submit(view, 'Hello');
      await runtime.sendingText.future.timeout(const Duration(seconds: 2));
      control.togglePause();
      if (outcome == 'dispose') control.dispose();
      await Future<void>.delayed(Duration.zero);
      expect(runtime.actions, [first, 'Hello']);
      if (outcome == 'cancel') control.cancel();
      if (outcome == 'switch') runtime.conversation = 'bob';
      if (outcome == 'revoke') runtime.pagesRevoked = true;
      if (outcome == 'cancel' || outcome == 'dispose') {
        expect(await download.timeout(const Duration(seconds: 2)), isNull);
        expect(bridge.attachmentInProgress, isFalse);
        expect(bridge.busy, isTrue);
      }
      runtime.sendText.complete();
      expect(await sent, isTrue);
      final result = await download;
      if (outcome == 'resume' || outcome == 'page') {
        expect(result!.bytes, orderedEquals(runtime.bytes));
        await result.close();
        expect(runtime.actions, [
          first,
          'Hello',
          runtime.paged ? 'file:8:page' : 'file:1',
        ]);
        if (runtime.paged) {
          final resumed = bridge.view!;
          for (final cacheOnly in [true, false]) {
            final cached = await bridge.readAttachment(
              resumed,
              resumed.items.single,
              current: () => true,
              cacheOnly: cacheOnly,
            );
            expect(cached!.bytes, orderedEquals(runtime.bytes));
            await cached.close();
          }
          runtime.bytes[0] ^= 1;
          expect(
            await bridge.readAttachment(
              resumed,
              resumed.items.single,
              current: () => true,
            ),
            isNull,
          );
          expect(
            bridge.hasCachedAttachment(resumed, resumed.items.single),
            isFalse,
          );
          expect(runtime.actions.skip(3), ['file:0', 'file:0', 'file:0']);
        }
      } else {
        expect(result, isNull);
        expect(runtime.actions, [first, 'Hello']);
      }
      expect(bridge.attachmentInProgress, isFalse);
    });
  }

  test('large preview reuse verifies a single fragment and never redownloads on denial', () async {
    final runtime = _AttachmentPauseConnection(
      paged: true,
      length: AttachmentContent.blockBytes + 4,
    )..firstRead.complete();
    final bridge = ClientBridge(connection: runtime);
    addTearDown(bridge.dispose);
    await bridge.enable(
      InstalledPlugin('dev.example.fixture', '0.1.1', 'a' * 64, true),
    );
    final view = bridge.view!;
    final item = view.items.single;
    final preview = (await bridge.readAttachment(
      view,
      item,
      current: () => true,
    ))!;
    addTearDown(preview.close);
    expect(preview.bytes, isNull);
    expect(bridge.hasCachedAttachment(view, item), isFalse);
    expect(runtime.actions, [
      for (var i = 0; i < runtime.bytes.length; i += runtime.chunkBytes)
        'file:${i ~/ attachmentPartBytes}:page',
    ]);
    runtime.actions.clear();
    Future<AttachmentContent?> reuse() => bridge.readAttachment(
      view,
      item,
      current: () => true,
      preview: preview,
    );
    final saved = (await reuse())!;
    addTearDown(saved.close);
    expect(saved, isNot(same(preview)));
    expect(saved.bytes, isNull);
    expect(runtime.actions, ['file:0']);
    runtime.bytes[0] ^= 1;
    expect(await reuse(), isNull);
    runtime.bytes[0] ^= 1;
    runtime.denied = true;
    expect(await reuse(), isNull);
    expect(runtime.actions, ['file:0', 'file:0', 'file:0']);
    expect(bridge.attachmentInProgress, isFalse);
    await preview.close();
    expect(
      (await sha256.bind(saved.blocks()).single).toString(),
      item.attachmentSha256,
    );
  });

  test(
    'the image cache shares read-only snapshots for matching contexts',
    () async {
      expect(decodeTransferPage('AQI='), [1, 2]);
      expect(() => decodeTransferPage('AQJ='), throwsFormatException);
      expect(() => decodeTransferPage('AQI'), throwsFormatException);
      final cache = PluginAttachmentCache();
      addTearDown(cache.clear);
      final bytes = Uint8List.fromList([1, 2, 3, 4]);
      final source = AttachmentContent.memory(bytes);
      final firstPart = Uint8List.fromList([1, 2]);
      final digest = source.digest;
      PluginAttachmentKey key(int message, {String conversation = 'first'}) => (
        navigation: 'chat',
        conversation: conversation,
        message: 'm$message',
        digest: digest,
      );
      Future<AttachmentContent?> reuse(
        PluginAttachmentKey key, {
        int length = 4,
        Uint8List? first,
      }) => cache.reuse(key, first ?? firstPart, length, current: () => true);
      cache.store(key(0), source);
      cache.store(key(1), source);
      await source.close();
      expect(await reuse(key(0, conversation: 'second')), isNull);
      final reader = (await reuse(key(0)))!;
      expect(() => reader.bytes![0] = 9, throwsUnsupportedError);
      expect(await reuse(key(1), length: 5), isNull);
      expect(cache.contains(key(1)), isFalse);
      expect(await reuse(key(0), first: Uint8List.fromList([9, 2])), isNull);
      expect(await reuse(key(0)), isNull);
      expect(reader.bytes, [1, 2, 3, 4]);
      await reader.close();
      expect(bytes, everyElement(0));

      final large = AttachmentContent.memory(Uint8List(512 * 1024));
      final entries = [
        for (var i = 0; i <= 16; i++)
          (
            navigation: 'chat',
            conversation: 'first',
            message: 'm$i',
            digest: large.digest,
          ),
      ];
      for (final entry in entries.take(16)) {
        cache.store(entry, large);
      }
      final recent = await reuse(
        entries.first,
        length: large.size,
        first: Uint8List(1),
      );
      expect(recent?.size, large.size);
      await recent?.close();
      cache.store(entries.last, large);
      await large.close();
      expect(cache.contains(entries.first), isTrue);
      expect(cache.contains(entries[1]), isFalse);
      cache.clear();
      expect(cache.contains(entries.last), isFalse);
    },
  );

  testWidgets('image cards decode on demand on wide and narrow layouts', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    await loadScreenshotFonts(tester);
    final root = GlobalKey();
    final image = File('assets/brand/logo.png').readAsBytesSync();
    final other = File('../../plugins/chat-ts/resources/logo.png')
        .readAsBytesSync();
    final directory = Directory.systemTemp.createTempSync(
      'ekdys-image-viewer-',
    );
    const picker = MethodChannel('plugins.flutter.io/file_selector');
    final messenger = tester.binding.defaultBinaryMessenger;
    File? saved;
    addTearDown(() {
      messenger.setMockMethodCallHandler(picker, null);
      directory.deleteSync(recursive: true);
    });
    messenger.setMockMethodCallHandler(picker, (call) async {
      expect(call.method, 'getSavePath');
      expect(call.arguments['suggestedName'], 'holiday-copy.png');
      return saved!.path;
    });
    for (final (width, name) in [(1100.0, 'wide'), (325.0, 'narrow')]) {
      final bridge = _ImageWorkspaceBridge(
        image,
        attachmentBytes: {'m2': other},
      );
      saved = File('${directory.path}/$name.png');
      tester.view.physicalSize = Size(width, 700);
      void showConversation() => bridge.show(
        'alice',
        attachments: (
          read: 'open-image',
          send: 'send-attachment',
          label: 'Send image',
          maxBytes: 8192,
          maxCount: 4,
          pageTransfer: false,
          formats: ['png', 'jpeg', 'txt', 'csv', 'json'],
        ),
        items: [
          const PluginListItem(
            'intro',
            'Here are the images from the chat test.',
            side: PluginMessageSide.incoming,
          ),
          PluginListItem(
            'm1',
            'Image',
            side: PluginMessageSide.incoming,
            attachmentBytes: image.length,
            attachmentName: 'holiday.png',
            attachmentSha256: pluginAttachmentSha256(image),
          ),
          PluginListItem(
            'm2',
            'Image',
            side: PluginMessageSide.outgoing,
            attachmentBytes: other.length,
            attachmentName: 'holiday-copy.png',
            attachmentSha256: pluginAttachmentSha256(other),
            canQuote: true,
            menuAction: const PluginAction('retract', 'Retract'),
          ),
        ],
      );
      showConversation();
      await tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: EkdysClient(
            bridge: bridge,
            themes: await _chatScreenshotTheme(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final entry = find.byKey(const ValueKey('plugin-page-alice'));
      if (entry.hitTestable().evaluate().isNotEmpty) {
        await tester.tap(entry);
        await tester.pumpAndSettle();
        showConversation();
        await tester.pumpAndSettle();
      }
      expect(bridge.reads, 0);
      expect(find.byTooltip('Send image'), findsOneWidget);
      expect(find.text('holiday.png'), findsOneWidget);
      expect(find.text('holiday-copy.png'), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'chat-images-$name');
      final menu = find.descendant(
        of: find.byKey(const ValueKey('plugin-item-m2')),
        matching: find.byType(PopupMenuButton<VoidCallback>),
      );
      expect(menu, findsNothing);
      final outgoing = find.byKey(const ValueKey('plugin-attachment-m2'));
      if (name == 'wide') {
        await tester.tap(
          outgoing,
          kind: PointerDeviceKind.mouse,
          buttons: kSecondaryMouseButton,
        );
      } else {
        await tester.longPress(outgoing);
      }
      await tester.pumpAndSettle();
      expect(bridge.reads, 0);
      expect(find.widgetWithText(MenuItemButton, 'Retract'), findsOneWidget);
      final menuSurface = find.ancestor(
        of: find.text('Retract'),
        matching: find.byWidgetPredicate(
          (widget) =>
              widget is Material &&
              widget.shape is RoundedRectangleBorder &&
              widget.elevation == 3 &&
              widget.shadowColor!.a < 0.25,
        ),
      );
      final shape =
          tester.widget<Material>(menuSurface).shape! as RoundedRectangleBorder;
      expect(shape.side.width, 0.5);
      expect(shape.side.color.a, lessThan(0.2));
      await captureWidgetScreenshot(
        tester,
        root,
        'chat-attachment-actions-$name',
      );
      await tester.tap(find.text('Retract'));
      await tester.pumpAndSettle();
      expect(bridge.messageAction, ('retract', 'm2'));
      final card = find.byKey(const ValueKey('plugin-attachment-m1'));
      final inline = find.byKey(const ValueKey('plugin-image-thumbnail-m1'));
      final viewer = find.byKey(const ValueKey('plugin-image-viewer'));
      final first = find.byKey(const ValueKey('attachment-viewer-image-0'));
      final second = find.byKey(const ValueKey('attachment-viewer-image-1'));
      final close = find.byKey(const ValueKey('close-attachment-preview'));
      final save = find.byKey(const ValueKey('save-preview-image'));
      final info = find.byKey(const ValueKey('preview-image-info'));
      final next = find.byKey(const ValueKey('next-preview-image'));
      final previous = find.byKey(const ValueKey('previous-preview-image'));
      Future<void> tapAndDecode(Finder target, Finder result) async {
        await tester.runAsync(() async {
          await tester.tap(target);
          await tester.pump();
        });
        for (var attempt = 0; attempt < 20; attempt++) {
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 10)),
          );
          await tester.pump(const Duration(milliseconds: 25));
          if (result.evaluate().isNotEmpty) break;
        }
        await tester.pumpAndSettle();
        expect(result, findsOneWidget);
      }

      await tapAndDecode(card, first);
      expect(bridge.reads, 1);
      expect(
        find.descendant(of: viewer, matching: find.text('holiday.png')),
        findsNothing,
      );
      expect(
        tester.getCenter(close).dx,
        greaterThan(tester.getCenter(save).dx),
      );
      expect(tester.getCenter(info).dx, lessThan(tester.getCenter(save).dx));
      expect(
        tester.getTopLeft(close).dy,
        lessThan(tester.getTopLeft(first).dy),
      );
      expect(previous, findsNothing);
      expect(next, findsOneWidget);
      expect(find.text('100%'), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'chat-image-preview-$name');
      await tester.tap(info);
      await tester.pumpAndSettle();
      expect(find.text('holiday.png'), findsOneWidget);
      expect(find.textContaining('256 × 256 px'), findsOneWidget);
      await captureWidgetScreenshot(
        tester,
        root,
        'chat-image-information-$name',
      );
      await tester.tap(info);
      await tester.pumpAndSettle();
      expect(find.text('holiday.png'), findsNothing);
      await tester.tap(find.byKey(const ValueKey('attachment-zoom-in')));
      await tester.pumpAndSettle();
      expect(find.text('125%'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('attachment-zoom-out')));
      await tester.pumpAndSettle();
      expect(find.text('100%'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('attachment-zoom-in')));
      await tester.pumpAndSettle();
      expect(find.text('125%'), findsOneWidget);
      final out = find.byKey(const ValueKey('attachment-zoom-out'));
      for (var step = 0; step < 6; step++) {
        await tester.tap(out);
        await tester.pumpAndSettle();
        if (find.text('50%').evaluate().isNotEmpty) break;
      }
      expect(find.text('50%'), findsOneWidget);
      expect(tester.widget<IconButton>(out).onPressed, isNull);
      await tester.tap(find.byKey(const ValueKey('attachment-zoom-reset')));
      await tester.pumpAndSettle();
      expect(find.text('100%'), findsOneWidget);
      await tapAndDecode(next, second);
      expect(find.text('100%'), findsOneWidget);
      expect(next, findsNothing);
      expect(bridge.reads, 2);
      if (Platform.isMacOS) {
        await tester.runAsync(() => tester.tap(save));
        await tester.pump();
        final saving = Stopwatch()..start();
        while (tester.widget<IconButton>(save).onPressed == null &&
            saving.elapsed < const Duration(seconds: 5)) {
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 10)),
          );
          await tester.pump(const Duration(milliseconds: 25));
        }
        await tester.pumpAndSettle();
        expect(tester.widget<IconButton>(save).onPressed, isNotNull);
        expect(saved.readAsBytesSync(), orderedEquals(other));
        expect(bridge.previews.single.bytes, orderedEquals(other));
        expect(bridge.reads, 3);
      }
      await tapAndDecode(previous, first);
      await tester.tap(close);
      await tester.pumpAndSettle();
      expect(viewer, findsNothing);
      expect(inline, findsOneWidget);
      final inlineSize = tester.getSize(inline);
      expect(inlineSize.width, lessThanOrEqualTo(320));
      expect(inlineSize.height, lessThanOrEqualTo(184));
      expect(inlineSize.width / inlineSize.height, closeTo(1, 0.01));
      expect(
        find.byKey(const ValueKey('plugin-image-thumbnail-m2')),
        findsOneWidget,
      );
      expect(find.text('holiday.png'), findsNothing);
      expect(find.text('holiday-copy.png'), findsNothing);
      await captureWidgetScreenshot(tester, root, 'chat-image-inline-$name');
      await tapAndDecode(inline, first);
      bridge.show('bob');
      await tester.pumpAndSettle();
      expect(find.byType(RawImage), findsNothing);
      for (final preview in bridge.previews) {
        expect(preview.bytes, isNull);
      }
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    }
  });

  testWidgets('received text attachments expand and collapse in the chat', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.physicalSize = const Size(390, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final text = List.generate(
      12,
      (index) => 'Agenda item ${index + 1}',
    ).join('\n');
    final bytes = Uint8List.fromList(utf8.encode(text));
    final bridge = _ImageWorkspaceBridge(bytes);
    final digest = pluginAttachmentSha256(bytes);
    bridge.show(
      'alice',
      attachments: (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4608,
        maxCount: 4,
        pageTransfer: false,
        formats: ['txt', 'pdf'],
      ),
      items: [
        for (final (id, name) in [
          ('notes', 'notes.txt'),
          ('agenda', 'agenda.txt'),
          ('report', 'report.pdf'),
        ])
          PluginListItem(
            id,
            name,
            side: PluginMessageSide.incoming,
            attachmentName: name,
            attachmentBytes: bytes.length,
            attachmentSha256: digest,
          ),
      ],
    );
    await loadScreenshotFonts(tester);
    final root = GlobalKey();
    await tester.pumpWidget(
      RepaintBoundary(
        key: root,
        child: EkdysClient(
          bridge: bridge,
          themes: await _chatScreenshotTheme(),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
    await tester.pumpAndSettle();
    final notes = find.byKey(const ValueKey('plugin-attachment-notes'));
    final agenda = find.byKey(const ValueKey('plugin-attachment-agenda'));
    final report = find.byKey(const ValueKey('plugin-attachment-report'));
    final notesText = find.byKey(
      const ValueKey('plugin-attachment-text-notes'),
    );
    final agendaText = find.byKey(
      const ValueKey('plugin-attachment-text-agenda'),
    );
    final received = find.text('Received · No preview available');
    expect(find.text('notes.txt'), findsOneWidget);
    expect(find.text('${bytes.length} B'), findsNWidgets(3));
    expect(notesText, findsNothing);
    expect(bridge.reads, 0);
    await tester.tap(report);
    await tester.pumpAndSettle();
    expect(received, findsOneWidget);
    expect(bridge.reads, 1);
    await tester.tap(notes);
    await tester.pumpAndSettle();
    final code = tester.widget<SelectableText>(
      find.descendant(of: notesText, matching: find.byType(SelectableText)),
    );
    expect(code.data, text);
    expect(code.maxLines, 8);
    expect(code.style?.fontFamily, 'monospace');
    expect(tester.getSize(notesText).width, greaterThan(300));
    expect(find.text('notes.txt'), findsNothing);
    expect(find.text('${bytes.length} B'), findsNWidgets(2));
    expect(find.byType(AlertDialog), findsNothing);
    expect(bridge.reads, 2);
    expect(received, findsOneWidget);
    await captureWidgetScreenshot(tester, root, 'chat-text-preview-narrow');
    final collapse = find.byKey(
      const ValueKey('plugin-attachment-collapse-notes'),
    );
    final collapseButton = tester.widget<IconButton>(collapse);
    expect((collapseButton.icon as Icon).icon, Icons.keyboard_arrow_up_rounded);
    expect(collapseButton.tooltip, 'Collapse');
    expect(find.text('Collapse'), findsNothing);
    expect(tester.getTopLeft(collapse).dy, tester.getBottomLeft(notesText).dy);
    await tester.tap(collapse);
    await tester.pumpAndSettle();
    expect(notesText, findsNothing);
    await tester.tap(notes);
    await tester.pumpAndSettle();
    await tester.ensureVisible(agenda);
    await tester.tap(agenda);
    await tester.pumpAndSettle();
    expect(notesText, findsOneWidget);
    expect(agendaText, findsOneWidget);
    expect(bridge.reads, 4);
    tester.view.physicalSize = const Size(1100, 700);
    await tester.pumpAndSettle();
    expect(notesText, findsOneWidget);
    expect(agendaText, findsOneWidget);
    expect(received, findsOneWidget);
    await captureWidgetScreenshot(
      tester,
      root,
      'chat-attachments-expanded-wide',
    );
    bridge.show('bob');
    await tester.pumpAndSettle();
    expect(agendaText, findsNothing);
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'attachment progress pauses in the card and cached text opens on return',
    (tester) async {
      final bytes = Uint8List.fromList(
        'Release notes\n${List.filled(32, 'Ready.').join()}'
            .padRight(206)
            .codeUnits,
      );
      final capture = screenshotDirectory.isNotEmpty;
      final strings = ClientStrings.resolve(Locale(capture ? 'zh' : 'en'));
      final root = GlobalKey();
      if (capture) {
        await loadScreenshotFonts(tester);
        tester.view.physicalSize = const Size(1050, 550);
        tester.view.devicePixelRatio = 1;
        addTearDown(tester.view.resetPhysicalSize);
        addTearDown(tester.view.resetDevicePixelRatio);
      }
      final bridge = _ImageWorkspaceBridge(bytes)
        ..downloadGate = Completer<void>();
      addTearDown(bridge.dispose);
      const policy = (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4096,
        maxCount: 4,
        formats: ['txt'],
        pageTransfer: false,
      );
      final item = PluginListItem(
        'notes',
        'notes.txt',
        side: PluginMessageSide.incoming,
        attachmentName: 'notes.txt',
        attachmentBytes: bytes.length,
        attachmentSha256: pluginAttachmentSha256(bytes),
      );
      void show(String recipient) => bridge.show(
        recipient,
        attachments: policy,
        items: recipient == 'alice' ? [item] : [],
      );
      show('alice');
      await tester.pumpWidget(
        MaterialApp(
          theme: capture
              ? clientTheme(
                  Brightness.dark,
                  ThemeDocument.read({
                    'name': 'Preview',
                    'fontFamily': 'Preview',
                  }),
                )
              : null,
          builder: (context, child) =>
              RepaintBoundary(key: root, child: child!),
          home: Scaffold(
            body: ListenableBuilder(
              listenable: bridge,
              builder: (_, _) =>
                  PluginWorkspace(bridge: bridge, strings: strings),
            ),
          ),
        ),
      );
      await tester.pumpAndSettle();
      final card = find.byKey(const ValueKey('plugin-attachment-notes'));
      final preview = find.byKey(
        const ValueKey('plugin-attachment-text-notes'),
      );
      final pause = find.descendant(
        of: card,
        matching: find.byTooltip(strings.attachmentPauseTransfer),
      );
      await tester.tap(card);
      await tester.pump();
      expect(pause, findsOneWidget);
      expect(
        find.descendant(
          of: card,
          matching: find.textContaining(
            '${strings.storageSize(103)}/${strings.storageSize(206)}',
          ),
        ),
        findsOneWidget,
      );
      await captureWidgetScreenshot(tester, root, 'attachment-progress');
      await tester.tap(pause);
      await tester.pump();
      await captureWidgetScreenshot(tester, root, 'attachment-paused');
      expect(
        find.textContaining(strings.attachmentTransferPaused),
        findsOneWidget,
      );
      bridge.downloadGate!.complete();
      await tester.pump();
      expect(bridge.completedReads, 0);
      expect(preview, findsNothing);
      await tester.tap(find.byTooltip(strings.attachmentResumeTransfer));
      await tester.pumpAndSettle();
      expect(preview, findsOneWidget);
      expect(bridge.reads, 1);
      bridge.cached.add(item.id);
      bridge.downloadGate = null;
      await tester.tap(
        find.byKey(const ValueKey('plugin-attachment-collapse-notes')),
      );
      await tester.pumpAndSettle();
      expect(preview, findsNothing);
      expect(bridge.reads, 1);
      show('bob');
      await tester.pumpAndSettle();
      show('alice');
      await tester.pumpAndSettle();
      expect(preview, findsOneWidget);
      expect(bridge.reads, 2);
      tester.binding.handleMemoryPressure();
      await tester.pumpAndSettle();
      expect(preview, findsNothing);
      expect(bridge.reads, 2);
      await tester.tap(card);
      await tester.pumpAndSettle();
      expect(preview, findsOneWidget);
      expect(bridge.reads, 3);
    },
  );

  _ImageWorkspaceBridge cachedNotes() {
    final bytes = Uint8List.fromList('notes'.codeUnits);
    final bridge = _ImageWorkspaceBridge(bytes);
    final items = List.generate(
      40,
      (index) => PluginListItem(
        'notes-$index',
        'notes.txt',
        side: PluginMessageSide.incoming,
        attachmentName: 'notes.txt',
        attachmentBytes: bytes.length,
        attachmentSha256: pluginAttachmentSha256(bytes),
      ),
    );
    bridge.cached.addAll(items.map((item) => item.id));
    bridge.show(
      'alice',
      items: items,
      attachments: (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4096,
        maxCount: 4,
        formats: ['txt'],
        pageTransfer: false,
      ),
    );
    return bridge;
  }

  testWidgets('cached attachment previews follow the visible messages', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1150, 1300);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = cachedNotes();
    addTearDown(bridge.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: PluginWorkspace(
            bridge: bridge,
            strings: ClientStrings.resolve(const Locale('en')),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final original = bridge.reads;
    expect(original, greaterThan(4));
    expect(original, lessThan(bridge.cached.length));
    expect(bridge.cacheQueries, hasLength(original));
    expect(bridge.cacheQueries, isNot(contains('notes-0')));
    final newest = find.byKey(
      const ValueKey('plugin-attachment-text-notes-39'),
    );
    expect(newest, findsOneWidget);
    final scroll = Scrollable.of(
      tester.element(newest),
      axis: Axis.vertical,
    ).position;
    scroll.jumpTo(scroll.maxScrollExtent);
    await tester.pumpAndSettle();
    expect(bridge.reads, greaterThan(original));
    expect(newest, findsNothing);
    scroll.jumpTo(0);
    await tester.pumpAndSettle();
    expect(newest, findsOneWidget);
    final afterReturn = bridge.reads;
    await tester.pump(const Duration(seconds: 1));
    expect(bridge.reads, afterReturn);
    await tester.pumpWidget(const SizedBox.shrink());
    tester.binding.handleMemoryPressure();
    expect(tester.takeException(), isNull);
  });

  testWidgets('scrolling retires pending restores until the new rows settle', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1150, 580);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final gate = Completer<void>();
    final bridge = cachedNotes()..downloadGate = gate;
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    expect(bridge.reads, 1);
    final newest = find.byKey(const ValueKey('plugin-attachment-notes-39'));
    final scroll = Scrollable.of(
      tester.element(newest),
      axis: Axis.vertical,
    ).position;
    unawaited(
      scroll.animateTo(
        scroll.maxScrollExtent,
        duration: const Duration(seconds: 1),
        curve: Curves.linear,
      ),
    );
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
    gate.complete();
    await tester.pump();
    await tester.pump(const Duration(milliseconds: 250));
    expect(bridge.completedReads, 0);
    expect(bridge.reads, 1);
    await tester.pumpAndSettle();
    expect(bridge.completedReads, greaterThan(0));
    expect(newest, findsNothing);
    scroll.jumpTo(0);
    await tester.pumpAndSettle();
    expect(
      find.byKey(const ValueKey('plugin-attachment-text-notes-39')),
      findsOneWidget,
    );
    await tester.pumpWidget(const SizedBox.shrink());
    expect(tester.takeException(), isNull);
  });

  testWidgets('attachment menu exports the exact bytes to the selected file', (
    tester,
  ) async {
    if (!Platform.isMacOS) return;
    mockKeyboardPresence(false);
    final directory = Directory.systemTemp.createTempSync('ekdys-export-test-');
    addTearDown(() => directory.deleteSync(recursive: true));
    final output = File('${directory.path}/report.pdf');
    final bytes = Uint8List.fromList(ascii.encode('%PDF-1.7\n%%EOF\n'));
    final bridge = _ImageWorkspaceBridge(bytes);
    const picker = MethodChannel('plugins.flutter.io/file_selector');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    Completer<String?>? lateDestination;
    messenger.setMockMethodCallHandler(picker, (call) async {
      expect(call.method, 'getSavePath');
      expect(call.arguments['suggestedName'], 'report.pdf');
      final pending = lateDestination;
      return pending == null ? output.path : pending.future;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
    void showReport() => bridge.show(
      'alice',
      attachments: (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4608,
        maxCount: 4,
        pageTransfer: false,
        formats: ['pdf'],
      ),
      items: [
        PluginListItem(
          'report',
          'report.pdf',
          side: PluginMessageSide.incoming,
          attachmentName: 'report.pdf',
          attachmentBytes: bytes.length,
          attachmentSha256: pluginAttachmentSha256(bytes),
        ),
      ],
    );
    showReport();
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final entry = find.byKey(const ValueKey('plugin-page-alice'));
    if (entry.hitTestable().evaluate().isNotEmpty) {
      await tester.tap(entry);
      await tester.pumpAndSettle();
      showReport();
      await tester.pumpAndSettle();
    }
    final card = find.byKey(const ValueKey('plugin-attachment-report'));
    Future<Finder> openSaveMenu() async {
      await tester.longPress(card);
      await tester.pumpAndSettle();
      final save = find.text('Save as…');
      expect(save, findsOneWidget);
      final menuItem = find.ancestor(
        of: save,
        matching: find.byType(MenuItemButton),
      );
      expect(tester.getSize(menuItem).width, greaterThanOrEqualTo(160));
      return save;
    }

    final save = await openSaveMenu();
    await tester.runAsync(() => tester.tap(save));
    for (
      var attempt = 0;
      attempt < 30 &&
          (!output.existsSync() || output.lengthSync() != bytes.length);
      attempt++
    ) {
      await tester.pump(const Duration(milliseconds: 25));
      await tester.runAsync(
        () => Future<void>.delayed(const Duration(milliseconds: 10)),
      );
    }
    await tester.pumpAndSettle();
    expect(output.readAsBytesSync(), orderedEquals(bytes));
    expect(bridge.reads, 1);
    final cancelled = File('${directory.path}/revoked.pdf');
    final destination = lateDestination = Completer<String?>();
    await tester.tap(await openSaveMenu());
    await tester.pumpAndSettle();
    bridge.show('bob');
    destination.complete(cancelled.path);
    await tester.pumpAndSettle();
    expect(cancelled.existsSync(), isFalse);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  test(
    'attachment clipboard follows the installed adapter byte budget',
    () async {
      const channel = MethodChannel('app.ekdys/client');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      expect(await AttachmentClipboard.detect(), isNull);
      var reportedLimit = 128 * 1024;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'attachmentClipboardLimit');
        return reportedLimit;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      final clipboard = (await AttachmentClipboard.detect())!;
      expect(clipboard.canCopy(reportedLimit), isTrue);
      expect(await clipboard.copy(null, Uint8List(reportedLimit + 1)), isFalse);
      reportedLimit = 1024 * 1024;
      expect(
        (await AttachmentClipboard.detect())!.canCopy(reportedLimit),
        isTrue,
      );
      reportedLimit = 0;
      expect(await AttachmentClipboard.detect(), isNull);
    },
  );

  testWidgets(
    'workspaces probe clipboard support only when attachments appear',
    (tester) async {
      mockKeyboardPresence(false);
      const platform = MethodChannel('app.ekdys/client');
      final messenger = tester.binding.defaultBinaryMessenger;
      var probes = 0;
      messenger.setMockMethodCallHandler(platform, (call) async {
        if (call.method == 'attachmentClipboardLimit') probes++;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
      final bridge = _ImageWorkspaceBridge(Uint8List(1));
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      expect(probes, 0);
      const policy = (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4096,
        maxCount: 1,
        pageTransfer: false,
        formats: ['txt'],
      );
      bridge.show('alice', attachments: policy);
      await tester.pumpAndSettle();
      bridge.show('bob', attachments: policy);
      await tester.pumpAndSettle();
      expect(probes, 1);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('returning to a recipient cannot revive a pending paste', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.physicalSize = const Size(1100, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    const platform = MethodChannel('app.ekdys/client');
    final messenger = tester.binding.defaultBinaryMessenger;
    late Completer<Object?> reply;
    messenger.setMockMethodCallHandler(platform, (call) async {
      if (call.method == 'attachmentClipboardLimit') return 128;
      if (call.method == 'pasteLocalAttachment') return reply.future;
      return null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
    const policy = (
      read: 'read-attachment',
      send: 'send-attachment',
      label: 'Add attachment',
      maxBytes: 4096,
      maxCount: 1,
      pageTransfer: false,
      formats: ['txt'],
    );
    final bytes = utf8.encode('test');
    final bridge = _ImageWorkspaceBridge(bytes);
    bridge.show('alice', attachments: policy);
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
    await tester.pumpAndSettle();
    final confirm = find.byKey(const ValueKey('confirm-attachment-batch'));
    Future<bool> paste() {
      reply = Completer<Object?>();
      return tester
          .widget<PluginInputField>(find.byType(PluginInputField))
          .conversationAttachment!
          .onPaste!();
    }

    final file = {'name': 'note.txt', 'bytes': bytes};
    final interrupted = paste();
    await tester.pump();
    reply.completeError(PlatformException(code: 'local_attachment_cancelled'));
    await tester.pumpAndSettle();
    expect(await interrupted, isTrue);
    expect(confirm, findsNothing);
    for (final recipientChanged in [true, false]) {
      final pending = paste();
      await tester.pump();
      if (recipientChanged) {
        bridge.show('bob', attachments: policy);
      } else {
        bridge.show('alice');
      }
      bridge.show('alice', attachments: policy);
      reply.complete(file);
      await tester.pumpAndSettle();
      expect(confirm, findsNothing);
      expect(await pending, isTrue);
      expect(bridge.sent, isEmpty);
    }
    bridge.uploadGate = Completer<void>();
    final uploading = paste();
    reply.complete(file);
    await tester.pumpAndSettle();
    await tester.tap(confirm);
    await tester.pump();
    bridge.show('bob', attachments: policy);
    bridge.show('alice', attachments: policy);
    bridge.uploadGate!.complete();
    await tester.pumpAndSettle();
    expect(await uploading, isTrue);
    expect(bridge.sent, isEmpty);
    bridge.uploadGate = null;

    final valid = paste();
    bridge.show('alice', message: 'New message', attachments: policy);
    reply.complete(file);
    await tester.pumpAndSettle();
    expect(find.text('Send to Alice'), findsOneWidget);
    await tester.tap(confirm);
    await tester.pumpAndSettle();
    expect(await valid, isTrue);
    expect(bridge.sent.single.$1, 'alice');
    expect(bridge.sent.single.$2, bytes);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('closing a workspace retires its open attachment dialog', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1150, 800);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = cachedNotes();
    final visible = ValueNotifier(true);
    addTearDown(bridge.dispose);
    addTearDown(visible.dispose);
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: ValueListenableBuilder(
            valueListenable: visible,
            builder: (_, open, _) => open
                ? PluginWorkspace(
                    bridge: bridge,
                    strings: ClientStrings.resolve(const Locale('en')),
                  )
                : const SizedBox.shrink(),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final target = tester.widget<FileDropTarget>(
      find.byWidgetPredicate(
        (widget) =>
            widget is FileDropTarget && widget.kind == FileDropKind.attachment,
      ),
    );
    final bytes = utf8.encode('test');
    final pending = Future<void>.sync(
      () => target.onDropped(DroppedFile.bytes(bytes, name: 'queued.txt')),
    );
    await tester.pumpAndSettle();
    final confirm = find.byKey(const ValueKey('confirm-attachment-batch'));
    expect(find.text('queued.txt'), findsOneWidget);
    expect(bridge.observed, isTrue);
    visible.value = false;
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
    expect(bridge.observed, isFalse);
    expect(tester.widget<FilledButton>(confirm).onPressed, isNull);
    expect(bytes, [0, 0, 0, 0]);
    await tester.tap(find.byTooltip('Close'));
    await tester.pumpAndSettle();
    await pending;
    expect(bridge.sent, isEmpty);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('attachment menu quotes, copies for paste, and retracts', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    final bytes = Uint8List.fromList(utf8.encode('First line\nSecond line'));
    final bridge = _ImageWorkspaceBridge(bytes);
    const policy = (
      read: 'read-attachment',
      send: 'send-attachment',
      label: 'Add attachment',
      maxBytes: 4608,
      maxCount: 4,
      pageTransfer: false,
      formats: ['txt'],
    );
    final item = PluginListItem(
      'notes',
      'notes.txt',
      side: PluginMessageSide.outgoing,
      attachmentName: 'notes.txt',
      attachmentBytes: bytes.length,
      attachmentSha256: pluginAttachmentSha256(bytes),
      canQuote: true,
      menuAction: const PluginAction('retract', 'Retract'),
    );
    bridge.show('alice', attachments: policy, items: [item]);
    final messenger = tester.binding.defaultBinaryMessenger;
    const platform = MethodChannel('app.ekdys/client');
    Map<String, Object?>? copied;
    messenger.setMockMethodCallHandler(platform, (call) async {
      switch (call.method) {
        case 'attachmentClipboardLimit':
          return bytes.length;
        case 'copyLocalAttachment':
          final arguments = call.arguments as Map;
          copied = {
            'name': arguments['name'],
            'bytes': Uint8List.fromList(arguments['bytes'] as Uint8List),
          };
          return true;
        case 'pasteLocalAttachment':
          return copied;
        default:
          return null;
      }
    });
    addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final entry = find.byKey(const ValueKey('plugin-page-alice'));
    if (entry.hitTestable().evaluate().isNotEmpty) {
      await tester.tap(entry);
      await tester.pumpAndSettle();
      bridge.show('alice', attachments: policy, items: [item]);
      await tester.pumpAndSettle();
    }
    final card = find.byKey(const ValueKey('plugin-attachment-notes'));
    Future<void> openMenu() async {
      // Long-pressing the text itself opens the system text selection menu.
      await tester.longPressAt(tester.getTopLeft(card) + const Offset(8, 8));
      await tester.pumpAndSettle();
    }

    await openMenu();
    await tester.tap(find.text('Quote message'));
    await tester.pumpAndSettle();
    expect(find.byKey(const ValueKey('plugin-quote-draft')), findsOneWidget);
    expect(bridge.reads, 0);
    await tester.enterText(find.byKey(const ValueKey('plugin-input')), 'Reply');
    await tester.pump();
    await tester.tap(find.byKey(const ValueKey('plugin-submit')));
    await tester.pumpAndSettle();
    expect(bridge.sentQuote?.toJson(), {'id': 'notes'});

    await tester.tap(card);
    await tester.pumpAndSettle();
    expect(bridge.reads, 1);
    await openMenu();
    final copyLabel = MaterialLocalizations.of(tester.element(card))
        .copyButtonLabel;
    await tester.tap(find.text(copyLabel));
    await tester.pumpAndSettle();
    expect(copied?['name'], 'notes.txt');
    expect(copied?['bytes'], orderedEquals(bytes));
    expect(find.widgetWithText(SnackBar, 'Attachment copied'), findsOneWidget);
    expect(bridge.reads, 2);
    expect(bridge.previews.single.bytes, orderedEquals(bytes));
    expect(bridge.sent, isEmpty);

    final input = tester.widget<TextField>(
      find.byKey(const ValueKey('plugin-input')),
    );
    final editor = tester.state<EditableTextState>(
      find.descendant(
        of: find.byKey(const ValueKey('plugin-input')),
        matching: find.byType(EditableText),
      ),
    );
    final toolbar = input.contextMenuBuilder!(
      tester.element(card),
      editor,
    ) as AdaptiveTextSelectionToolbar;
    final paste = toolbar.buttonItems!.singleWhere(
      (item) => item.type == ContextMenuButtonType.paste,
    );
    paste.onPressed!();
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('confirm-attachment-batch')));
    await tester.pumpAndSettle();
    expect(bridge.sent.single.$1, 'alice');
    expect(bridge.sent.single.$2, orderedEquals(bytes));
    expect(bridge.sent.single.$3, 'notes.txt');

    await openMenu();
    await tester.tap(find.text('Retract'));
    await tester.pumpAndSettle();
    expect(bridge.messageAction, ('retract', 'notes'));
    expect(bridge.reads, 2);
    bridge.show(
      'alice',
      navigation: 'other',
      attachments: policy,
      items: [item],
    );
    await tester.pumpAndSettle();
    expect(bridge.previews.single.bytes, isNull);
    await tester.tap(card);
    await tester.pumpAndSettle();
    bridge.denyReuse = true;
    bridge.cached.add(item.id);
    copied = null;
    await openMenu();
    await tester.tap(find.text(copyLabel));
    await tester.pumpAndSettle();
    expect(copied, isNull);
    expect(bridge.previews.last.bytes, isNull);
    expect(bridge.reads, 4);
    expect(find.text('notes.txt'), findsOneWidget);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets('pasted and dropped images require destination confirmation', (
    tester,
  ) async {
    if (!Platform.isMacOS) return;
    mockKeyboardPresence(false);
    debugDefaultTargetPlatformOverride = TargetPlatform.macOS;
    addTearDown(() => debugDefaultTargetPlatformOverride = null);
    final image = File('../../tests/fixtures/client-ui/swatch.png')
        .readAsBytesSync();
    Uint8List? clipboard = image;
    const client = MethodChannel('app.ekdys/client');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    var pasteRequests = 0;
    messenger.setMockMethodCallHandler(client, (call) async {
      if (call.method == 'attachmentClipboardLimit') return 128 * 1024;
      if (call.method != 'pasteLocalAttachment') return null;
      pasteRequests++;
      final bytes = clipboard;
      return bytes == null ? null : {'bytes': Uint8List.fromList(bytes)};
    });
    messenger.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.getData') return {'text': 'Pasted text'};
      return null;
    });
    addTearDown(() {
      messenger.setMockMethodCallHandler(client, null);
      messenger.setMockMethodCallHandler(SystemChannels.platform, null);
      tester.view.resetPhysicalSize();
      tester.view.resetDevicePixelRatio();
    });
    tester.view.physicalSize = const Size(1100, 700);
    tester.view.devicePixelRatio = 1;
    final bridge = _ImageWorkspaceBridge(image);
    const attachments = (
      read: 'open-image',
      send: 'send-attachment',
      label: 'Send image',
      maxBytes: 4608,
      maxCount: 4,
      pageTransfer: false,
      formats: ['png', 'txt', 'csv', 'json'],
    );
    await loadScreenshotFonts(tester);
    final root = GlobalKey();
    bridge.show('alice', attachments: attachments);
    await tester.pumpWidget(
      RepaintBoundary(
        key: root,
        child: EkdysClient(
          bridge: bridge,
          themes: await _chatScreenshotTheme(),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
    await tester.pumpAndSettle();
    final composer = find.byKey(const ValueKey('plugin-input'));
    final confirm = find.byKey(const ValueKey('confirm-attachment-batch'));
    final title = find.text('Send to Alice');
    Future<void> waitForPreview() async {
      for (var attempt = 0; attempt < 30; attempt++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump(const Duration(milliseconds: 25));
        if (find.byType(RawImage).evaluate().isNotEmpty) break;
      }
      await tester.pumpAndSettle();
      expect(title, findsOneWidget);
      expect(find.byType(RawImage), findsOneWidget);
    }

    Future<void> pasteShortcut() async {
      await tester.sendKeyDownEvent(LogicalKeyboardKey.metaLeft);
      await tester.sendKeyEvent(LogicalKeyboardKey.keyV);
      await tester.sendKeyUpEvent(LogicalKeyboardKey.metaLeft);
      await tester.pump();
    }

    await tester.tap(composer);
    await tester.runAsync(pasteShortcut);
    await waitForPreview();
    expect(pasteRequests, 1);
    await captureWidgetScreenshot(tester, root, 'chat-image-confirm');
    final cancel = find.byTooltip('Close');
    tester.view.physicalSize = const Size(325, 520);
    await tester.pumpAndSettle();
    expect(cancel.hitTestable(), findsOneWidget);
    expect(confirm.hitTestable(), findsOneWidget);
    expect(tester.takeException(), isNull);
    await captureWidgetScreenshot(tester, root, 'chat-image-confirm-narrow');
    tester.view.physicalSize = const Size(1100, 700);
    await tester.pumpAndSettle();
    expect(bridge.sent, isEmpty);
    await tester.tap(cancel);
    await tester.pumpAndSettle();
    expect(bridge.sent, isEmpty);
    Future<void> waitForSource() async {
      final editor = find.byType(PluginInputField);
      for (var attempt = 0; attempt < 20; attempt++) {
        if (tester
                .widget<PluginInputField>(editor)
                .conversationAttachment
                ?.onPaste !=
            null) {
          return;
        }
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump(const Duration(milliseconds: 25));
      }
    }

    await waitForSource();
    clipboard = null;
    expect(
      tester
          .widget<PluginInputField>(find.byType(PluginInputField))
          .conversationAttachment
          ?.onPaste,
      isNotNull,
    );
    await tester.tap(composer);
    await tester.pump();

    await pasteShortcut();
    await tester.pumpAndSettle();
    expect(tester.widget<TextField>(composer).controller!.text, 'Pasted text');
    expect(pasteRequests, 2);
    expect(title, findsNothing);

    final drop = tester.widget<FileDropTarget>(
      find.byWidgetPredicate(
        (widget) =>
            widget is FileDropTarget && widget.kind == FileDropKind.attachment,
      ),
    );
    await tester.runAsync(() async {
      unawaited(
        Future.sync(
          () => drop.onDropped(
            DroppedFile.bytes(Uint8List.fromList(image), name: 'view.png'),
          ),
        ),
      );
      await tester.pump();
    });
    await waitForPreview();
    expect(find.text('view.png'), findsOneWidget);
    expect(bridge.sent, isEmpty);
    bridge.uploadGate = Completer<void>();
    bridge.publishGate = Completer<void>();
    Future<void> waitForUploadLabel(String label) async {
      final text = find.descendant(
        of: find.byKey(const ValueKey('conversation-pending-attachments')),
        matching: find.textContaining(label),
      );
      for (
        var attempt = 0;
        attempt < 40 && text.evaluate().isEmpty;
        attempt++
      ) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump(const Duration(milliseconds: 25));
      }
      expect(text, findsOneWidget);
    }

    await tester.tap(confirm);
    await waitForUploadLabel('view.png');
    expect(
      find.byKey(const ValueKey('conversation-pending-attachments')),
      findsOneWidget,
    );
    final pause = find.byTooltip('Pause transfer');
    await tester.tap(pause);
    await tester.pump();
    expect(find.textContaining('Paused'), findsOneWidget);
    bridge.uploadGate!.complete();
    await tester.pump();
    expect(bridge.sent, isEmpty);
    await tester.tap(find.byTooltip('Resume transfer'));
    await waitForUploadLabel('Waiting for send confirmation…');
    expect(bridge.sent, isEmpty);
    bridge.publishGate!.complete();
    await tester.pumpAndSettle();
    await waitForSource();
    expect(bridge.sent.single.$1, 'alice');
    expect(bridge.sent.single.$2, orderedEquals(image));
    expect(bridge.sent.single.$3, 'view.png');

    clipboard = image;
    await tester.tap(composer);
    await tester.pump();
    final editable = find.descendant(
      of: composer,
      matching: find.byType(EditableText),
    );
    final editor = tester.state<EditableTextState>(editable);
    final field = tester.widget<TextField>(composer);
    final menu = field.contextMenuBuilder!(
      tester.element(composer),
      editor,
    ) as AdaptiveTextSelectionToolbar;
    final paste = menu.buttonItems!.singleWhere(
      (item) => item.type == ContextMenuButtonType.paste,
    );
    await tester.runAsync(() async {
      paste.onPressed!();
      await tester.pump();
    });
    await waitForPreview();
    bridge.show('bob', attachments: attachments);
    await tester.pumpAndSettle();
    expect(tester.widget<FilledButton>(confirm).onPressed, isNull);
    expect(bridge.sent, hasLength(1));
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'file confirmations hide text contents and follow the current format policy',
    (tester) async {
      if (!Platform.isMacOS) return;
      mockKeyboardPresence(false);
      tester.view.physicalSize = const Size(1100, 700);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      const text = 'Meeting notes\nBring the release checklist.\n';
      final bytes = Uint8List.fromList(utf8.encode(text));
      const policy = (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4608,
        maxCount: 4,
        pageTransfer: false,
        formats: ['png', 'txt', 'pdf'],
      );
      const imagesOnly = (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4608,
        maxCount: 4,
        pageTransfer: false,
        formats: ['png'],
      );
      final bridge = _ImageWorkspaceBridge(bytes);
      bridge.show('alice', attachments: policy);
      await loadScreenshotFonts(tester);
      final root = GlobalKey();
      await tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: EkdysClient(
            bridge: bridge,
            themes: await _chatScreenshotTheme(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();
      final drop = find.byWidgetPredicate(
        (widget) =>
            widget is FileDropTarget && widget.kind == FileDropKind.attachment,
      );
      Future<void> dropFile(String fileName, Uint8List content) async {
        final target = tester.widget<FileDropTarget>(drop);
        unawaited(
          Future.sync(
            () => target.onDropped(
              DroppedFile.bytes(Uint8List.fromList(content), name: fileName),
            ),
          ),
        );
        await tester.pumpAndSettle();
      }

      await dropFile('notes.txt', bytes);
      final confirm = find.byKey(const ValueKey('confirm-attachment-batch'));
      expect(find.text('Send to Alice'), findsOneWidget);
      expect(find.text('notes.txt'), findsOneWidget);
      expect(find.textContaining('Bring the release checklist.'), findsNothing);
      expect(bridge.sent, isEmpty);
      await captureWidgetScreenshot(tester, root, 'chat-file-confirm-wide');
      tester.view.physicalSize = const Size(325, 520);
      await tester.pumpAndSettle();
      expect(confirm.hitTestable(), findsOneWidget);
      await captureWidgetScreenshot(tester, root, 'chat-file-confirm-narrow');
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      expect(bridge.sent.single.$1, 'alice');
      expect(bridge.sent.single.$2, orderedEquals(bytes));
      expect(bridge.sent.single.$3, 'notes.txt');

      await dropFile('notes.txt', bytes);
      bridge.show('alice', attachments: imagesOnly);
      await tester.pumpAndSettle();
      expect(tester.widget<FilledButton>(confirm).onPressed, isNull);
      await tester.tap(find.byTooltip('Close'));
      await tester.pumpAndSettle();
      expect(bridge.sent, hasLength(1));

      bridge.show('alice', attachments: policy);
      await tester.pumpAndSettle();
      final pdf = Uint8List.fromList(utf8.encode('%PDF-1.7\n%%EOF\n'));
      await dropFile('brief.pdf', pdf);
      expect(find.text('brief.pdf'), findsOneWidget);
      expect(find.textContaining('No preview available'), findsNothing);
      expect(confirm.hitTestable(), findsOneWidget);
      await captureWidgetScreenshot(
        tester,
        root,
        'chat-file-no-preview-narrow',
      );
      tester.view.physicalSize = const Size(1100, 700);
      await tester.pumpAndSettle();
      await captureWidgetScreenshot(tester, root, 'chat-file-no-preview-wide');
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      expect(bridge.sent, hasLength(2));
      expect(bridge.sent.last.$2, orderedEquals(pdf));
      expect(bridge.sent.last.$3, 'brief.pdf');
      await dropFile('brief.pdf', pdf);
      await tester.tap(find.byTooltip('Remove attachment'));
      await tester.pumpAndSettle();
      expect(find.byType(AlertDialog), findsNothing);
      expect(bridge.sent, hasLength(2));
      await dropFile('brief.pdf', pdf);
      expect(confirm.hitTestable(), findsOneWidget);
      await tester.tap(find.byTooltip('Close'));
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'a dropped attachment path uses the current recipient confirmation',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.physicalSize = const Size(1100, 700);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bytes = Uint8List.fromList(utf8.encode('Synthetic release notes.'));
      final file = _DroppedFile(File('notes.TXT').absolute.path, bytes);
      const policy = (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4096,
        maxCount: 1,
        pageTransfer: false,
        formats: ['txt'],
      );
      final bridge = _ImageWorkspaceBridge(bytes, imageControls: policy);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();

      final target = find.byWidgetPredicate(
        (widget) =>
            widget is FileDropTarget && widget.kind == FileDropKind.attachment,
      );
      final confirm = find.byKey(const ValueKey('confirm-attachment-batch'));
      late Future<void> operation;
      Future<void> drop() async {
        final region = tester.widget<FileDropTarget>(target);
        expect(region.enabled, isTrue);
        operation = IOOverrides.runZoned(
          () => Future<void>.sync(
            () => region.onDropped(DroppedFile.path(file.path)),
          ),
          createFile: (path) {
            expect(path, file.path);
            return file;
          },
        );
        for (
          var attempt = 0;
          attempt < 50 && confirm.evaluate().isEmpty;
          attempt++
        ) {
          await tester.runAsync(
            () => Future<void>.delayed(const Duration(milliseconds: 15)),
          );
          await tester.pump(const Duration(milliseconds: 25));
        }
        await tester.pumpAndSettle();
        expect(confirm, findsOneWidget);
      }

      await drop();
      expect(find.text('Send to Alice'), findsOneWidget);
      expect(find.text('notes.TXT'), findsOneWidget);
      expect(bridge.sent, isEmpty);
      bridge.show('bob', attachments: policy);
      await tester.pumpAndSettle();
      expect(tester.widget<FilledButton>(confirm).onPressed, isNull);
      await tester.tap(find.byTooltip('Close'));
      await tester.pumpAndSettle();
      await tester.runAsync(
        () => operation.timeout(const Duration(seconds: 3)),
      );
      expect(bridge.sent, isEmpty);

      await drop();
      expect(find.text('Send to Bob'), findsOneWidget);
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      await tester.runAsync(
        () => operation.timeout(const Duration(seconds: 3)),
      );
      expect(bridge.sent.single.$1, 'bob');
      expect(bridge.sent.single.$2, orderedEquals(bytes));
      expect(bridge.sent.single.$3, 'notes.TXT');
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets(
    'attachment picker opens in a narrow panel and confirms a batch',
    (tester) async {
      if (!Platform.isMacOS) return;
      mockKeyboardPresence(false);
      tester.view.physicalSize = const Size(1100, 700);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      final directory = Directory.systemTemp.createTempSync('ekdys-batch-');
      addTearDown(() => directory.deleteSync(recursive: true));
      final image = File('../../tests/fixtures/client-ui/swatch.jpg')
          .readAsBytesSync();
      final selected = [
        File('${directory.path}/cover.jpg')..writeAsBytesSync(image),
        File('${directory.path}/agenda.txt')
          ..writeAsStringSync('Release agenda\nReview the checklist.'),
        File('${directory.path}/notes.pdf')
          ..writeAsStringSync('%PDF-1.7\n%%EOF\n'),
        File('${directory.path}/broken.json')
          ..writeAsStringSync('Invalid JSON fixture'),
      ];
      const picker = MethodChannel('plugins.flutter.io/file_selector');
      final messenger =
          TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
      messenger.setMockMethodCallHandler(picker, (call) async {
        expect(call.method, 'openFile');
        expect(call.arguments['multiple'], isTrue);
        return selected.map((file) => file.path).toList();
      });
      addTearDown(() => messenger.setMockMethodCallHandler(picker, null));
      const policy = (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 4608,
        maxCount: 4,
        pageTransfer: false,
        formats: ['jpeg', 'txt', 'pdf', 'json'],
      );
      final bridge = _ImageWorkspaceBridge(image);
      bridge.show('alice', attachments: policy);
      await loadScreenshotFonts(tester);
      final root = GlobalKey();
      await tester.pumpWidget(
        RepaintBoundary(
          key: root,
          child: EkdysClient(
            bridge: bridge,
            themes: await _chatScreenshotTheme(),
          ),
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();
      final plus = find.byKey(const ValueKey('plugin-send-attachment'));
      final panel = find.byKey(const ValueKey('plugin-attachment-panel'));
      final choose = find.byKey(const ValueKey('plugin-choose-file'));
      final confirm = find.byKey(const ValueKey('confirm-attachment-batch'));
      await tester.tap(plus);
      await tester.pumpAndSettle();
      expect(choose, findsOneWidget);
      expect(panel, findsNothing);
      final menu = tester.widget<MenuAnchor>(
        find.ancestor(of: plus, matching: find.byType(MenuAnchor)).first,
      );
      expect(menu.style?.side?.resolve({})?.width, 0.5);
      expect(menu.style?.minimumSize?.resolve({})?.width, 172);
      expect(tester.getSize(choose).width, greaterThanOrEqualTo(160));
      expect(menu.style?.side?.resolve({})?.color.a, lessThan(0.2));
      expect(menu.style?.shadowColor?.resolve({})?.a, lessThan(0.25));
      await captureWidgetScreenshot(tester, root, 'chat-attachment-menu-wide');
      await tester.tap(plus);
      await tester.pumpAndSettle();

      tester.view.physicalSize = const Size(325, 590);
      await tester.pumpAndSettle();
      final input = find.byKey(const ValueKey('plugin-input'));
      final composer = find.byKey(const ValueKey('plugin-compact-composer'));
      final singleLineHeight = tester.getSize(input).height;
      expect(tester.getSize(composer).height, lessThanOrEqualTo(48));
      expect(tester.getSize(input).width, 229);
      expect(tester.getCenter(plus).dy, tester.getCenter(input).dy);
      await captureWidgetScreenshot(tester, root, 'chat-composer-narrow');
      await tester.enterText(
        input,
        'Could you check the revised agenda before lunch?',
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(input).height, greaterThan(singleLineHeight));
      await captureWidgetScreenshot(tester, root, 'chat-composer-narrow-draft');
      await tester.enterText(input, '');
      await tester.pumpAndSettle();
      await tester.tap(plus);
      await tester.pumpAndSettle();
      expect(panel, findsOneWidget);
      expect(tester.getCenter(plus).dy, tester.getCenter(input).dy);
      expect(find.text('Images'), findsOneWidget);
      expect(find.text('Files'), findsOneWidget);
      expect(
        find.byKey(const ValueKey('plugin-paste-attachment')),
        findsNothing,
      );
      final imageAction = find.byKey(const ValueKey('plugin-choose-image'));
      final imageButton = tester.widget<TextButton>(imageAction);
      final tileShape = imageButton.style!.shape!;
      expect(tileShape.resolve({WidgetState.pressed}), tileShape.resolve({}));
      expect(tileShape.resolve({WidgetState.focused}), tileShape.resolve({}));
      expect(tester.getSize(imageAction), tester.getSize(choose));
      expect(tester.getTopLeft(imageAction).dy, tester.getTopLeft(choose).dy);
      expect(
        tester.getTopLeft(imageAction).dx - tester.getTopLeft(panel).dx,
        4,
      );
      expect(
        tester.getTopRight(choose).dx,
        lessThan(tester.getCenter(panel).dx),
      );
      expect(
        tester.getTopLeft(panel).dy,
        greaterThan(tester.getTopLeft(plus).dy),
      );
      final divider = find.byKey(const ValueKey('plugin-attachment-divider'));
      expect(divider, findsOneWidget);
      expect(
        tester.getTopLeft(divider).dy,
        greaterThan(tester.getBottomLeft(plus).dy),
      );
      expect(
        tester.getBottomLeft(divider).dy,
        lessThan(tester.getTopLeft(panel).dy),
      );
      await captureWidgetScreenshot(
        tester,
        root,
        'chat-attachment-panel-narrow',
      );
      await tester.runAsync(() async {
        await tester.tap(choose);
        await tester.pump();
      });
      for (
        var attempt = 0;
        attempt < 30 && confirm.evaluate().isEmpty;
        attempt++
      ) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 15)),
        );
        await tester.pump(const Duration(milliseconds: 25));
      }
      await tester.pumpAndSettle();
      expect(find.text('Send to Alice'), findsOneWidget);
      expect(find.text('Send (3)'), findsOneWidget);
      final blocked = find.byKey(const ValueKey('attachment-candidate-3'));
      expect(find.text('broken.json'), findsOneWidget);
      expect(find.textContaining('No preview available'), findsNothing);
      final blockedIcon = find.descendant(
        of: blocked,
        matching: find.byIcon(Icons.insert_drive_file_outlined),
      );
      expect(
        tester.widget<Icon>(blockedIcon).color,
        Theme.of(tester.element(blockedIcon)).colorScheme.error,
      );
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('plugin-submit')),
          matching: find.byIcon(Icons.arrow_upward_rounded),
        ),
        findsOneWidget,
      );
      expect(bridge.sent, isEmpty);
      await captureWidgetScreenshot(
        tester,
        root,
        'chat-attachment-confirm-narrow',
      );
      final imageCandidate = find.byKey(
        const ValueKey('attachment-candidate-0'),
      );
      final imagePreview = find.byKey(
        const ValueKey('attachment-viewer-image-0'),
      );
      await tester.runAsync(() async {
        await tester.tap(imageCandidate);
        await tester.pump();
      });
      for (
        var attempt = 0;
        attempt < 20 && imagePreview.evaluate().isEmpty;
        attempt++
      ) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump(const Duration(milliseconds: 25));
      }
      await tester.pumpAndSettle();
      expect(imagePreview, findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('close-attachment-preview')));
      await tester.pumpAndSettle();
      final textCandidate = find.byKey(
        const ValueKey('attachment-candidate-1'),
      );
      expect(tester.widget<ListTile>(textCandidate).onTap, isNull);
      expect(find.text('agenda.txt'), findsOneWidget);
      expect(find.textContaining('Review the checklist.'), findsNothing);
      await tester.tap(textCandidate);
      await tester.pumpAndSettle();
      expect(confirm, findsOneWidget);
      tester.view.physicalSize = const Size(1100, 700);
      await tester.pumpAndSettle();
      await captureWidgetScreenshot(
        tester,
        root,
        'chat-attachment-confirm-wide',
      );

      final remove = find.descendant(
        of: find.byKey(const ValueKey('attachment-candidate-2')),
        matching: find.byTooltip('Remove attachment'),
      );
      await tester.tap(remove);
      await tester.pumpAndSettle();
      expect(find.text('Send (2)'), findsOneWidget);
      await tester.tap(confirm);
      await tester.pumpAndSettle();
      for (var attempt = 0; attempt < 20 && bridge.sent.isEmpty; attempt++) {
        await tester.runAsync(
          () => Future<void>.delayed(const Duration(milliseconds: 10)),
        );
        await tester.pump(const Duration(milliseconds: 25));
      }
      expect(bridge.sent.map((file) => file.$1), ['alice', 'alice']);
      expect(bridge.sent.map((file) => file.$3), ['cover.jpg', 'agenda.txt']);
      expect(bridge.sent.first.$2, orderedEquals(image));
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('JPEG preserves source bytes and resolution when it fits', (
    tester,
  ) async {
    final source = image_codec.encodeJpg(
      image_codec.Image(width: 720, height: 360),
    );
    await tester.runAsync(() async {
      await expectLater(
        prepareAttachmentImage(
          source,
          source.length - 1,
          sourceFormat: LocalImageFormat.jpeg,
        ),
        throwsFormatException,
      );
      final prepared = await prepareAttachmentImage(
        source,
        source.length,
        sourceFormat: LocalImageFormat.jpeg,
      );
      expect(prepared.bytes, same(source));
      expect(prepared.thumbnail?.width, 96);
      prepared.thumbnail?.dispose();
      final preview = await decodeAttachmentImage(
        prepared.bytes,
        LocalImageFormat.jpeg,
      );
      try {
        expect(preview.width, 720);
        expect(preview.height, 360);
      } finally {
        preview.dispose();
      }
    });
  });

  testWidgets(
    'an image outside the preview pixel budget can be sent as an original',
    (tester) async {
      final source = image_codec.encodePng(
        image_codec.Image(width: 64, height: 4097),
      );
      await tester.runAsync(() async {
        final selected = await prepareAttachmentImage(
          source,
          null,
          sourceFormat: LocalImageFormat.png,
        );
        expect(selected.thumbnail, isNull);
        expect(selected.bytes, same(source));
      });
    },
  );

  testWidgets('media cards open a user-controlled in-memory preview', (
    tester,
  ) async {
    if (!Platform.isMacOS) return;
    mockKeyboardPresence(false);
    tester.view.physicalSize = const Size(325, 590);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final clip = File('../../tests/fixtures/media/playback.mp4')
        .readAsBytesSync();
    final bridge = _ImageWorkspaceBridge(clip);
    bridge.cached.add('clip');
    bridge.show(
      'alice',
      attachments: (
        read: 'read-attachment',
        send: 'send-attachment',
        label: 'Add attachment',
        maxBytes: 128 * 1024,
        maxCount: 4,
        pageTransfer: false,
        formats: ['m4a', 'mp4'],
      ),
      items: [
        PluginListItem(
          'clip',
          'playback.mp4',
          side: PluginMessageSide.incoming,
          attachmentBytes: clip.length,
          attachmentSha256: pluginAttachmentSha256(clip),
          attachmentName: 'playback.mp4',
        ),
      ],
    );
    final calls = <String>[];
    final playbackCommands = <String>[];
    late int sourceId;
    MethodChannel? controls;
    var playing = false;
    var position = 0;
    Completer<void>? delayedPoll;
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(SystemChannels.platform_views, (
      call,
    ) async {
      calls.add(call.method);
      if (call.method == 'create') {
        expect(call.arguments['viewType'], 'app.ekdys/media');
        final params = call.arguments['params'] as Uint8List;
        final media = const StandardMessageCodec().decodeMessage(
          ByteData.sublistView(params),
        ) as Map;
        expect(media['format'], 'video');
        expect(media['size'], clip.length);
        expect(media['id'], isPositive);
        sourceId = media['id'] as int;
        expect(media.containsKey('bytes'), isFalse);
        controls = MethodChannel('app.ekdys/media/${call.arguments['id']}');
        messenger.setMockMethodCallHandler(controls!, (request) async {
          playbackCommands.add(request.method);
          if (request.method == 'state') await delayedPoll?.future;
          if (request.method == 'play') playing = true;
          if (request.method == 'pause') playing = false;
          if (request.method == 'seek') position = request.arguments as int;
          return {
            'status': 'ready',
            'duration': 7200000,
            'position': position,
            'playing': playing,
          };
        });
      }
      return null;
    });
    addTearDown(
      () => messenger.setMockMethodCallHandler(
        SystemChannels.platform_views,
        null,
      ),
    );
    addTearDown(() {
      if (controls != null) messenger.setMockMethodCallHandler(controls!, null);
    });
    await loadScreenshotFonts(tester);
    final root = GlobalKey();
    await tester.pumpWidget(
      RepaintBoundary(
        key: root,
        child: EkdysClient(
          bridge: bridge,
          themes: await _chatScreenshotTheme(),
        ),
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
    await tester.pumpAndSettle();
    expect(bridge.reads, 0);
    expect(bridge.cacheQueries, isEmpty);
    expect(find.byIcon(Icons.play_circle_outline_rounded), findsOneWidget);
    final card = find.byKey(const ValueKey('plugin-attachment-clip'));
    await tester.tap(card);
    await tester.pumpAndSettle();
    expect(bridge.reads, 1);
    expect(calls, ['create']);
    Future<Object?> read(int id) async {
      const codec = StandardMethodCodec();
      final response = await messenger.handlePlatformMessage(
        'app.ekdys/media/source',
        codec.encodeMethodCall(MethodCall('read', [id, 0, 16])),
        null,
      );
      return codec.decodeEnvelope(response!);
    }

    final first = sourceId;
    expect(await read(first), clip.sublist(0, 16));
    expect(find.byType(Dialog), findsNothing);
    final player = find.byType(AppKitView);
    final message = find.byKey(const ValueKey('plugin-item-clip'));
    final narrowPlayer = tester.getSize(player);
    expect(narrowPlayer.width / narrowPlayer.height, closeTo(16 / 9, 0.01));
    expect(narrowPlayer.width, tester.getSize(message).width);
    expect(find.text('playback.mp4'), findsNothing);
    expect(tester.getSize(card).width, narrowPlayer.width);
    expect(find.byIcon(Icons.play_circle_outline_rounded), findsNothing);
    final toggle = find.byKey(const ValueKey('toggle-media-playback'));
    expect(tester.widget<IconButton>(toggle).tooltip, 'Play');
    expect(playbackCommands, ['state']);
    expect(find.text('0:00 / 2:00:00'), findsOneWidget);
    await captureWidgetScreenshot(tester, root, 'chat-video-preview-narrow');
    tester.view.physicalSize = const Size(1100, 700);
    await tester.pumpAndSettle();
    final widePlayer = tester.getSize(player);
    expect(widePlayer.width, greaterThan(narrowPlayer.width));
    expect(widePlayer.width / widePlayer.height, closeTo(16 / 9, 0.01));
    expect(widePlayer.width, tester.getSize(message).width);
    await tester.tap(toggle);
    await tester.pump();
    final beforeClockChange = playbackCommands.length;
    await tester.pump(const Duration(milliseconds: 250));
    expect(playbackCommands, hasLength(beforeClockChange));
    await tester.pumpAndSettle();
    expect(tester.widget<IconButton>(toggle).tooltip, 'Pause');
    expect(playbackCommands, contains('play'));
    tester.binding.handleMemoryPressure();
    await tester.pump();
    expect(tester.widget<IconButton>(toggle).tooltip, 'Pause');
    expect(await read(first), clip.sublist(0, 16));
    await captureWidgetScreenshot(tester, root, 'chat-video-preview-wide');
    delayedPoll = Completer<void>();
    await tester.pump(const Duration(seconds: 1));
    expect(playbackCommands.last, 'state');
    await tester.tap(toggle);
    expect(playbackCommands.last, 'state');
    delayedPoll.complete();
    delayedPoll = null;
    await tester.pumpAndSettle();
    expect(tester.widget<IconButton>(toggle).tooltip, 'Play');
    expect(playbackCommands, contains('pause'));
    final progress = find.byType(Slider);
    expect(progress, findsOneWidget);
    await tester.tapAt(tester.getCenter(progress));
    await tester.pumpAndSettle();
    expect(playbackCommands.last, 'seek');
    expect(position, inInclusiveRange(3500000, 3700000));
    final collapse = find.byKey(
      const ValueKey('plugin-attachment-collapse-clip'),
    );
    await tester.ensureVisible(collapse);
    await tester.tap(collapse);
    await tester.pumpAndSettle();
    expect(
      calls.where((call) => call == 'dispose').length,
      calls.where((call) => call == 'create').length,
    );
    expect(await read(first), isNull);
    await tester.tap(card);
    await tester.pumpAndSettle();
    expect(sourceId, isNot(first));
    expect(await read(first), isNull);
    expect(await read(sourceId), clip.sublist(0, 16));
    expect(tester.takeException(), isNull);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(await read(sourceId), isNull);
  });

  testWidgets('attachment panel pages after four columns and two rows', (
    tester,
  ) async {
    const panelKey = ValueKey('attachment-grid');
    var selected = -1;
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: Align(
            alignment: AlignmentDirectional.topStart,
            child: MediaQuery.withClampedTextScaling(
              minScaleFactor: 2,
              maxScaleFactor: 2,
              child: SizedBox(
                width: 301,
                child: PluginAttachmentPanel(
                  key: panelKey,
                  actions: [
                    for (var index = 0; index < 9; index++)
                      (
                        id: 'attachment-$index',
                        icon: Icons.attach_file,
                        label: 'Action ${index + 1}',
                        run: () => selected = index,
                      ),
                  ],
                  enabled: true,
                  onSelected: (run) => run(),
                ),
              ),
            ),
          ),
        ),
      ),
    );
    Finder action(int index) => find.byKey(ValueKey('attachment-$index'));
    final first = tester.getTopLeft(action(0));
    expect(tester.getTopLeft(action(3)).dy, first.dy);
    expect(tester.getTopLeft(action(4)).dx, first.dx);
    expect(tester.getTopLeft(action(4)).dy, greaterThan(first.dy));
    expect(action(8).hitTestable(), findsNothing);
    await tester.drag(find.byKey(panelKey), const Offset(-270, 0));
    await tester.pumpAndSettle();
    expect(tester.getTopLeft(action(8)), first);
    await tester.tap(action(8));
    expect(selected, 8);
    expect(tester.takeException(), isNull);
  });

  testWidgets('conversation text expands and supports copying a selection', (
    tester,
  ) async {
    mockKeyboardPresence(false);
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(390, 700);
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = _WorkspaceBridge(conversation: true);
    final message = List.filled(28, 'A longer message').join(' ');
    final platform =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    String? clipboard;
    platform.setMockMethodCallHandler(SystemChannels.platform, (call) async {
      if (call.method == 'Clipboard.setData') {
        clipboard = (call.arguments as Map)['text'] as String;
      }
      return null;
    });
    addTearDown(
      () => platform.setMockMethodCallHandler(SystemChannels.platform, null),
    );
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    bridge.show(
      'alice',
      items: [
        PluginListItem(
          'first',
          message,
          side: PluginMessageSide.incoming,
          highlights: const [(start: 2, end: 8)],
        ),
      ],
    );
    await tester.pumpAndSettle();
    await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    final expand = find.byKey(const ValueKey('plugin-expand-first'));
    await tester.tap(expand);
    await tester.pumpAndSettle();
    expect(find.text('Full message'), findsOneWidget);
    final rich = tester.widget<SelectableText>(
      find.descendant(
        of: find.byType(AlertDialog),
        matching: find.byType(SelectableText),
      ),
    );
    final spans = rich.textSpan!.children!.cast<TextSpan>();
    expect(spans[0].style, isNull);
    expect(spans[1].text, 'longer');
    expect(spans[1].style?.fontWeight, FontWeight.w700);
    expect(spans[2].style, isNull);
    final selection = find.descendant(
      of: find.byType(AlertDialog),
      matching: find.byType(EditableText),
    );
    final editable = tester.state<EditableTextState>(selection);
    final text = editable.renderEditable;
    await tester.longPressAt(
      text.localToGlobal(
        text.getLocalRectForCaret(const TextPosition(offset: 4)).center,
      ),
    );
    await tester.pumpAndSettle();
    await tester.tap(find.text('Copy'));
    await tester.pumpAndSettle();
    expect(clipboard, 'longer');
    bridge.show('bob');
    await tester.pumpAndSettle();
    expect(find.text(message), findsNothing);
    await tester.tap(find.text('Close'));
    await tester.pumpAndSettle();
    expect(tester.takeException(), isNull);
  });

  testWidgets('distant quotes locate a lazy variable-height row on demand', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    tester.view.physicalSize = const Size(1150, 580);
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final bridge = _WorkspaceBridge(conversation: true);
    bridge.show(
      'alice',
      items: [
        for (var i = 0; i < 60; i++)
          PluginListItem(
            'message-$i',
            'Paragraph $i ' * (1 + i % 20),
            side: PluginMessageSide.incoming,
          ),
        const PluginListItem(
          'reply',
          'Latest response',
          side: PluginMessageSide.outgoing,
          quote: (id: 'message-2', author: 'Alice', text: 'Paragraph 2'),
        ),
      ],
    );
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final target = find.byKey(const ValueKey('plugin-item-message-2'));
    expect(target, findsNothing);
    final reply = find.byKey(const ValueKey('plugin-quote-reply'));
    await tester.tap(reply);
    await tester.pumpAndSettle();
    expect(target, findsOneWidget);
    final decoration =
        tester.widget<AnimatedContainer>(target).decoration! as BoxDecoration;
    expect(decoration.boxShadow, isNotEmpty);
    expect(reply, findsNothing);
    await tester.pumpWidget(const SizedBox.shrink());
    expect(tester.takeException(), isNull);
  });

  testWidgets(
    'quotes survive resizing and clear when the source is withdrawn',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1160, 760);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = _WorkspaceBridge(conversation: true);
      const messages = [
        PluginListItem(
          'first',
          'A😀 apple and a note',
          side: PluginMessageSide.incoming,
          sender: 'Alice',
          canQuote: true,
        ),
        PluginListItem(
          'second',
          'I already saw it',
          side: PluginMessageSide.outgoing,
          menuAction: PluginAction('retract', 'Retract'),
          quote: (id: 'first', author: 'Alice', text: 'a note'),
        ),
        PluginListItem(
          'third',
          'An earlier reply',
          side: PluginMessageSide.outgoing,
          quote: (id: 'older', author: 'Bob', text: null),
        ),
      ];
      bridge.show('alice', items: messages);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();

      final original = find.byKey(const ValueKey('plugin-item-first'));
      final reply = find.byKey(const ValueKey('plugin-quote-second'));
      final draft = find.byKey(const ValueKey('plugin-quote-draft'));
      final input = find.byKey(const ValueKey('plugin-input'));
      expect(
        tester.getTopLeft(original).dy,
        lessThan(tester.getTopLeft(reply).dy),
      );
      expect(
        find.descendant(
          of: find.byKey(const ValueKey('plugin-item-second')),
          matching: reply,
        ),
        findsOneWidget,
      );
      expect(find.text('Original message withdrawn'), findsOneWidget);
      await tester.tap(reply);
      await tester.pumpAndSettle();
      BoxDecoration originalBackground() =>
          tester.widget<AnimatedContainer>(original).decoration!
              as BoxDecoration;
      expect(originalBackground().boxShadow, isNotEmpty);
      await tester.pump(const Duration(milliseconds: 1100));
      await tester.pumpAndSettle();
      expect(originalBackground().boxShadow, isEmpty);

      final outgoing = tester.state<EditableTextState>(
        find.descendant(
          of: find.byKey(const ValueKey('plugin-item-second')),
          matching: find.byType(EditableText),
        ),
      );
      final outgoingText = outgoing.renderEditable;
      await tester.longPressAt(
        outgoingText.localToGlobal(
          outgoingText
              .getLocalRectForCaret(const TextPosition(offset: 4))
              .center,
        ),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.text('Retract'));
      await tester.pumpAndSettle();
      expect(bridge.messageAction, ('retract', 'second'));

      Future<void> quoteWord() async {
        final editable = tester.state<EditableTextState>(
          find.descendant(of: original, matching: find.byType(EditableText)),
        );
        final render = editable.renderEditable;
        await tester.longPressAt(
          render.localToGlobal(
            render.getLocalRectForCaret(const TextPosition(offset: 6)).center,
          ),
        );
        await tester.pumpAndSettle();
        await tester.tap(find.text('Quote selected text'));
        await tester.pumpAndSettle();
        expect(
          find.descendant(of: draft, matching: find.text('apple')),
          findsOneWidget,
        );
        expect(
          tester.getBottomLeft(draft).dy,
          lessThan(tester.getTopLeft(input).dy),
        );
      }

      await quoteWord();
      await tester.enterText(input, 'Keep this draft');
      await tester.tap(find.byTooltip('Remove quote'));
      await tester.pumpAndSettle();
      expect(draft, findsNothing);
      expect(find.text('Keep this draft'), findsOneWidget);
      await quoteWord();
      tester.view.physicalSize = const Size(390, 700);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();
      expect(
        tester.getBottomLeft(draft).dy,
        lessThan(tester.getTopLeft(input).dy),
      );
      expect(reply, findsOneWidget);
      expect(find.text('Keep this draft'), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('plugin-page-back')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();
      expect(find.text('Keep this draft'), findsOneWidget);
      expect(draft, findsOneWidget);
      await tester.enterText(input, 'Narrow reply');
      await tester.pump();
      await tester.tap(find.byKey(const ValueKey('plugin-submit')));
      await tester.pumpAndSettle();
      expect(bridge.sentQuote?.toJson(), {
        'id': 'first',
        'range': {'start': 3, 'end': 8},
      });
      expect(draft, findsNothing);
      await tester.tap(find.byKey(const ValueKey('plugin-page-back')));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();
      expect(find.text('Narrow reply'), findsNothing);

      tester.view.physicalSize = const Size(1160, 760);
      await tester.pumpAndSettle();
      await quoteWord();
      await tester.enterText(input, 'Draft after withdrawal');
      bridge.show(
        'alice',
        items: [
          const PluginListItem(
            'first',
            null,
            side: PluginMessageSide.incoming,
            sender: 'Alice',
          ),
          const PluginListItem(
            'second',
            'I already saw it',
            side: PluginMessageSide.outgoing,
            quote: (id: 'first', author: 'Alice', text: null),
          ),
          messages.last,
        ],
      );
      await tester.pumpAndSettle();
      expect(find.text('Message withdrawn'), findsOneWidget);
      expect(
        tester.getTopLeft(original).dy,
        lessThan(tester.getTopLeft(reply).dy),
      );
      expect(originalBackground().color, isNull);
      expect(tester.getSize(original).height, lessThan(28));
      expect(find.text('Original message withdrawn'), findsNWidgets(2));
      expect(find.text('a note'), findsNothing);
      expect(
        find.descendant(of: original, matching: find.byType(SelectableText)),
        findsNothing,
      );
      expect(find.byKey(const ValueKey('plugin-expand-first')), findsNothing);
      expect(draft, findsNothing);
      expect(find.text('Draft after withdrawal'), findsOneWidget);
      await tester.tap(reply);
      await tester.pumpAndSettle();
      expect(originalBackground().color, isNotNull);
      await tester.pump(const Duration(milliseconds: 1100));
      await tester.pumpAndSettle();
      expect(originalBackground().color, isNull);
      await tester.tap(find.byKey(const ValueKey('plugin-submit')));
      await tester.pumpAndSettle();
      expect(bridge.sentQuote, isNull);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('same-named message senders open separate profiles', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1200, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = _WorkspaceBridge(conversation: true);
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    bridge.show(
      'alice',
      items: const [
        PluginListItem(
          'first',
          'First message',
          side: PluginMessageSide.incoming,
          sender: 'Alex',
          senderId: 'user:first',
        ),
        PluginListItem(
          'second',
          'Second message',
          side: PluginMessageSide.incoming,
          sender: 'Alex',
          senderId: 'user:second',
        ),
      ],
    );
    await tester.pumpAndSettle();
    for (final id in ['first', 'second']) {
      await tester.tap(find.byKey(ValueKey('plugin-sender-$id')));
      await tester.pumpAndSettle();
      expect(find.text('User profile'), findsOneWidget);
      expect(find.text('user:$id'), findsOneWidget);
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
    }
  });

  testWidgets('historical author and quote use the selected labels', (
    tester,
  ) async {
    final bridge = _WorkspaceBridge(conversation: true);
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    bridge.show(
      'alice',
      items: const [
        PluginListItem(
          'first',
          null,
          side: PluginMessageSide.incoming,
          sender: 'Historical author',
          senderId: 'user:first',
        ),
        PluginListItem(
          'second',
          'Retained reply',
          side: PluginMessageSide.outgoing,
          quote: (id: 'first', author: 'Historical author', text: null),
        ),
      ],
      localizations: const {
        'en': (
          text: null,
          trayLabel: null,
          navigationLabel: null,
          navigationEmptyText: null,
          labels: {
            'item.first.sender': 'Deleted sender',
            'item.second.quote-author': 'Deleted quoted author',
          },
        ),
      },
    );
    await tester.pumpAndSettle();
    expect(find.textContaining('Deleted sender'), findsOneWidget);
    expect(find.text('Deleted quoted author'), findsOneWidget);
  });

  testWidgets('account chat reuses the signed-in avatar for its owner', (
    tester,
  ) async {
    tester.view.physicalSize = const Size(1100, 700);
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetPhysicalSize);
    addTearDown(tester.view.resetDevicePixelRatio);
    final bridge = _WorkspaceBridge(conversation: true, usesAccount: true);
    final runtime = TestServerRuntime()..passwordOnly = true;
    final account = AccountConnection(
      capabilities: testAccountCapabilities,
      runtime: runtime,
      storage: TestServerPreferences(),
    );
    addTearDown(account.dispose);
    bridge.account = account;
    const owner = 'user:11111111111111111111111111111111';
    const traffic = {'uploaded': 10, 'downloaded': 20, 'elapsedMicros': 1000};
    const platform = MethodChannel('app.ekdys/account');
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(
      platform,
      (call) async => switch (call.method) {
        'signIn' => {'id': owner, 'traffic': traffic},
        'profile' => {
          'nickname': 'Alex',
          'mailbox': 'alex@example.test',
          'traffic': traffic,
          'moderation': {
            'avatar': 'none',
            'nickname': 'none',
            'avatarWait': 0,
            'nicknameWait': 0,
            'submission': null,
          },
          'pixels': Uint8List(2 + 64 * 64 * 4)..[1] = 100,
        },
        _ => throw MissingPluginException(call.method),
      },
    );
    addTearDown(() => messenger.setMockMethodCallHandler(platform, null));
    await account.saveServer(runtime.origin, Uint8List.fromList([123, 125]));
    expect(await account.signIn({}), isTrue);
    expect(await tester.runAsync(account.refreshProfile), isTrue);
    final avatar = account.avatar!;
    bridge.show(
      'alice',
      items: const [
        PluginListItem(
          'one',
          'Hello',
          side: PluginMessageSide.incoming,
          sender: 'Alex',
          senderId: 'user:22222222222222222222222222222222',
        ),
        PluginListItem(
          'two',
          'Welcome',
          side: PluginMessageSide.outgoing,
          sender: 'Alex',
          senderId: owner,
        ),
      ],
    );
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: PluginWorkspace(
            bridge: bridge,
            strings: ClientStrings.resolve(const Locale('en')),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    final own = find.byKey(const ValueKey('plugin-sender-two'));
    final other = find.byKey(const ValueKey('plugin-sender-one'));
    final pixels = find.byWidgetPredicate(
      (widget) =>
          widget is RawImage && widget.image == avatar.frames.first.image,
    );
    expect(find.descendant(of: own, matching: pixels), findsOneWidget);
    expect(find.descendant(of: other, matching: pixels), findsNothing);
    await tester.tap(own);
    await tester.pumpAndSettle();
    expect(
      find.descendant(of: find.byType(AlertDialog), matching: pixels),
      findsOneWidget,
    );
    await tester.pumpWidget(const SizedBox());
    await account.close();
  });

  testWidgets(
    'inserting a suggestion preserves the conversation draft and cursor',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.physicalSize = const Size(1200, 700);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = _WorkspaceBridge(
        conversation: true,
        suggestions: [
          '@member',
          for (var i = 1; i <= 12; i++) '@room-member-$i',
          '@someone',
        ],
      );
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      final field = find.byKey(const ValueKey('plugin-input'));
      final editorPosition = tester.getRect(field);
      final controller = tester.widget<TextField>(field).controller!;
      controller.value = const TextEditingValue(
        text: 'Hello @ tomorrow',
        selection: TextSelection.collapsed(offset: 7),
      );
      await tester.pump();
      final search = find.byKey(const ValueKey('plugin-suggestion-search'));
      final popup = find.byKey(const ValueKey('plugin-suggestion-popup'));
      expect(search, findsOneWidget);
      expect(tester.getRect(field), editorPosition);
      expect(tester.getRect(popup).bottom, lessThan(editorPosition.top));
      await tester.enterText(search, 'member');
      await tester.pump();
      expect(
        find.byKey(const ValueKey('plugin-suggestion-@someone')),
        findsNothing,
      );
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowDown);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(controller.text, 'Hello @member tomorrow');
      expect(controller.selection.baseOffset, 'Hello @member '.length);
      expect(search, findsNothing);

      await tester.enterText(field, '@');
      await tester.pumpAndSettle();
      final lastOption = find.byKey(
        const ValueKey('plugin-suggestion-@someone'),
      );
      expect(lastOption.hitTestable(), findsNothing);
      await tester.sendKeyEvent(LogicalKeyboardKey.arrowUp);
      await tester.pumpAndSettle();
      expect(lastOption.hitTestable(), findsOneWidget);
      await tester.sendKeyEvent(LogicalKeyboardKey.enter);
      await tester.pumpAndSettle();
      expect(controller.text, '@someone ');

      await tester.enterText(field, '@');
      await tester.pumpAndSettle();
      await tester.enterText(search, 'Else');
      await tester.pumpAndSettle();
      expect(find.text('Someone Else'), findsOneWidget);
      await tester.tap(lastOption);
      await tester.pumpAndSettle();
      expect(controller.text, '@someone ');

      tester.view.physicalSize = const Size(390, 700);
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('plugin-page-alice')));
      await tester.pumpAndSettle();
      await tester.enterText(field, '@');
      await tester.pumpAndSettle();
      expect(tester.getRect(popup).right, lessThanOrEqualTo(390));
      expect(tester.getRect(popup).bottom, lessThan(tester.getRect(field).top));
      await tester.sendEventToBinding(
        PointerScrollEvent(
          kind: PointerDeviceKind.mouse,
          position: tester.getCenter(popup),
          scrollDelta: const Offset(0, 600),
        ),
      );
      await tester.pumpAndSettle();
      expect(lastOption.hitTestable(), findsOneWidget);
      await tester.tap(lastOption);
      await tester.pumpAndSettle();
      expect(tester.widget<TextField>(field).controller!.text, '@someone ');
      expect(popup, findsNothing);
    },
  );
  testWidgets(
    'workspace dialogs cover the underlying conversation and dispatch scoped tabs',
    (tester) async {
      mockKeyboardPresence(false);
      final bridge = _WorkspaceBridge(conversation: true);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(390, 700);
      addTearDown(tester.view.resetDevicePixelRatio);
      addTearDown(tester.view.resetPhysicalSize);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      final alice = find.byKey(const ValueKey('plugin-page-alice'));
      expect(alice.hitTestable(), findsOneWidget);
      void showRequests({bool? incoming}) {
        final rowActions = incoming == null
            ? const <(String, String)>[]
            : incoming
            ? const [('accept', 'Accept'), ('decline', 'Decline')]
            : const [('withdraw', 'Withdraw')];
        bridge.view = PluginView.parse({
          'revision': bridge.view!.revision + 1,
          'view': {
            'text': '',
            'actions': [
              {'id': 'close', 'label': 'Close'},
              {'id': 'incoming', 'label': 'Received'},
              {'id': 'outgoing', 'label': 'Sent'},
            ],
            'dialog': {
              'title': 'Friend requests',
              'closeAction': 'close',
              'tabs': {
                'actions': ['incoming', 'outgoing'],
                'selected': incoming == false ? 'outgoing' : 'incoming',
              },
            },
            'navigation': {
              'id': 'request',
              'label': 'Requests',
              'emptyText': 'No received requests',
              'selected': null,
              'items': [
                if (incoming != null)
                  {
                    'id': 'r0',
                    'label': 'Alex',
                    'accountId': 'user:${'b' * 32}',
                  },
              ],
              if (rowActions.isNotEmpty)
                'entryActions': [
                  for (final (id, label) in rowActions)
                    {
                      'id': id,
                      'label': label,
                      'items': ['r0'],
                    },
                ],
            },
          },
        });
        bridge.notifyListeners();
      }

      showRequests();
      final title = find.text('Friend requests');
      final close = find.byKey(const ValueKey('plugin-dialog-close'));
      for (final width in [390.0, 1120.0]) {
        tester.view.physicalSize = Size(width, 700);
        await tester.pumpAndSettle();
        expect(title, findsOneWidget);
        expect(find.byKey(const ValueKey('page-title')), findsNothing);
        expect(find.text('No received requests'), findsOneWidget);
        expect(alice, findsOneWidget);
        expect(alice.hitTestable(), findsNothing);
        final received = find.byKey(
          const ValueKey('plugin-dialog-tab-incoming'),
        );
        final sent = find.byKey(const ValueKey('plugin-dialog-tab-outgoing'));
        expect(tester.widget<ChoiceChip>(received).selected, isTrue);
        await tester.tap(sent);
        expect(bridge.dispatchedAction, 'outgoing');
        await tester.tap(close);
        expect(bridge.dispatchedAction, 'close');
        expect(tester.takeException(), isNull);
      }
      final row = find.byKey(const ValueKey('plugin-dialog-entry-r0'));
      for (final width in [320.0, 1120.0]) {
        tester.view.physicalSize = Size(width, 700);
        for (final incoming in [true, false]) {
          showRequests(incoming: incoming);
          await tester.pumpAndSettle();
          expect(
            find.descendant(of: row, matching: find.text('Alex')),
            findsOneWidget,
          );
          expect(
            find.descendant(
              of: row,
              matching: find.byIcon(Icons.chevron_right_rounded),
            ),
            findsNothing,
          );
          for (final action
              in incoming ? ['accept', 'decline'] : ['withdraw']) {
            final button = find.byKey(
              ValueKey(('plugin-dialog-row-action', 'r0', action)),
            );
            expect(button.hitTestable(), findsOneWidget);
            await tester.tap(button);
            expect(bridge.entryAction, (action, 'r0'));
          }
          expect(tester.takeException(), isNull);
        }
      }
      bridge.show('alice');
      await tester.pumpAndSettle();
      expect(title, findsNothing);
      expect(alice.hitTestable(), findsOneWidget);
    },
  );

  testWidgets(
    'empty chat omits the header avatar and options use menu controls',
    (tester) async {
      tester.view.physicalSize = const Size(1120, 700);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = _WorkspaceBridge(conversation: true)
        ..show('alice', items: []);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      final header = find.byKey(const ValueKey('plugin-conversation-header'));
      expect(header, findsOneWidget);
      expect(
        find.descendant(of: header, matching: find.text('Alice')),
        findsOneWidget,
      );
      expect(
        find.descendant(of: header, matching: find.byType(CircleAvatar)),
        findsNothing,
      );
      await tester.tap(
        find.byKey(const ValueKey('plugin-header-conversation-options')),
      );
      expect(bridge.dispatchedAction, 'conversation-options');

      bridge.view = PluginView.parse({
        'revision': 3,
        'view': {
          'text': '',
          'actions': [
            {'id': 'close', 'label': 'Close'},
            {'id': 'search-history', 'label': 'Search chat history'},
            {
              'id': 'remove-friend',
              'label': 'Remove friend',
              'destructive': true,
            },
          ],
          'settings': [
            {'id': 'pin', 'label': 'Pin conversation', 'enabled': false},
            {'id': 'mute', 'label': 'Mute notifications', 'enabled': true},
          ],
          'dialog': {
            'title': 'Chat settings',
            'closeAction': 'close',
            'menu': true,
          },
        },
      });
      bridge.notifyListeners();
      await tester.pumpAndSettle();
      final mute = find.byKey(const ValueKey('plugin-dialog-setting-mute'));
      expect(find.text('Chat settings'), findsOneWidget);
      expect(tester.widget<Switch>(mute).value, isTrue);
      await tester.tap(find.text('Mute notifications'));
      expect(bridge.settingChange, isNull);
      await tester.tap(mute);
      expect(bridge.settingChange, ('mute', false));
      final menu = find.byKey(const ValueKey('plugin-dialog'));
      final workspace = find.byType(PluginWorkspace);
      final wideBounds = tester.getRect(workspace);
      final wideMenu = tester.getRect(menu);
      expect(wideMenu.right, closeTo(wideBounds.right - 12, 1));
      expect(wideMenu.top, greaterThan(wideBounds.top));
      expect(wideMenu.width, lessThanOrEqualTo(480));

      tester.view.physicalSize = const Size(320, 340);
      await tester.pumpAndSettle();
      final narrowBounds = tester.getRect(workspace);
      final narrowMenu = tester.getRect(menu);
      expect(narrowMenu.bottom, closeTo(narrowBounds.bottom, 1));
      expect(narrowMenu.width, closeTo(narrowBounds.width, 1));
      expect(find.byKey(const ValueKey('plugin-page-back')), findsOneWidget);
      final remove = find.byKey(const ValueKey('action-remove-friend'));
      final close = find.byKey(const ValueKey('plugin-dialog-close'));
      expect(remove.hitTestable(), findsNothing);
      await tester.ensureVisible(remove);
      await tester.pumpAndSettle();
      expect(close.hitTestable(), findsOneWidget);
      await tester.tap(remove);
      expect(bridge.dispatchedAction, 'remove-friend');
      await tester.tap(close);
      expect(bridge.dispatchedAction, 'close');
      expect(tester.takeException(), isNull);
      await tester.pumpWidget(const SizedBox.shrink());
    },
  );

  testWidgets('macOS tray close preserves an account plugin until it stops', (
    tester,
  ) async {
    final bridge = _WorkspaceBridge(usesAccount: true)
      ..view = const PluginView(
        1,
        'Current workspace',
        [],
        trayLabel: 'Current',
      );
    final messenger =
        TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
    const channel = MethodChannel('app.ekdys/desktop');
    const codec = StandardMethodCodec();
    final calls = <MethodCall>[];
    messenger.setMockMethodCallHandler(channel, (call) async {
      calls.add(call);
      return call.method == 'configure' ? true : null;
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await tester.pumpWidget(EkdysClient(bridge: bridge));
    await tester.pumpAndSettle();
    final tray = calls.lastWhere((call) => call.method == 'configure');
    final entries = (tray.arguments as Map)['entries'] as List;
    expect(entries, [
      {'id': matches(RegExp(r'^entry:[1-9][0-9]*$')), 'label': 'Current'},
    ]);

    final reply = Completer<Object?>();
    await messenger.handlePlatformMessage(
      channel.name,
      codec.encodeMethodCall(const MethodCall('prepareForTray')),
      (data) => reply.complete(codec.decodeEnvelope(data!)),
    );
    expect(await reply.future, 'hide');
    final view = bridge.view;
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
    await tester.pumpAndSettle();
    expect(bridge.view, same(view));
    expect(calls.where((call) => call.method == 'suspendHidden'), isEmpty);

    await bridge.stop();
    await tester.pumpAndSettle();
    expect(calls.where((call) => call.method == 'suspendHidden'), hasLength(1));
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
    tester.binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
    await tester.pumpWidget(const SizedBox.shrink());
  });

  testWidgets(
    'host management and plugin workspace keep separate controls and lifecycle',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.physicalSize = const Size(1280, 800);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = ClientBridge()
        ..status = BridgeStatus.active
        ..plugin = 'dev.ekdys.widget'
        ..view = const PluginView(1, 'Plugin-owned content', [
          PluginAction('allow-session', 'Plugin action'),
        ]);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      await tester.pumpAndSettle();
      expect(find.byType(PluginWorkspace), findsOneWidget);
      expect(find.byType(PluginManagerPanel), findsNothing);
      expect(find.text('Plugin-owned content'), findsOneWidget);
      expect(
        tester.getSize(find.byType(PluginWorkspace)).height,
        greaterThan(600),
      );
      final revoke = find.byKey(const ValueKey('revoke-dev.ekdys.widget'));
      expect(revoke, findsNothing);
      expect(find.byKey(const ValueKey('allow-session')), findsNothing);
      expect(
        find.byKey(const ValueKey('action-allow-session')),
        findsOneWidget,
      );
      await tester.tap(find.byKey(const ValueKey('navigation-plugins')));
      await tester.pumpAndSettle();
      expect(find.byType(PluginManagerPanel), findsOneWidget);
      expect(find.byType(PluginWorkspace), findsNothing);
      expect(find.text('Plugin management'), findsOneWidget);
      expect(find.text('Plugin-owned content'), findsNothing);
      expect(revoke, findsNothing);
      expect(bridge.status, BridgeStatus.active);
      expect(
        find.byKey(const ValueKey('navigation-dev.ekdys.widget')),
        findsNothing,
      );
      await tester.tap(find.text('Open workspace'));
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      expect(bridge.status, BridgeStatus.active);
      expect(bridge.view?.text, 'Plugin-owned content');
      await tester.tap(find.byKey(const ValueKey('navigation-plugins')));
      await tester.pumpAndSettle();
      final toggle = find.byKey(
        const ValueKey('plugin-switch-dev.ekdys.widget'),
      );
      expect(tester.widget<Switch>(toggle).value, isTrue);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(bridge.view, isNull);
    },
  );
  testWidgets(
    'desktop sidebar uses the window title bar and releases it on narrow screens',
    (tester) async {
      const channel = MethodChannel('app.ekdys/sidebar');
      final messenger = tester.binding.defaultBinaryMessenger;
      Map<Object?, Object?>? button;
      messenger.setMockMethodCallHandler(channel, (call) async {
        expect(call.method, 'update');
        button = call.arguments as Map<Object?, Object?>?;
        return null;
      });
      addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1080, 600);
      await tester.pumpWidget(EkdysClient(bridge: ClientBridge()));
      await tester.pumpAndSettle();
      expect(button?['enabled'], isTrue);
      expect(button?['hidden'], isFalse);
      expect(find.byKey(const ValueKey('toggle-navigation')), findsNothing);
      final edge = find.byKey(const ValueKey('resize-navigation-edge'));
      expect(tester.getTopLeft(edge).dy, 0);

      Future<void> send(String action) async {
        await messenger.handlePlatformMessage(
          channel.name,
          channel.codec.encodeMethodCall(MethodCall(action)),
          (_) {},
        );
        await tester.pumpAndSettle();
      }

      await send('toggle');
      expect(button?['hidden'], isTrue);
      expect(find.byType(ClientNavigation), findsNothing);
      await send('enter');
      expect(find.byType(ClientNavigation), findsOneWidget);
      expect(edge, findsNothing);
      await send('toggle');
      expect(button?['hidden'], isFalse);
      expect(edge, findsOneWidget);
      tester.view.physicalSize = const Size(380, 600);
      await tester.pumpAndSettle();
      expect(button, isNull);
      expect(find.byKey(const ValueKey('toggle-navigation')), findsNothing);
      await tester.pumpWidget(const SizedBox.shrink());
    },
    variant: TargetPlatformVariant.desktop(),
  );
  testWidgets('a failed native title bar leaves a working sidebar toggle', (
    tester,
  ) async {
    const channel = MethodChannel('app.ekdys/sidebar');
    final messenger = tester.binding.defaultBinaryMessenger;
    messenger.setMockMethodCallHandler(channel, (call) async {
      throw PlatformException(code: 'sidebar_unavailable');
    });
    addTearDown(() => messenger.setMockMethodCallHandler(channel, null));
    await tester.pumpWidget(EkdysClient(bridge: ClientBridge()));
    await tester.pumpAndSettle();
    final toggle = find.byKey(const ValueKey('toggle-navigation'));
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.byType(ClientNavigation), findsNothing);
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    expect(find.byType(ClientNavigation), findsOneWidget);
  });
  testWidgets(
    'sidebar resizes, hides and peeks without stopping the current plugin',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(1280, 800);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = ClientBridge()
        ..status = BridgeStatus.active
        ..plugin = 'dev.ekdys.widget'
        ..view = const PluginView(1, 'Current plugin', []);
      await tester.pumpWidget(
        EkdysClient(
          bridge: bridge,
          accountCapabilities: testAccountCapabilities,
        ),
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 208);
      expect(find.byKey(const ValueKey('account-entry')), findsOneWidget);
      void expectAlignedEntries({required bool compact}) {
        final entries = [
          for (final key in [
            'navigation-plugins',
            'navigation-settings',
            'account-entry',
          ])
            find.byKey(ValueKey(key)),
        ];
        final bounds = entries.map(tester.getRect).toList();
        final icons = [
          for (final entry in entries)
            tester.getCenter(
              find.descendant(of: entry, matching: find.byType(Icon)),
            ),
        ];
        for (var i = 0; i < bounds.length; i++) {
          expect(bounds[i].height, greaterThanOrEqualTo(48));
          expect(bounds[i].height, bounds.first.height);
          expect(icons[i].dx, closeTo(icons.first.dx, 0.01));
          expect(icons[i].dy, closeTo(bounds[i].center.dy, 0.01));
          if (!compact) {
            final title = find.descendant(
              of: entries[i],
              matching: find.byType(Text),
            );
            final firstTitle = find.descendant(
              of: entries.first,
              matching: find.byType(Text),
            );
            expect(
              tester.getTopLeft(title).dx,
              closeTo(tester.getTopLeft(firstTitle).dx, 0.01),
            );
          }
        }
        for (var i = 1; i < bounds.length; i++) {
          expect(
            bounds[i].top - bounds[i - 1].bottom,
            closeTo(bounds[1].top - bounds[0].bottom, 0.01),
          );
        }
      }

      expectAlignedEntries(compact: false);
      expect(find.text('Signed out'), findsNothing);
      final edge = find.byKey(const ValueKey('resize-navigation-edge'));
      final line = find.byKey(const ValueKey('navigation-edge-highlight'));
      final mouse = await tester.createGesture(kind: PointerDeviceKind.mouse);
      await mouse.addPointer(location: const Offset(340, 110));
      addTearDown(mouse.removePointer);
      await mouse.moveTo(tester.getTopRight(edge) + const Offset(-2, 80));
      await tester.pumpAndSettle();
      expect(line, findsOneWidget);
      expect(tester.getSize(line).width, 2);
      await tester.tapAt(tester.getCenter(edge), kind: PointerDeviceKind.mouse);
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 208);
      final toggle = find.byKey(const ValueKey('toggle-navigation'));
      expect(toggle, findsOneWidget);
      await tester.drag(
        edge,
        const Offset(-65, 0),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 143);
      expectAlignedEntries(compact: true);
      await tester.drag(
        edge,
        const Offset(46, 0),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 189);
      expectAlignedEntries(compact: false);
      final resize = await tester.startGesture(
        tester.getCenter(edge),
        kind: PointerDeviceKind.mouse,
      );
      await resize.moveBy(const Offset(-99, 0));
      await tester.pumpAndSettle();
      expect(tester.getTopRight(edge).dx, 90);
      await resize.moveBy(const Offset(-34, 0));
      await tester.pumpAndSettle();
      final atLimit = tester.getTopRight(edge).dx;
      expect(atLimit, 56);
      expectAlignedEntries(compact: true);
      final entry = tester.getRect(
        find.byKey(const ValueKey('navigation-plugins')),
      );
      expect(entry.width, 48);
      expect(tester.getTopLeft(edge).dx - entry.left, greaterThanOrEqualTo(44));
      await resize.moveBy(const Offset(-28, 0));
      await tester.pumpAndSettle();
      expect(tester.getTopRight(edge).dx, atLimit);
      await resize.moveBy(const Offset(-1, 0));

      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      expect(tester.getTopRight(edge).dx, inExclusiveRange(0, atLimit));
      expect(tester.getSize(find.byType(ClientNavigation)).width, atLimit);
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsNothing);
      await resize.moveBy(const Offset(12, 0));
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsNothing);
      await resize.moveBy(const Offset(1, 0));
      await tester.pump();
      await tester.pump(const Duration(milliseconds: 50));
      final opening = tester.getTopRight(edge).dx;
      await tester.pumpAndSettle();
      expect(opening, inExclusiveRange(0, tester.getTopRight(edge).dx));
      expect(find.byType(ClientNavigation), findsOneWidget);
      expect(tester.getTopRight(edge).dx, 56);
      await resize.moveBy(const Offset(-13, 0));
      await tester.pumpAndSettle();
      await resize.cancel();
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 189);
      final touch = await tester.startGesture(tester.getCenter(edge));
      await touch.moveBy(const Offset(-162, 0));
      await tester.pump();
      await touch.up();
      await tester.pumpAndSettle();
      expect(edge, findsNothing);
      expect(find.byType(ClientNavigation), findsNothing);
      final body = find.byKey(const ValueKey('page-title'));
      final beforePeek = tester.getRect(body);
      expect(
        beforePeek.top,
        greaterThanOrEqualTo(tester.getBottomLeft(toggle).dy),
      );
      await mouse.moveTo(const Offset(4, 100));
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsNothing);
      await mouse.moveTo(const Offset(3, 100));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 189);
      expect(tester.getRect(body), beforePeek);
      await mouse.moveTo(const Offset(500, 100));
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsNothing);
      await mouse.moveTo(tester.getCenter(toggle));
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsOneWidget);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      await mouse.moveTo(const Offset(500, 100));
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 189);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsNothing);
      tester.view.physicalSize = const Size(759, 520);
      await tester.pumpAndSettle();
      expect(toggle, findsNothing);
      expect(find.byKey(const ValueKey('bottom-navigation')), findsOneWidget);
      tester.view.physicalSize = const Size(1280, 800);
      await tester.pumpAndSettle();
      expect(find.byType(ClientNavigation), findsNothing);
      await tester.tap(toggle);
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 189);
      await tester.drag(
        edge,
        const Offset(-134, 0),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 56);
      expectAlignedEntries(compact: true);
      expect(find.byTooltip('Account'), findsOneWidget);
      expect(bridge.status, BridgeStatus.active);
      expect(find.text('Current plugin'), findsOneWidget);
      final account = tester.getRect(
        find.byKey(const ValueKey('account-entry')),
      );
      await tester.tapAt(Offset(account.left + 43, account.center.dy));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('account-settings')), findsNothing);
      expect(find.byKey(const ValueKey('account-plugins')), findsNothing);
      expect(bridge.status, BridgeStatus.active);
      await tester.tap(find.byKey(const ValueKey('account-signIn')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('account-profile-import')),
        findsOneWidget,
      );
      await tester.tap(find.text('Close'));
      await tester.pumpAndSettle();
      await tester.drag(
        edge,
        const Offset(450, 0),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      expect(tester.getSize(find.byType(ClientNavigation)).width, 320);
      expect(bridge.status, BridgeStatus.active);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'one workspace adapts to phone, landscape, large text and desktop',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final bridge = ClientBridge();
      bridge.status = BridgeStatus.active;
      bridge.plugin = 'dev.ekdys.widget';
      bridge.view = const PluginView(1, '<b>纯文本 / Plain text</b>', [
        PluginAction(
          'increment',
          'Increment with a long action title that must fit a narrow screen',
        ),
      ]);
      await tester.pumpWidget(EkdysClient(bridge: bridge));
      for (final size in [
        const Size(390, 844),
        const Size(844, 390),
        const Size(759, 520),
        const Size(760, 520),
        const Size(800, 520),
        const Size(1280, 800),
        const Size(1280, 220),
        const Size(700, 320),
        const Size(320, 568),
      ]) {
        tester.view.physicalSize = size;
        await tester.pumpAndSettle();
        expect(find.text('<b>纯文本 / Plain text</b>'), findsOneWidget);
        expect(
          find.byKey(const ValueKey('toggle-navigation')),
          size.width >= 760 ? findsOneWidget : findsNothing,
        );
        if (size.width < 760) {
          expect(find.byKey(const ValueKey('client-status-bar')), findsNothing);
          expect(
            find.byKey(const ValueKey('resize-navigation-edge')),
            findsNothing,
          );
          expect(
            tester
                .widget<ClientNavigation>(find.byType(ClientNavigation))
                .horizontal,
            isTrue,
          );
          expect(find.byKey(const ValueKey('navigation-0')), findsNothing);
          expect(find.byKey(const ValueKey('navigation-1')), findsNothing);
          expect(
            tester.widget<Scaffold>(find.byType(Scaffold)).bottomNavigationBar,
            isNotNull,
          );
          final account = tester.getRect(
            find.byKey(const ValueKey('account-entry')),
          );
          expect(account.center.dx, greaterThan(size.width * 0.75));
          expect(account.bottom, lessThanOrEqualTo(size.height));
          expect(account.top, greaterThan(size.height - 80));
          expect(find.text('Account'), findsOneWidget);
          expect(find.byTooltip('Account'), findsNothing);
          for (final key in [
            'navigation-plugins',
            'navigation-settings',
            'account-entry',
          ]) {
            final button = find.byKey(ValueKey(key));
            expect(tester.getSize(button).width, account.width);
            final icon = find.descendant(
              of: button,
              matching: find.byType(Icon),
            );
            final title = find.descendant(
              of: button,
              matching: find.byType(Text),
            );
            expect(
              tester.getTopLeft(title).dy,
              greaterThan(tester.getCenter(icon).dy),
            );
            expect(
              tester.getRect(title).bottom,
              lessThanOrEqualTo(tester.getRect(button).bottom),
            );
          }
        } else {
          expect(
            find.byKey(const ValueKey('client-status-bar')),
            findsOneWidget,
          );
          expect(find.text('Plugin running'), findsNothing);
          expect(
            tester.getSize(find.byType(ClientNavigation)).width,
            size.width < 1040 || size.height < 480 ? 56 : 208,
          );
          expect(find.byType(NavigationBar), findsNothing);
          final edge = tester.getRect(
            find.byKey(const ValueKey('resize-navigation-edge')),
          );
          expect(edge.top, greaterThanOrEqualTo(0));
          expect(edge.bottom, lessThanOrEqualTo(size.height));
        }
        await tester.tap(find.byKey(const ValueKey('account-entry')));
        await tester.pumpAndSettle();
        for (final key in ['account-signIn']) {
          final item = tester.getRect(find.byKey(ValueKey(key)));
          expect(item.left, greaterThanOrEqualTo(0));
          expect(item.top, greaterThanOrEqualTo(0));
          expect(item.right, lessThanOrEqualTo(size.width));
          expect(item.bottom, lessThanOrEqualTo(size.height));
        }
        await tester.tap(find.byKey(const ValueKey('account-entry')));
        await tester.pumpAndSettle();
        expect(tester.takeException(), isNull, reason: '$size');
      }
      tester.platformDispatcher.textScaleFactorTestValue = 2;
      addTearDown(tester.platformDispatcher.clearTextScaleFactorTestValue);
      await tester.pumpAndSettle();
      expect(tester.takeException(), isNull);
      await tester.tap(find.byKey(const ValueKey('navigation-settings')));
      await tester.pumpAndSettle();
      await tester.scrollUntilVisible(
        find.byKey(const ValueKey('language-select')),
        150,
        scrollable: find.descendant(
          of: find.byKey(const ValueKey('settings-scroll')),
          matching: find.byType(Scrollable),
        ),
      );
      await tester.tap(find.byKey(const ValueKey('language-select')));
      await tester.pumpAndSettle();
      await tester.tap(find.text('简体中文').last);
      await tester.pumpAndSettle();
      expect(find.text('外观'), findsOneWidget);
      expect(find.byTooltip('Language'), findsNothing);
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets(
    'plugin shortcuts scroll while account stays fixed and built-ins move once',
    (tester) async {
      mockKeyboardPresence(false);
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(390, 600);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      final actions = <String>[];
      final builtIns = [
        for (final id in ['plugins', 'settings', 'new-built-in'])
          NavigationItem(
            id: id,
            icon: Icons.tune_rounded,
            label: id == 'new-built-in'
                ? '这是一个很长的内置入口名称 A long built-in navigation title'
                : id,
            onPressed: () => actions.add(id),
          ),
      ];
      Future<void> show(
        List<NavigationItem> plugins, {
        bool horizontal = true,
      }) async {
        final navigation = ClientNavigation(
          horizontal: horizontal,
          strings: ClientStrings.resolve(const Locale('en')),
          builtInEntries: builtIns,
          pluginEntries: plugins,
          onAccountAction: () {},
        );
        await tester.pumpWidget(
          MaterialApp(
            home: Scaffold(
              body: horizontal ? null : Row(children: [navigation]),
              bottomNavigationBar: horizontal ? navigation : null,
            ),
          ),
        );
        await tester.pumpAndSettle();
      }

      await show(const []);
      expect(find.byKey(const ValueKey('navigation-separator')), findsNothing);
      expect(find.byKey(const ValueKey('navigation-settings')), findsOneWidget);
      final bar = tester.widget<DecoratedBox>(
        find.byKey(const ValueKey('bottom-navigation')),
      );
      expect(bar.position, DecorationPosition.foreground);
      expect(
        (bar.decoration as BoxDecoration).border!.top.width,
        greaterThan(0),
      );
      final shortcuts = [
        for (var i = 0; i < 12; i++)
          NavigationItem(
            id: 'tool-$i',
            label: 'Tool $i',
            icon: i.isEven ? null : Icons.extension_outlined,
            onPressed: () => actions.add('tool-$i'),
          ),
      ];
      await show(shortcuts.take(1).toList());
      expect(find.text('T'), findsOneWidget);
      expect(find.byKey(const ValueKey('navigation-separator')), findsNothing);
      expect(find.byKey(const ValueKey('navigation-settings')), findsOneWidget);
      expect(
        find.byKey(const ValueKey('navigation-new-built-in')),
        findsOneWidget,
      );
      tester.view.physicalSize = const Size(320, 600);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('navigation-settings')), findsOneWidget);
      expect(
        find.byKey(const ValueKey('navigation-new-built-in')),
        findsNothing,
      );
      await tester.tap(find.byKey(const ValueKey('account-entry')));
      await tester.pumpAndSettle();
      expect(
        find.byKey(const ValueKey('account-new-built-in')),
        findsOneWidget,
      );
      expect(find.byKey(const ValueKey('account-settings')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('account-entry')));
      await tester.pumpAndSettle();
      tester.view.physicalSize = const Size(390, 600);
      await show(shortcuts);
      expect(find.byKey(const ValueKey('navigation-settings')), findsNothing);
      expect(find.byKey(const ValueKey('navigation-tool-11')), findsNothing);
      final fixedAccount = tester.getRect(
        find.byKey(const ValueKey('account-entry')),
      );
      final scroll = find.byKey(const ValueKey('navigation-shortcuts'));
      await tester.drag(scroll, const Offset(-1000, 0));
      await tester.pumpAndSettle();
      expect(
        tester.getRect(find.byKey(const ValueKey('account-entry'))),
        fixedAccount,
      );
      await tester.tap(find.byKey(const ValueKey('navigation-tool-11')));
      await tester.pumpAndSettle();
      expect(actions, ['tool-11']);
      await tester.drag(
        scroll,
        const Offset(1000, 0),
        kind: PointerDeviceKind.mouse,
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('navigation-tool-0')));
      expect(actions, ['tool-11', 'tool-0']);
      expect(
        tester.getRect(find.byKey(const ValueKey('account-entry'))),
        fixedAccount,
      );
      await tester.tap(find.byKey(const ValueKey('account-entry')));
      await tester.pumpAndSettle();
      for (final item in builtIns) {
        final menuItem = find.byKey(ValueKey('account-${item.id}'));
        expect(menuItem, findsOneWidget);
        final bounds = tester.getRect(menuItem);
        expect(bounds.left, greaterThanOrEqualTo(0));
        expect(bounds.right, lessThanOrEqualTo(390));
      }
      await tester.tap(find.byKey(const ValueKey('account-new-built-in')));
      await tester.pumpAndSettle();
      expect(actions.last, 'new-built-in');
      await show(const []);
      expect(find.byKey(const ValueKey('navigation-settings')), findsOneWidget);
      expect(
        find.byKey(const ValueKey('navigation-new-built-in')),
        findsOneWidget,
      );
      await show(shortcuts.take(1).toList(), horizontal: false);
      expect(find.byKey(const ValueKey('navigation-settings')), findsOneWidget);
      tester.view.physicalSize = const Size(390, 220);
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('navigation-settings')), findsNothing);
      await tester.tap(find.byKey(const ValueKey('account-entry')));
      await tester.pumpAndSettle();
      expect(find.byKey(const ValueKey('account-settings')), findsOneWidget);
      await tester.tap(find.byKey(const ValueKey('account-entry')));
      await tester.pumpAndSettle();
      tester.view.physicalSize = const Size(390, 600);
      await show(shortcuts, horizontal: false);
      final pinnedAccount = tester.getRect(
        find.byKey(const ValueKey('account-entry')),
      );
      await tester.drag(
        find.byKey(const ValueKey('navigation-shortcuts')),
        const Offset(0, -1000),
      );
      await tester.pumpAndSettle();
      await tester.tap(find.byKey(const ValueKey('navigation-tool-11')));
      expect(actions.last, 'tool-11');
      expect(
        tester.getRect(find.byKey(const ValueKey('account-entry'))),
        pinnedAccount,
      );
      expect(tester.takeException(), isNull);
    },
  );

  testWidgets('avatar menu rows fill a readable panel in both layouts', (
    tester,
  ) async {
    tester.view.devicePixelRatio = 1;
    addTearDown(tester.view.resetDevicePixelRatio);
    addTearDown(tester.view.resetPhysicalSize);
    final strings = ClientStrings.resolve(const Locale('zh'));
    final account = find.byKey(const ValueKey('account-entry'));
    final signIn = find.byKey(const ValueKey('account-signIn'));
    for (final sidebar in [true, false]) {
      final viewport = sidebar ? const Size(800, 600) : const Size(280, 400);
      tester.view.physicalSize = viewport;
      var signedIn = false;
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: Align(
              alignment: sidebar ? Alignment.bottomLeft : Alignment.bottomRight,
              child: SizedBox(
                width: 56,
                child: AccountEntry(
                  key: ValueKey(sidebar),
                  strings: strings,
                  sidebar: sidebar,
                  compact: sidebar,
                  stacked: !sidebar,
                  onAccountAction: () => signedIn = true,
                  entries: sidebar
                      ? const []
                      : [
                          NavigationItem(
                            id: 'settings',
                            icon: Icons.settings_outlined,
                            label: '这是一个较长的内置菜单标题',
                            badge: const NavigationBadge(count: 1000),
                            onPressed: () {},
                          ),
                        ],
                ),
              ),
            ),
          ),
        ),
      );
      await tester.tap(account);
      await tester.pumpAndSettle();
      expect(
        find.descendant(of: signIn, matching: find.byIcon(Icons.login_rounded)),
        findsOneWidget,
      );
      final row = tester.getRect(signIn);
      expect(row.width, inInclusiveRange(160, 264));
      expect(row.width, greaterThan(row.height * 2));
      expect(row.left, greaterThanOrEqualTo(0));
      expect(row.right, lessThanOrEqualTo(viewport.width));
      expect(row.bottom, lessThanOrEqualTo(viewport.height));
      if (!sidebar) {
        expect(row.right, lessThanOrEqualTo(viewport.width - 8));
        final settings = find.byKey(const ValueKey('account-settings'));
        expect(
          find.descendant(
            of: settings,
            matching: find.byIcon(Icons.settings_outlined),
          ),
          findsOneWidget,
        );
        final overflow = tester.getRect(settings);
        expect(overflow.width, row.width);
        expect(overflow.left, row.left);
        expect(overflow.bottom, lessThan(tester.getTopLeft(account).dy));
      }
      await tester.tapAt(row.centerRight - const Offset(10, 0));
      await tester.pumpAndSettle();
      expect(signedIn, isTrue);
      expect(signIn, findsNothing);
      expect(tester.takeException(), isNull);
    }
  });

  test('invalid views never become executable controls', () {
    for (final view in [
      {
        'text': 'x',
        'actions': [
          {'id': 'open', 'label': 'Open'},
          {'id': 'open', 'label': 'Duplicate'},
        ],
      },
      {
        'text': 'x',
        'actions': [
          {'id': 'run()', 'label': 'Run'},
        ],
      },
      {'text': 'x', 'actions': [], 'html': '<script>'},
      {'text': '\u0000', 'actions': []},
      {
        'text': 'x',
        'actions': List.generate(11, (i) => {'id': 'a$i', 'label': 'A'}),
      },
    ]) {
      expect(
        () => PluginView.parse({'revision': 1, 'view': view}),
        throwsFormatException,
      );
    }
  });
}
