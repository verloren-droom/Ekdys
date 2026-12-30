import 'dart:async';
import 'dart:convert';
import 'dart:math';

import 'package:flutter/foundation.dart';
import 'package:flutter/painting.dart';

import '../account/account_capability.dart';
import '../attachment_metadata.dart';
import '../bounded_json.dart';
import '../local_media.dart';
import '../media_source.dart';
import '../plugin_package.dart';
import '../transfer_page.dart';
import 'account_connection.dart';
import 'cli_connection.dart';
import 'device_access.dart';
import 'device_request.dart';
import 'https_request.dart';
import 'plugin_attachments.dart';
import 'plugin_library.dart';
import 'plugin_metadata.dart';
import 'plugin_progress.dart';
import 'plugin_view.dart';

part 'plugin_media.dart';

enum BridgeStatus { disconnected, connecting, consent, active, revoked, failed }

enum PluginConnectionMode { foreground, background }

enum PluginConnectionIssue { denied, packageNotSelected, serviceUnavailable }

typedef PreviewAdministration = ({
  int id,
  String locale,
  Map<String, Object?> description,
});

typedef _AccountWorkspace = ({AccountConnection account, int session});

/// Presents one current widget; the shared connection owns the CLI process.
class ClientBridge extends ChangeNotifier {
  ClientBridge({CliConnection? connection, HttpsRequestSession? httpsSession})
    : _sharedLibrary = null,
      _httpsSession = httpsSession ?? HttpsRequestSession(),
      runtime = connection ?? CliConnection() {
    runtime.addListener(_runtimeChanged);
  }
  ClientBridge.forWindow(ClientBridge owner)
    : runtime = owner.runtime,
      _httpsSession = HttpsRequestSession(),
      _sharedLibrary = owner.library {
    _windowMode = true;
    account = owner.account;
    httpsCredential = owner.httpsCredential;
    confirmDevice = owner.confirmDevice;
    notificationLabels = owner.notificationLabels;
    runtime.addListener(_runtimeChanged);
  }
  final PluginLibrary? _sharedLibrary;
  final CliConnection runtime;
  final _devices = DeviceAccess();
  Future<void>? get selectingFile => _devices.selectingFile;
  final HttpsRequestSession _httpsSession;
  HttpsCredentialPrompt? httpsCredential;
  ExcerptDestination? get excerptRecipient => _httpsSession.excerptRecipient;
  Future<bool> Function(
    String plugin,
    String capability,
    String? text,
    Duration remaining,
  )?
  confirmDevice;
  List<String> Function()? notificationLabels;
  bool _hidden = false;
  int _foregroundGeneration = 0;
  set hidden(bool value) {
    if (_hidden == value) return;
    _hidden = value;
    if (_hidden) {
      ++_foregroundGeneration;
      _mediaSource?.discard();
      _transferControl?.cancel();
    }
  }

  int _deviceGeneration = 0;
  int _notificationGeneration = 0;

  int _httpsGeneration = 0;
  void cancelHttpsRequest() {
    ++_httpsGeneration;
    _httpsSession.cancel();
  }

  void cancelDevice({bool foregroundOnly = false}) {
    ++_deviceGeneration;
    if (!foregroundOnly) ++_notificationGeneration;
    cancelHttpsRequest();
    if (_devices.cancel(foregroundOnly: foregroundOnly) case final cleanup?) {
      final generation = _generation;
      unawaited(
        cleanup.then((finished) {
          if (!finished && !_disposed && _generation == generation) {
            error = 'device_cleanup_unconfirmed';
            _changed();
          }
        }),
      );
    }
  }

  late final library = _sharedLibrary ?? PluginLibrary(runtime);
  bool _separated = false;
  bool _windowMode = false;
  Timer? _expiry;
  int? _widgetId;
  String? _installedDigest;
  PluginStage? _startupStage;
  PluginStage? startupStageFor(InstalledPlugin plugin) =>
      _installedDigest == plugin.sha256 ? _startupStage : null;
  int? get pendingConsent => status == BridgeStatus.consent ? _widgetId : null;
  int _generation = 0;
  int get widgetGeneration => _generation;
  bool _busy = false;
  Completer<void>? _previewIdle;
  bool _attachmentBusy = false;
  bool _attachmentReadPaused = false;
  AttachmentTransferControl? _transferControl;
  final _attachmentCache = PluginAttachmentCache();
  bool _starting = false;
  bool _changingInstallation = false;
  bool _disposed = false;
  AccountConnection? account;
  _AccountWorkspace? _workspace;
  Future<Map<String, dynamic>>? _workspaceRequest;
  bool _workspaceActionPending = false;
  bool get attachmentInProgress => _attachmentBusy;
  bool get busy => _attachmentBlocksCommands || _commandBusy;
  bool get canReuse =>
      !_disposed &&
      !_changingInstallation &&
      !_starting &&
      !_busy &&
      plugin.isEmpty &&
      _widgetId == null &&
      _workspaceRequest == null &&
      !_httpsSession.active &&
      _devices.draining == null &&
      !_attachmentBusy &&
      view == null;
  bool get _attachmentBlocksCommands =>
      _attachmentBusy && !_attachmentReadPaused;
  bool get _commandBusy =>
      _starting || _busy || runtime.busy || _workspace?.account.busy == true;
  BridgeStatus status = BridgeStatus.disconnected;
  BlockMediaSource? _mediaSource;
  PluginView? _view;
  PluginView? get view => _view;
  set view(PluginView? value) {
    if (identical(value, _view)) return;
    unawaited(_mediaSource?.close());
    _mediaSource = null;
    _view = value;
  }

  PreviewAdministration? administration;
  PluginConnectionMode? pluginConnection;
  bool get pluginConnected => pluginConnection != null;
  int? get foregroundSession =>
      pluginConnection == PluginConnectionMode.foreground
      ? _workspace?.session
      : null;

  void foregroundReleased(int session) {
    if (foregroundSession != session) return;
    pluginConnection = null;
    pluginTraffic = null;
    _changed();
  }

  PluginConnectionIssue? pluginConnectionIssue;
  PluginTraffic? pluginTraffic;
  bool get usesAccount => _workspace != null;
  bool get canSync {
    final workspace = _workspace;
    return status == BridgeStatus.active &&
        view?.syncAction != null &&
        workspace != null &&
        workspace.account.session == workspace.session;
  }

  bool get canSyncInTray =>
      canSync &&
      pluginConnection == PluginConnectionMode.background &&
      _accountGrants.contains(backgroundRunPermission) &&
      _workspace!.account.capabilities.contains(AccountCapability.traySync);
  static final _avatarId = RegExp(r'^user:(?!0{32}$)[a-f0-9]{32}$');
  final _accountAvatars = <String, ({String encoded, MemoryImage image})>{};
  MemoryImage? accountAvatar(String? id) => _accountAvatars[id]?.image;
  Set<String> _accountGrants = const {};
  String plugin = '';
  List<PluginPermission> permissions = const [];
  int permissionLifetime = 0;
  bool canRememberConsent = false;
  ({Set<String> granted, bool remembered})? consentReview;
  String? error;

  void _changed() {
    if (_previewIdle != null &&
        (!busy || runtime.status != RuntimeStatus.ready)) {
      _previewIdle!.complete();
      _previewIdle = null;
    }
    if (!_disposed) notifyListeners();
  }

  void _clear() {
    _httpsSession.clear();
    cancelDevice();
    ++_generation;
    _expiry?.cancel();
    _expiry = null;
    _widgetId = null;
    _installedDigest = null;
    _startupStage = null;
    _separated = false;
    view = null;
    administration = null;
    for (final avatar in _accountAvatars.values) {
      unawaited(avatar.image.evict());
    }
    _accountAvatars.clear();
    pluginConnection = null;
    pluginConnectionIssue = null;
    pluginTraffic = null;
    _accountGrants = const {};
    plugin = '';
    permissions = const [];
    permissionLifetime = 0;
    canRememberConsent = false;
    consentReview = null;
    _workspace = null;
    _workspaceRequest = null;
    _workspaceActionPending = false;
    _busy = false;
    _transferControl?.cancel();
    _transferControl = null;
    _attachmentBusy = false;
    _attachmentReadPaused = false;
    _attachmentCache.clear();
  }

  void _runtimeChanged() {
    if (runtime.status != RuntimeStatus.ready) {
      final workspace = _workspace;
      _clear();
      status = runtime.status == RuntimeStatus.failed
          ? BridgeStatus.failed
          : BridgeStatus.disconnected;
      error = runtime.error;
      if (workspace != null) {
        unawaited(workspace.account.closeSession(workspace.session));
      }
    }
    _changed();
  }

  Future<void> start([String? executable]) async {
    if (_starting) return;
    _starting = true;
    try {
      await runtime.connect(executable ?? runtime.executable);
      await library.refresh();
    } finally {
      _starting = false;
      _changed();
    }
  }

  // Unassigned entries use the foreground bridge for presentation. Once its
  // widget is separated only the shared channels can block another plugin.
  bool busyFor(InstalledPlugin target) =>
      library.busy ||
      (_separated && plugin != target.name ? runtime.busy : busy) ||
      (account?.busy == true && _workspaceFor(target) != null);

  bool canManage(InstalledPlugin target) =>
      !_disposed && !busyFor(target) && library.items.contains(target);

  _AccountWorkspace? _workspaceFor(InstalledPlugin plugin) {
    final owner = account;
    return plugin.serverConnection && owner?.hasWorkspaceSession == true
        ? (account: owner!, session: owner.session!)
        : null;
  }

  bool isActive(InstalledPlugin target) =>
      status == BridgeStatus.active &&
      plugin == target.name &&
      (_installedDigest == null || _installedDigest == target.sha256) &&
      _workspace == _workspaceFor(target);

  Set<String>? currentAccountGrants(InstalledPlugin target) =>
      _workspace != null && isActive(target) ? _accountGrants : null;

  void accountChanged() {
    final workspace = _workspace;
    if (workspace != null && workspace.account.session != workspace.session) {
      final interrupted = _workspaceActionPending;
      _clear();
      status = interrupted ? BridgeStatus.failed : BridgeStatus.disconnected;
      error = interrupted ? 'account_workspace_unknown' : null;
      _changed();
    }
  }

  Future<void> enable(InstalledPlugin plugin, {bool review = false}) {
    final workspace = _workspaceFor(plugin);
    return _open(workspace == null ? 'plugin_enable' : 'open', {
      'sha256': plugin.sha256,
      if (review) 'review': true,
    }, workspace: workspace);
  }

  bool get needsSeparation => status == BridgeStatus.active && !_separated;

  Future<bool> separate() async {
    final widgetId = _widgetId;
    if (widgetId == null ||
        (status != BridgeStatus.active && pendingConsent == null)) {
      return false;
    }
    if (_separated) return true;
    if (busy) return false;
    final generation = _generation;
    final response = await _request('separate', {'widgetId': widgetId});
    if (generation != _generation) return false;
    if (!exactFields(response, {'sequence', 'status', 'widgetId'}) ||
        response['status'] != 'separated' ||
        response['widgetId'] != widgetId) {
      throw const FormatException('gui_response_invalid');
    }
    _windowMode = true;
    return _separated = true;
  }

  Future<Map<String, dynamic>> _request(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    PluginPayload? input,
    void Function(PluginProgress)? onProgress,
    bool automatic = false,
    bool Function()? currentAction,
  }) async {
    final workspace = _workspace;
    final generation = _generation;
    void beforeAction() {
      if (generation != _generation || currentAction?.call() == false) {
        throw const CliOperationError('gui_request_cancelled');
      }
      _workspaceActionPending = true;
    }

    // Dispatch can synchronously notify listeners that stop the workspace.
    // They must drain this reply before choosing which widget to close.
    final pending = Completer<Map<String, dynamic>>();
    _workspaceRequest = pending.future;
    try {
      pending.complete(
        Future.sync(
          () => workspace == null
              ? runtime.request(
                  operation,
                  fields,
                  body: body,
                  input: input,
                  onProgress: onProgress,
                )
              : workspace.account.workspace(
                  workspace.session,
                  {'operation': operation, ...fields},
                  automatic: automatic,
                  beforeSend: operation == 'action' ? beforeAction : null,
                ),
        ),
      );
      return _accepted(await pending.future);
    } finally {
      if (identical(_workspaceRequest, pending.future)) {
        _workspaceRequest = null;
      }
    }
  }

  static Map<String, dynamic> _accepted(Map<String, dynamic> response) {
    if (response['status'] == 'rejected' &&
        exactFields(response, {'sequence', 'status', 'code'})) {
      throw CliOperationError(cliErrorCode(response['code']));
    }
    return response;
  }

  Future<LocalMedia> inspectAttachment(
    MediaSource source,
    LocalMediaFormat format, {
    required bool upload,
    required bool Function() current,
  }) {
    final foreground = _foregroundGeneration;
    final generation = _generation;
    return runtime.inspectMedia(
      source,
      format,
      upload: upload,
      current: () =>
          !_disposed &&
          !_hidden &&
          foreground == _foregroundGeneration &&
          generation == _generation &&
          current(),
    );
  }

  void _fail(String code) {
    view = null;
    pluginConnection = null;
    pluginTraffic = null;
    status = BridgeStatus.failed;
    error = code;
    _changed();
  }

  void _watchExpiry(int seconds) {
    _expiry?.cancel();
    final generation = _generation;
    _expiry = Timer(Duration(seconds: seconds - 2), () async {
      if (generation != _generation) return;
      await stop();
      if (!_disposed &&
          _generation == generation + 1 &&
          status == BridgeStatus.disconnected) {
        _fail('gui_permission_expired');
      }
    });
  }

  Future<Map<String, Object?>> previewCommand(
    int id,
    Map<String, String> command,
  ) async {
    if (!runtime.preview || administration?.id != id || busy) {
      throw const CliOperationError('gui_widget_stale');
    }
    final readOnly = command['operation'] == 'describe';
    final response = await _request('preview_command', {
      'widgetId': id,
      'command': jsonEncode(command),
    });
    if (administration?.id != id) {
      throw const CliOperationError('gui_widget_stale');
    }
    return decodePluginCommand(response, readOnly: readOnly);
  }

  Future<void> preview(PluginFiles package, {required String locale}) =>
      _presentPreview(package, null, locale);

  Future<void> resetPreview({required String locale}) async {
    final id = _widgetId;
    if (id != null) await _presentPreview(null, id, locale);
  }

  Future<void> _presentPreview(
    PluginFiles? package,
    int? reset,
    String locale,
  ) async {
    if (!runtime.preview) return;
    while (busy && !_disposed && runtime.status == RuntimeStatus.ready) {
      await (_previewIdle ??= Completer<void>()).future;
    }
    if (_disposed || runtime.status != RuntimeStatus.ready) return;
    final generation = _generation;
    _busy = true;
    try {
      if (reset != null && reset != _widgetId) return;
      final response = await _request(
        package == null ? 'preview_reset' : 'preview',
        {
          if (package != null) ...{
            'manifestBytes': package.manifest.length,
            'sourceBytes': package.source.length,
            'resourceBytes': package.payload?.length ?? 0,
          } else
            'widgetId': reset,
          'locale': locale,
        },
        body: package?.buffers ?? const [],
        input: package?.payload,
      );
      if (_disposed || generation != _generation) return;
      final server = response['status'] == 'administration';
      final resumed = response['resumed'];
      final lifetime = response['lifetimeSeconds'];
      if (!exactFields(response, {
            'sequence',
            'status',
            'widgetId',
            'plugin',
            if (server) 'description' else ...['revision', 'view'],
            'lifetimeSeconds',
            'resumed',
          }) ||
          (!server && response['status'] != 'view') ||
          (server && response['description'] is! String) ||
          response['widgetId'] != response['sequence'] ||
          !isPluginName(response['plugin']) ||
          resumed is! bool ||
          (resumed && (reset != null || plugin != response['plugin'])) ||
          lifetime is! int ||
          lifetime < 3 ||
          lifetime > 1800) {
        throw const FormatException('gui_widget_invalid');
      }
      final id = response['widgetId'] as int;
      final next = server ? null : PluginView.parse(response);
      final settings = server
          ? (
              id: id,
              locale: locale,
              description: decodeBoundedObject(
                response['description'] as String,
                maxBytes: 3072,
                maxDepth: 12,
              ),
            )
          : null;
      if (!resumed) _clear();
      _widgetId = id;
      plugin = response['plugin'] as String;
      view = next;
      administration = settings;
      error = null;
      status = BridgeStatus.active;
      _watchExpiry(lifetime);
    } on CliOperationError catch (failure) {
      if (generation == _generation) error = failure.code;
    } on FormatException {
      await runtime.abort('gui_widget_invalid');
    } finally {
      if (generation == _generation) _busy = false;
      _changed();
    }
  }

  Future<void> open(String directory) =>
      _open('open', {'directory': directory});

  Future<void> openSelected(Uint8List manifest, Uint8List source) => _open(
    'open_selected',
    {'manifestBytes': manifest.length, 'sourceBytes': source.length},
    body: [manifest, source],
  );

  Future<void> _open(
    String operation,
    Map<String, dynamic> fields, {
    List<Uint8List> body = const [],
    _AccountWorkspace? workspace,
  }) async {
    if (busy || _disposed) return;
    if (runtime.status != RuntimeStatus.ready ||
        !runtime.capabilities.contains('widget.echo')) {
      _fail('gui_runtime_unavailable');
      return;
    }
    final previous = _workspace;
    final review = fields['review'] == true;
    final previousWidgetId = _widgetId;
    final replaceInPlace =
        previous == workspace &&
        (workspace == null
            ? !_separated && (!_windowMode || review)
            : review && _installedDigest == fields['sha256']);
    _clear();
    _workspace = workspace;
    // A same-package account review needs the live session grants. Until the
    // host accepts a replacement, a failed load can leave the old widget live.
    if (replaceInPlace) _widgetId = previousWidgetId;
    _installedDigest = fields['sha256'] as String?;
    final generation = _generation;
    _busy = true;
    status = BridgeStatus.connecting;
    if (_installedDigest != null) {
      _startupStage = workspace == null
          ? PluginStage.verifying
          : PluginStage.opening;
    }
    error = null;
    _changed();
    try {
      if (previousWidgetId != null && !replaceInPlace) {
        try {
          await _releaseWorkspace(previous, previousWidgetId);
        } catch (_) {
          // A failed close belongs to the previous widget, even if the next
          // workspace uses a different account or a local CLI.
          if (previous != null) {
            await previous.account.closeSession(previous.session);
          }
          throw const CliOperationError('gui_widget_close_failed');
        }
      }
      if (generation != _generation) return;
      final response = await _request(
        operation,
        fields,
        body: body,
        onProgress: operation == 'plugin_enable'
            ? (progress) {
                if (_generation != generation ||
                    _startupStage == progress.stage) {
                  return;
                }
                _startupStage = progress.stage;
                _changed();
              }
            : null,
      );
      if (generation != _generation) return;
      final confirmation = response['confirmationSeconds'];
      final lifetime = response['lifetimeSeconds'];
      final remembered = response['remembered'];
      final canRemember = response['canRemember'];
      final protected = runtime.capabilities.contains('plugin.approvals');
      final installed = operation == 'plugin_enable' || workspace != null;
      if (workspace != null && response['status'] == 'view') {
        _acceptPluginConnection(response);
      }
      if (installed && response['status'] == 'view') {
        if (!exactFields(response, {
              'sequence',
              'status',
              'widgetId',
              'plugin',
              'revision',
              'view',
              'lifetimeSeconds',
              if (remembered != null) 'remembered',
              if (workspace != null) 'granted',
            }) ||
            (remembered != null && (remembered != true || !protected)) ||
            response['widgetId'] is! int ||
            response['widgetId'] != response['sequence'] ||
            lifetime is! int ||
            lifetime < 3 ||
            lifetime > 1800) {
          throw const FormatException('gui_widget_invalid');
        }
        if (workspace != null) {
          final granted = response['granted'];
          if (remembered != true ||
              granted is! List ||
              granted.length > 64 ||
              !granted.every((capability) => capability is String)) {
            throw const FormatException('gui_consent_selection_invalid');
          }
          _accountGrants = Set.unmodifiable(granted.cast<String>());
        }
        _widgetId = response['widgetId'] as int;
        plugin = boundedText(response['plugin'], 128);
        view = PluginView.parse(response);
        permissionLifetime = lifetime;
        status = BridgeStatus.active;
        if (remembered != true) _watchExpiry(lifetime);
        return;
      }
      if (!exactFields(response, {
            'sequence',
            'status',
            'widgetId',
            'plugin',
            'permissions',
            'confirmationSeconds',
            'lifetimeSeconds',
            if (canRemember != null) 'canRemember',
            if (review) 'granted',
            if (review && remembered != null) 'remembered',
          }) ||
          (canRemember != null &&
              (canRemember != true || !protected || !installed)) ||
          response['status'] != 'consent' ||
          response['widgetId'] != response['sequence'] ||
          response['widgetId'] is! int ||
          confirmation is! int ||
          confirmation < 3 ||
          confirmation > 60 ||
          lifetime is! int ||
          lifetime < 3 ||
          lifetime > 3600) {
        throw const FormatException('gui_widget_invalid');
      }
      final declared = parsePluginPermissions(response['permissions']);
      if (review) {
        final granted = response['granted'];
        final allowed = declared
            .map((permission) => permission.capability)
            .toSet();
        if (granted is! List ||
            granted.length > allowed.length ||
            !granted.every(allowed.contains) ||
            granted.toSet().length != granted.length ||
            (remembered != null &&
                (remembered != true ||
                    canRemember != true ||
                    granted.isEmpty)) ||
            (granted.isNotEmpty &&
                !declared
                    .where((permission) => permission.required)
                    .every(
                      (permission) => granted.contains(permission.capability),
                    ))) {
          throw const FormatException('gui_consent_selection_invalid');
        }
        consentReview = (
          granted: Set.unmodifiable(granted.cast<String>()),
          remembered: remembered == true,
        );
      }
      _widgetId = response['widgetId'] as int;
      plugin = boundedText(response['plugin'], 128);
      permissions = declared;
      permissionLifetime = lifetime;
      canRememberConsent = canRemember == true;
      status = BridgeStatus.consent;
      _watchExpiry(confirmation);
    } on CliOperationError catch (error) {
      if (generation != _generation) return;
      if (_widgetId != null) {
        await stop();
        if (_generation != generation + 1 ||
            status != BridgeStatus.disconnected) {
          return;
        }
      } else if (workspace != null) {
        _clear();
      }
      _fail(error.code);
    } catch (_) {
      if (generation == _generation) {
        await _invalidResponse(workspace, 'gui_response_invalid');
      }
    } finally {
      if (generation == _generation) {
        _busy = false;
        _startupStage = null;
      }
      _changed();
    }
  }

  Future<bool> consent(
    int widgetId,
    List<String>? selected, {
    bool remember = false,
  }) async {
    if (busy || widgetId != pendingConsent) return false;
    if (remember &&
        (!canRememberConsent || selected == null || selected.isEmpty)) {
      return false;
    }
    final selection = selected == null
        ? null
        : List<String>.unmodifiable(selected);
    if (selection != null && !remember) {
      _watchExpiry(permissionLifetime);
    } else {
      _expiry?.cancel();
    }
    final generation = _generation;
    if (selected != null && _installedDigest != null) {
      _startupStage = PluginStage.starting;
    }
    try {
      await _perform('consent', {
        'selected': selection,
        if (remember) 'remember': true,
      });
    } finally {
      if (generation == _generation) {
        _startupStage = null;
        _changed();
      }
    }
    final accepted =
        generation == _generation &&
        selection != null &&
        _widgetId == widgetId &&
        status == BridgeStatus.active;
    if (accepted && _workspace != null) {
      _accountGrants = Set.unmodifiable(selection);
      _changed();
    }
    return accepted;
  }

  Future<bool> updateInstalled(
    InstalledPlugin installed,
    PluginUpdate candidate,
  ) async {
    if (_changingInstallation || !canManage(installed)) return false;
    _changingInstallation = true;
    try {
      final active = isActive(installed);
      final session = account?.session;
      final wasCurrent = plugin == installed.name;
      final expectedGeneration = _generation + (wasCurrent ? 1 : 0);
      if (wasCurrent) await stop();
      if (_disposed ||
          _generation != expectedGeneration ||
          !canManage(installed)) {
        return false;
      }
      await library.update(installed, candidate);
      if (_disposed || library.error != null) return false;
      final replacement = library.items
          .where(
            (item) =>
                item.name == installed.name && item.sha256 == candidate.sha256,
          )
          .singleOrNull;
      if (replacement == null) return false;
      if (active &&
          _generation == expectedGeneration &&
          account?.session == session &&
          canManage(replacement)) {
        await enable(replacement, review: true);
      }
      return true;
    } finally {
      _changingInstallation = false;
      if (canReuse) _changed();
    }
  }

  Future<String?> revokeInstalled(InstalledPlugin target) async {
    if (_changingInstallation || !canManage(target)) {
      return 'plugin_library_busy';
    }
    _changingInstallation = true;
    try {
      final workspace = _workspaceFor(target);
      final wasCurrent = plugin == target.name;
      final expectedGeneration = _generation + (wasCurrent ? 1 : 0);
      if (wasCurrent) {
        if (_workspace != workspace) return 'gui_widget_stale';
        await stop();
        if (runtime.status == RuntimeStatus.failed) return runtime.error;
      }
      if (_disposed) return null;
      if (_workspaceFor(target) != workspace) return 'gui_widget_stale';
      if (_generation != expectedGeneration || !canManage(target)) {
        return 'plugin_library_busy';
      }
      final failure = await _revokeDecision(target, workspace);
      if (failure == null &&
          wasCurrent &&
          !_disposed &&
          _generation == expectedGeneration) {
        status = BridgeStatus.revoked;
        _changed();
      }
      return failure;
    } finally {
      _changingInstallation = false;
      if (canReuse) _changed();
    }
  }

  Future<String?> _revokeDecision(
    InstalledPlugin target,
    _AccountWorkspace? workspace,
  ) async {
    if (workspace == null) {
      await library.revoke(target);
      return library.error;
    }
    try {
      final reply = await workspace.account.workspace(workspace.session, {
        'operation': 'revoke_permissions',
        'sha256': target.sha256,
      });
      if (reply['status'] == 'rejected') {
        throw CliOperationError(cliErrorCode(reply['code']));
      }
      if (reply['status'] != 'permissions_revoked' ||
          !exactFields(reply, {'sequence', 'status'})) {
        return 'gui_permission_state_unavailable';
      }
      return null;
    } on CliOperationError catch (failure) {
      return failure.code;
    } catch (_) {
      return 'gui_permission_state_unavailable';
    }
  }

  Future<void> syncWorkspace({
    required bool background,
    required bool Function() currentRound,
  }) async {
    final generation = _generation;
    bool current() =>
        generation == _generation &&
        currentRound() &&
        (background ? canSyncInTray : !_hidden && canSync);
    if (!current() || busy) return;
    final observed = view!;
    final accepted = await _perform('action', {
      'revision': observed.revision,
      'action': observed.syncAction!,
      if (background) 'background': true,
    }, syncRound: current);
    if (!accepted ||
        !current() ||
        !_accountGrants.contains(notificationOperation)) {
      return;
    }
    final next = view!;
    if (next.notificationAction == null) return;
    await _perform(
      'action',
      {
        'revision': next.revision,
        'action': next.notificationAction!,
        if (background) 'background': true,
      },
      device: notificationOperation,
      syncRound: current,
    );
  }

  Future<void> dispatch(PluginAction action, {PluginView? observedView}) async {
    final current = view;
    if (status != BridgeStatus.active ||
        current == null ||
        action.id == current.notificationAction ||
        (observedView != null && !identical(observedView, current)) ||
        !current.actions.any((value) => value.id == action.id)) {
      return;
    }
    final control = current.actions.firstWhere((item) => item.id == action.id);
    await _perform('action', {
      'revision': current.revision,
      'action': action.id,
    }, device: control.https == null ? control.device : httpsRequestOperation);
  }

  Future<bool> submit(
    PluginView observedView,
    String value, {
    PluginQuoteSelection? quote,
    LocalExcerpt? excerpt,
  }) async {
    final input = observedView.input;
    if (status != BridgeStatus.active ||
        !identical(view, observedView) ||
        observedView.dialog?.blocked == true ||
        input == null ||
        (quote != null &&
            !observedView.items.any(
              (item) =>
                  item.id == quote.id &&
                  item.canQuote &&
                  (quote.range == null || item.attachmentBytes == null),
            )) ||
        (excerpt != null &&
            (input.https == null ||
                !identical(excerpt.recipient, excerptRecipient) ||
                !excerpt.valid)) ||
        !input.accepts(value)) {
      return false;
    }
    return _perform(
      'action',
      {
        'revision': observedView.revision,
        'action': input.id,
        'value': value,
        if (quote != null) 'quote': quote.toJson(),
      },
      device: input.https == null ? null : httpsRequestOperation,
      excerpt: excerpt,
    );
  }

  Future<bool> select(PluginView observedView, String value) async {
    final navigation = observedView.navigation;
    if (status != BridgeStatus.active ||
        !identical(view, observedView) ||
        navigation == null ||
        !navigation.items.any((entry) => entry.id == value)) {
      return false;
    }
    return _perform('action', {
      'revision': observedView.revision,
      'action': navigation.id,
      'value': value,
    });
  }

  Future<bool> actOnItem(
    PluginView observedView,
    PluginListItem item, {
    bool followQuote = false,
  }) async {
    final action = followQuote ? item.quoteAction : item.menuAction?.id;
    if (status != BridgeStatus.active ||
        !identical(view, observedView) ||
        action == null ||
        !observedView.items.contains(item)) {
      return false;
    }
    return _perform('action', {
      'revision': observedView.revision,
      'action': action,
      'value': item.id,
    });
  }

  Future<bool> actOnNavigationEntry(
    PluginView observedView,
    String action,
    String id,
  ) async {
    if (status != BridgeStatus.active ||
        !identical(view, observedView) ||
        observedView.navigation?.entryActions.any(
              (entry) => entry.id == action && entry.items.contains(id),
            ) !=
            true) {
      return false;
    }
    return _perform('action', {
      'revision': observedView.revision,
      'action': action,
      'value': id,
    });
  }

  Future<void> revoke(PluginView observedView) async {
    if (status != BridgeStatus.active || !identical(view, observedView)) return;
    if (_workspace != null) {
      await stop();
      status = BridgeStatus.revoked;
      _changed();
      return;
    }
    if (busy) {
      await close();
      if (runtime.status != RuntimeStatus.failed) {
        status = BridgeStatus.revoked;
        _changed();
      }
      return;
    }
    view = null;
    _changed();
    await _perform('revoke', const {});
  }

  Future<bool> changeSetting(
    PluginView observedView,
    PluginSetting setting,
    bool enabled,
  ) async {
    if (status != BridgeStatus.active ||
        !identical(view, observedView) ||
        !observedView.settings.contains(setting)) {
      return false;
    }
    return _perform('action', {
      'revision': observedView.revision,
      'action': setting.id,
      'value': enabled.toString(),
    });
  }

  Future<bool> sendAttachments(
    PluginView observed,
    List<({AttachmentContent content, String? name})> files, {
    required bool Function() current,
    void Function(AttachmentSendProgress)? onProgress,
    AttachmentTransferControl? control,
  }) async {
    final attachments = observed.attachments;
    if (attachments == null ||
        files.isEmpty ||
        files.length > attachments.maxCount ||
        files.any(
          (file) =>
              !validAttachmentLength(file.content.size) ||
              (attachments.maxBytes != null &&
                  file.content.size > attachments.maxBytes!),
        )) {
      return false;
    }
    final random = Random.secure();
    final token = List.generate(
      16,
      (_) => random.nextInt(256).toRadixString(16).padLeft(2, '0'),
    ).join();
    return await _withAttachmentTransfer(observed, control, () async {
          final owner = widgetGeneration;
          final foreground = _foregroundGeneration;
          final elapsed = Stopwatch()..start();
          final total = files.fold<int>(
            0,
            (sum, file) => sum + file.content.size,
          );
          var acknowledged = 0;
          var lastUpdate = Duration.zero;
          void report(int index, {bool publishing = false}) {
            lastUpdate = elapsed.elapsed;
            control?.report(acknowledged, publishing: publishing);
            onProgress?.call((
              file: index + 1,
              count: files.length,
              acknowledged: acknowledged,
              total: total,
              publishing: publishing,
            ));
          }

          report(0);
          bool canContinue() =>
              current() &&
              widgetGeneration == owner &&
              foreground == _foregroundGeneration &&
              control?.cancelled != true;
          Future<bool> ready() async =>
              canContinue() &&
              (control == null || await control.ready(canContinue));
          Future<bool> send(
            List<Object> command, {
            bool staging = false,
          }) async {
            final cleanup = command.first == 'cancel';
            if (!cleanup && !canContinue()) return false;
            return _attachmentAction(
              attachments.send,
              jsonEncode(command),
              staging: staging,
              cleanup: cleanup,
            );
          }

          if (!await ready() || !await send(['start', token, files.length])) {
            return false;
          }
          var sent = false;
          try {
            final paged = files.any(
              (file) => file.content.size > smallPluginAttachmentBytes,
            );
            final metadata = [
              for (final file in files)
                {
                  'bytes': file.content.size,
                  'sha256': file.content.digest,
                  'name': ?file.name,
                },
            ];
            final page =
                paged && attachments.pageTransfer && _workspace != null;
            if (paged) {
              if (!await ready() ||
                  !await send([
                    page ? 'prepare-pages' : 'prepare',
                    token,
                    metadata,
                  ])) {
                return false;
              }
            }
            var renewed = elapsed.elapsed;
            for (final (index, file) in files.indexed) {
              final chunkBytes = page
                  ? attachmentPartBytes * attachmentPageParts
                  : attachmentPartBytes;
              if (index > 0) report(index);
              final digest = metadata[index]['sha256']!;
              var offset = 0;
              await for (final bytes in file.content.blocks()) {
                for (var start = 0; start < bytes.length; start += chunkBytes) {
                  if (!await ready()) return false;
                  final end = min(start + chunkBytes, bytes.length);
                  final part = offset ~/ attachmentPartBytes;
                  final data = base64Encode(
                    Uint8List.sublistView(bytes, start, end),
                  );
                  final command = paged
                      ? [
                          page ? 'write-page' : 'write-part',
                          token,
                          index,
                          part,
                          data,
                          if (part == 0 && index > 0)
                            (files[index - 1].content.size - 1) ~/
                                attachmentPartBytes,
                        ]
                      : [
                          'append',
                          token,
                          index,
                          part,
                          file.content.size,
                          data,
                          digest,
                          ?file.name,
                        ];
                  if (!await send(command, staging: true) || !canContinue()) {
                    return false;
                  }
                  offset += end - start;
                  acknowledged += end - start;
                  if (paged &&
                      elapsed.elapsed - renewed >= const Duration(minutes: 1)) {
                    final confirmed = (offset - 1) ~/ attachmentPartBytes;
                    if (!await send([
                      'renew',
                      token,
                      index,
                      confirmed,
                    ], staging: true)) {
                      return false;
                    }
                    renewed = elapsed.elapsed;
                  }
                  if (control?.progress.paused == true ||
                      elapsed.elapsed - lastUpdate >=
                          const Duration(milliseconds: 125)) {
                    report(index);
                  }
                }
              }
            }
            if (!await ready()) return false;
            report(files.length - 1, publishing: true);
            sent = await send(['send', token]);
            final navigation = view?.navigation;
            if (sent && canContinue() && navigation?.selected != null) {
              final oldIds = observed.items.map((item) => item.id).toSet();
              final fresh = view!.items
                  .where(
                    (item) =>
                        item.side == PluginMessageSide.outgoing &&
                        !oldIds.contains(item.id),
                  )
                  .toList();
              for (final (index, file) in files.indexed) {
                final digest = metadata[index]['sha256']! as String;
                final found = fresh.indexWhere(
                  (item) =>
                      item.attachmentBytes == file.content.size &&
                      item.attachmentName == file.name &&
                      item.attachmentSha256 == digest,
                );
                if (found >= 0) {
                  final item = fresh.removeAt(found);
                  _attachmentCache.store((
                    navigation: navigation!.id,
                    conversation: navigation.selected!,
                    message: item.id,
                    digest: digest,
                  ), file.content);
                }
              }
            }
            return sent;
          } finally {
            if (!sent &&
                widgetGeneration == owner &&
                status == BridgeStatus.active) {
              final failure = error;
              await send(['cancel', token]);
              if (widgetGeneration == owner) error = failure;
            }
          }
        }) ??
        false;
  }

  PluginAttachmentKey? _attachmentKey(
    PluginView observed,
    PluginListItem item,
  ) {
    final navigation = observed.navigation;
    final conversation = navigation?.selected;
    final length = item.attachmentBytes;
    final digest = item.attachmentSha256;
    if (!identical(view, observed) ||
        status != BridgeStatus.active ||
        observed.attachments == null ||
        navigation == null ||
        conversation == null ||
        length == null ||
        !validAttachmentLength(length) ||
        digest == null ||
        !observed.items.contains(item)) {
      return null;
    }
    return (
      navigation: navigation.id,
      conversation: conversation,
      message: item.id,
      digest: digest,
    );
  }

  bool hasCachedAttachment(PluginView observed, PluginListItem item) {
    final key = _attachmentKey(observed, item);
    return key != null && _attachmentCache.contains(key);
  }

  /// A successful read returns an independently owned handle, including when
  /// a displayed snapshot is reauthorized by the first fragment.
  Future<AttachmentContent?> readAttachment(
    PluginView observed,
    PluginListItem item, {
    required bool Function() current,
    AttachmentTransferControl? control,
    bool cacheOnly = false,
    AttachmentContent? preview,
  }) async {
    final key = _attachmentKey(observed, item);
    if (key == null) return null;
    final cached = preview != null || _attachmentCache.contains(key);
    if (cacheOnly && !cached) return null;
    final attachments = observed.attachments!;
    final length = item.attachmentBytes!;
    final page =
        !cached && attachments.pageTransfer && length > attachmentPartBytes;
    final chunkBytes = attachmentPartBytes * (page ? attachmentPageParts : 1);
    return await _withAttachmentTransfer(observed, control, () async {
      final owner = widgetGeneration;
      final foreground = _foregroundGeneration;
      final elapsed = Stopwatch()..start();
      var lastUpdate = Duration.zero;
      bool canContinue() =>
          current() &&
          widgetGeneration == owner &&
          foreground == _foregroundGeneration &&
          control?.cancelled != true;
      Future<Uint8List?> receive(int offset) async {
        if (control != null && control.progress.paused) {
          await _waitForAttachmentRead(control, canContinue);
          // Text actions may have selected a different conversation or file.
          final resumed = view;
          if (resumed == null ||
              resumed.navigation?.id != key.navigation ||
              resumed.navigation?.selected != key.conversation ||
              resumed.attachments?.read != attachments.read ||
              (page && resumed.attachments?.pageTransfer != true) ||
              !resumed.items.any(
                (entry) =>
                    entry.id == key.message &&
                    entry.attachmentSha256 == key.digest &&
                    entry.attachmentBytes == length,
              )) {
            return null;
          }
        }
        if (!canContinue()) return null;
        Uint8List? part;
        final received = await _attachmentAction(
          attachments.read,
          '${item.id}:${offset ~/ attachmentPartBytes}${page ? ':page' : ''}',
          onAttachmentPart: (value) => part = value,
        );
        final decoded = part;
        if (!received ||
            !canContinue() ||
            decoded == null ||
            decoded.length != min(chunkBytes, length - offset)) {
          decoded?.fillRange(0, decoded.length, 0);
          return null;
        }
        return decoded;
      }

      if (cached) {
        final first = await receive(0);
        if (first == null) {
          if (widgetGeneration == owner) _attachmentCache.discard(key);
          return null;
        }
        try {
          return await _attachmentCache.reuse(
            key,
            first,
            length,
            current: canContinue,
            preview: preview,
          );
        } finally {
          first.fillRange(0, first.length, 0);
        }
      }

      Stream<Uint8List> parts() async* {
        var offset = 0;
        while (offset < length) {
          final part = await receive(offset);
          if (part == null) return;
          try {
            yield part;
            offset += part.length;
            if (control != null &&
                canContinue() &&
                (control.progress.paused ||
                    offset == length ||
                    elapsed.elapsed - lastUpdate >=
                        const Duration(milliseconds: 125))) {
              control.report(offset);
              lastUpdate = elapsed.elapsed;
            }
          } finally {
            part.fillRange(0, part.length, 0);
          }
        }
      }

      try {
        final content = await AttachmentContent.capture(
          parts(),
          length: length,
          current: canContinue,
        );
        if (!canContinue() || content.digest != key.digest) {
          await content.close();
          return null;
        }
        _attachmentCache.store(key, content);
        return content;
      } on FormatException {
        return null;
      }
    });
  }

  Future<void> _waitForAttachmentRead(
    AttachmentTransferControl control,
    bool Function() current,
  ) async {
    final owner = widgetGeneration;
    _attachmentReadPaused = true;
    _changed();
    try {
      bool waiting() => current() && (control.progress.paused || _commandBusy);
      while (waiting()) {
        final idle = Completer<void>();
        void observe() {
          if (!idle.isCompleted && !waiting()) idle.complete();
        }

        addListener(observe);
        control.addListener(observe);
        try {
          await idle.future;
        } finally {
          control.removeListener(observe);
          removeListener(observe);
        }
      }
    } finally {
      if (widgetGeneration == owner) {
        _attachmentReadPaused = false;
        _changed();
      }
    }
  }

  Future<T?> _withAttachmentTransfer<T>(
    PluginView observed,
    AttachmentTransferControl? control,
    Future<T?> Function() transfer,
  ) async {
    if (_hidden ||
        _attachmentBusy ||
        _commandBusy ||
        status != BridgeStatus.active ||
        !identical(view, observed)) {
      return null;
    }
    final owner = widgetGeneration;
    _transferControl = control;
    _attachmentBusy = true;
    _changed();
    try {
      return await transfer();
    } finally {
      if (widgetGeneration == owner) {
        _transferControl = null;
        _attachmentBusy = false;
        _changed();
      }
    }
  }

  Future<bool> _attachmentAction(
    String action,
    String value, {
    bool staging = false,
    bool cleanup = false,
    void Function(Uint8List)? onAttachmentPart,
  }) {
    final observed = view;
    if (observed == null) return Future.value(false);
    return _perform(
      'action',
      {'revision': observed.revision, 'action': action, 'value': value},
      attachmentTransfer: true,
      cleanup: cleanup,
      staging: staging,
      onAttachmentPart: onAttachmentPart,
    );
  }

  Future<bool> _perform(
    String operation,
    Map<String, dynamic> fields, {
    String? device,
    LocalExcerpt? excerpt,
    bool Function()? syncRound,
    bool attachmentTransfer = false,
    bool cleanup = false,
    bool staging = false,
    void Function(Uint8List)? onAttachmentPart,
  }) async {
    final widgetId = _widgetId;
    if ((_hidden && operation == 'action' && syncRound == null && !cleanup) ||
        _commandBusy ||
        (_attachmentBlocksCommands && !attachmentTransfer) ||
        widgetId == null ||
        _disposed) {
      return false;
    }
    // Only the head of the workspace round waits for other account reads.
    // Do not hold the bridge busy while a user action can still take priority.
    while (syncRound != null) {
      final pending = _workspace?.account.pendingAutomation;
      if (pending == null) break;
      await pending;
      if (!syncRound() || busy || view?.revision != fields['revision']) {
        return false;
      }
    }
    _busy = true;
    error = null;
    final generation = _generation;
    final workspace = _workspace;
    final foreground = _foregroundGeneration;
    if (!attachmentTransfer && syncRound == null) _changed();
    try {
      if (generation != _generation) return false;
      final arguments = {'widgetId': widgetId, ...fields};
      final observedDevice = _deviceEpoch(device, syncRound != null);
      final elapsed = device == null ? null : (Stopwatch()..start());
      var response = await _request(
        operation,
        arguments,
        automatic: syncRound != null,
        currentAction: cleanup
            ? null
            : syncRound ??
                  () => !_hidden && foreground == _foregroundGeneration,
      );
      if (generation != _generation) return false;
      var inputAccepted = true;
      if (response['status'] == 'device_request') {
        if (device == null) {
          throw const FormatException('device_request_invalid');
        }
        final completed = await _deviceAction(
          arguments,
          response,
          device,
          elapsed!,
          generation,
          observedDevice,
          syncRound: syncRound,
          excerpt: excerpt,
          onInputResult: (accepted) => inputAccepted = accepted,
        );
        if (completed == null || generation != _generation) return false;
        response = completed;
      }
      if (response['widgetId'] != widgetId) {
        throw const FormatException('gui_widget_stale');
      }
      if (workspace != null) {
        _acceptPluginConnection(response);
      }
      switch (response['status']) {
        case 'view':
          if (!exactFields(response, {
            'sequence',
            'status',
            'widgetId',
            'revision',
            'view',
          })) {
            throw const FormatException('gui_response_invalid');
          }
          view = PluginView.parse(response);
          status = BridgeStatus.active;
          return inputAccepted;
        case 'attachment_staged' when staging:
          if (!exactFields(response, {
                'sequence',
                'status',
                'widgetId',
                'revision',
              }) ||
              response['revision'] != fields['revision'] ||
              response['revision'] != view?.revision) {
            throw const FormatException('gui_response_stale');
          }
          return true;
        case 'attachment_part' when onAttachmentPart != null:
          if (!exactFields(response, {
                'sequence',
                'status',
                'widgetId',
                'revision',
                'value',
              }) ||
              response['revision'] != fields['revision'] ||
              response['revision'] != view?.revision) {
            throw const FormatException('gui_response_stale');
          }
          onAttachmentPart(decodeTransferPage(response['value']));
          return true;
        case 'action_rejected' when operation == 'action':
          if (!exactFields(response, {
                'sequence',
                'status',
                'widgetId',
                'revision',
                'code',
              }) ||
              status != BridgeStatus.active ||
              response['revision'] is! int ||
              response['revision'] != fields['revision'] ||
              response['revision'] != view?.revision) {
            throw const FormatException('gui_response_stale');
          }
          final code = cliErrorCode(response['code']);
          if (syncRound == null || code != 'device_permission_denied') {
            error = code;
          }
          return false;
        case 'declined' when operation == 'consent':
        case 'revoked' when operation == 'revoke':
          if (!exactFields(response, {'sequence', 'status', 'widgetId'})) {
            throw const FormatException('gui_response_invalid');
          }
          _clear();
          status = operation == 'revoke'
              ? BridgeStatus.revoked
              : BridgeStatus.disconnected;
        default:
          throw const FormatException('gui_response_invalid');
      }
    } on CliOperationError catch (error) {
      if (generation == _generation) {
        if (error.code == 'gui_request_cancelled' && !_workspaceActionPending) {
          return false;
        }
        if (operation == 'consent' &&
            (error.code == 'gui_required_permission_missing' ||
                error.code == 'package_resource_mismatch' ||
                error.code.startsWith('gui_permission_state_'))) {
          // The CLI discarded the candidate before mounting it. Keep the
          // account and library available for another explicit attempt.
          _clear();
          _fail(error.code);
        } else if (runtime.preview && operation == 'action') {
          this.error = error.code;
        } else if (workspace != null ||
            error.code == 'package_resource_mismatch') {
          await stop();
          if (_generation == generation + 1) _fail(error.code);
        } else {
          await runtime.abort(error.code);
        }
      }
    } catch (_) {
      if (generation == _generation) {
        await _invalidResponse(
          workspace,
          _workspaceActionPending
              ? 'account_workspace_unknown'
              : 'gui_response_invalid',
        );
      }
    } finally {
      if (generation == _generation) {
        _busy = false;
        _workspaceActionPending = false;
      }
      if (!attachmentTransfer || status != BridgeStatus.active) _changed();
    }
    return false;
  }

  int _deviceEpoch(String? capability, bool passive) => passive
      ? _notificationGeneration
      : capability == httpsRequestOperation
      ? _httpsGeneration
      : _deviceGeneration;

  Future<Map<String, dynamic>?> _deviceAction(
    Map<String, dynamic> arguments,
    Map<String, dynamic> response,
    String capability,
    Stopwatch elapsed,
    int generation,
    int foreground, {
    required bool Function()? syncRound,
    LocalExcerpt? excerpt,
    required void Function(bool) onInputResult,
  }) async {
    final passive = syncRound != null;
    final https = capability == httpsRequestOperation;
    final control = arguments['action'];
    final argument = view?.input?.id == control
        ? view?.input?.https
        : view?.actions.where((a) => a.id == control).firstOrNull?.https;
    final text = https
        ? argument
        : capability == 'client.clipboard.write'
        ? view?.text
        : null;
    final request = DeviceRequest.read(
      arguments,
      response,
      capability,
      text,
      elapsed,
    );
    final confirm = confirmDevice;
    bool current() =>
        generation == _generation &&
        (syncRound == null || syncRound()) &&
        foreground == _deviceEpoch(capability, passive);
    Future<Map<String, dynamic>> send(Map<String, dynamic> result) async {
      final reply = await _request(
        'action',
        request.reply(result),
        automatic: passive,
      );
      if (https &&
          arguments.containsKey('value') &&
          reply['status'] == 'view') {
        onInputResult(result['status'] == 'ok');
      }
      if (!passive && generation == _generation && reply['status'] == 'view') {
        error = https
            ? null
            : switch (result['status']) {
                'denied' => 'device_os_denied',
                'failed' || 'unavailable' => 'device_unavailable',
                'timeout' => 'device_request_expired',
                'unknown' =>
                  capability == notificationOperation
                      ? 'device_notification_unknown'
                      : 'device_write_unknown',
                'cancelled' when error == 'device_cleanup_unconfirmed' => error,
                _ => null,
              };
      }
      return reply;
    }

    Future<Map<String, dynamic>> native(
      int remaining, {
      bool authorize = false,
    }) async {
      if (!current()) return {'status': 'cancelled'};
      final result = await _devices.perform(
        request.id,
        capability,
        remaining,
        authorize: authorize,
        passive: passive,
        text: authorize ? null : text,
        notification: !authorize && capability == notificationOperation
            ? notificationLabels?.call()
            : null,
      );
      if (!current()) {
        return {
          'status': !authorize && mayCommitDeviceOperation(capability)
              ? 'unknown'
              : 'cancelled',
        };
      }
      return result;
    }

    const receiptReserve = Duration(milliseconds: 150);
    Duration deviceTime() => request.remaining() - receiptReserve;

    Future<Map<String, dynamic>> authorize() async {
      final time = deviceTime();
      if (time.inMilliseconds <= 0) return {'status': 'timeout'};
      final available = await _devices
          .available(capability)
          .timeout(time, onTimeout: () => false);
      if (!current()) return {'status': 'cancelled'};
      final promptTime = deviceTime();
      if (promptTime.inMilliseconds <= 0) return {'status': 'timeout'};
      if (!available) return {'status': 'unavailable'};
      if (!passive &&
          (confirm == null ||
              !await confirm(plugin, capability, text, promptTime))) {
        return {'status': 'cancelled'};
      }
      return native(deviceTime().inMilliseconds, authorize: true);
    }

    final call = https ? _httpsSession.begin(request.remaining) : null;
    try {
      Map<String, dynamic> result = {'status': 'cancelled'};
      if (current()) {
        result = call == null
            ? await authorize()
            : await call.prepare(
                runtime.requestLauncher,
                request.package!,
                text!,
                arguments['value'] as String?,
                httpsCredential,
                excerpt,
              );
      }
      if (!current()) result = {'status': 'cancelled'};
      if (generation != _generation) return null;
      final timer = Stopwatch()..start();
      final ready = await send(result);
      if (generation != _generation) return null;
      if (ready['status'] != 'device_ready') return ready;
      if (result['status'] != 'authorized') {
        throw const FormatException('device_request_invalid');
      }
      final authorized = request.executionTime(ready, timer.elapsed);
      if (call != null) {
        result = current() ? await call.perform(authorized) : call.interrupted;
        if (!current()) result = call.interrupted;
      } else {
        result = await native((authorized - receiptReserve).inMilliseconds);
      }
      if (generation != _generation) return null;
      final completed = await send(result);
      if (current() &&
          result['status'] == 'ok' &&
          completed['status'] == 'view') {
        call?.accept();
      }
      return completed;
    } finally {
      await call?.close();
    }
  }

  void _acceptPluginConnection(Map<String, dynamic> response) {
    if (response.remove('deletedAccountIds') case final List<dynamic> ids
        when response['status'] == 'view' && ids.length <= 20) {
      for (final id in ids.whereType<String>()) {
        if (_accountAvatars.remove(id) case final avatar?) {
          unawaited(avatar.image.evict());
        }
      }
    }
    if (response.remove('accountAvatars')
        case final Map<String, dynamic> previews
        when response['status'] == 'view' && previews.length <= 6) {
      for (final MapEntry(:key, :value) in previews.entries) {
        if (!_avatarId.hasMatch(key) ||
            value is! String ||
            value.length != 344) {
          continue;
        }
        final old = _accountAvatars.remove(key);
        if (old?.encoded == value) {
          _accountAvatars[key] = old!;
          continue;
        }
        if (old != null) unawaited(old.image.evict());
        try {
          final pixels = base64Decode(value);
          if (pixels.length != 256) continue;
          if (_accountAvatars.length == 24) {
            unawaited(
              _accountAvatars.remove(_accountAvatars.keys.first)!.image.evict(),
            );
          }
          _accountAvatars[key] = (
            encoded: value,
            image: MemoryImage(_avatarBitmap(pixels)),
          );
        } on FormatException {
          // An invalid optional preview falls back to the account initial.
        }
      }
    }
    final reported = response.containsKey('pluginConnection');
    final connection = response.remove('pluginConnection');
    pluginConnection = null;
    pluginConnectionIssue = null;
    if (!reported) {
      pluginTraffic = null;
      return;
    }
    if (connection is! Map ||
        !const {
          'view',
          'action_rejected',
          'attachment_part',
          'attachment_staged',
        }.contains(response['status'])) {
      throw const FormatException('gui_plugin_connection_invalid');
    }
    if (connection.length == 1 && connection.containsKey('reason')) {
      pluginConnectionIssue = switch (connection['reason']) {
        'denied' => PluginConnectionIssue.denied,
        'package_not_selected' => PluginConnectionIssue.packageNotSelected,
        'service_unavailable' => PluginConnectionIssue.serviceUnavailable,
        _ => throw const FormatException('gui_plugin_connection_invalid'),
      };
      pluginTraffic = null;
      return;
    }
    final background = connection['background'];
    if (connection.length != 2 ||
        background is! bool ||
        !connection.containsKey('traffic')) {
      throw const FormatException('gui_plugin_connection_invalid');
    }
    final traffic = connection['traffic'];
    if (traffic != null) {
      if (traffic
          case {
            'uploaded': final int uploaded,
            'downloaded': final int downloaded,
            'elapsedMicros': final int elapsedMicros,
          }
          when traffic.length == 3 &&
              uploaded >= 0 &&
              uploaded <= 9007199254740991 &&
              downloaded >= 0 &&
              downloaded <= 9007199254740991 &&
              elapsedMicros > 0 &&
              elapsedMicros <= 16000000) {
        pluginTraffic = (
          uploaded: uploaded,
          downloaded: downloaded,
          elapsedMicros: elapsedMicros,
        );
      } else {
        throw const FormatException('gui_plugin_connection_invalid');
      }
    }
    pluginConnection = background
        ? PluginConnectionMode.background
        : PluginConnectionMode.foreground;
  }

  static Uint8List _avatarBitmap(Uint8List pixels) {
    // Uncompressed 16×16 BMP. The signed height stores rows in display order.
    const headerSize = 54;
    final bytes = Uint8List(headerSize + 3 * pixels.length);
    final header = ByteData.sublistView(bytes);
    bytes[0] = 0x42;
    bytes[1] = 0x4d;
    header.setUint32(2, bytes.length, Endian.little);
    header.setUint32(10, headerSize, Endian.little);
    header.setUint32(14, 40, Endian.little);
    header.setInt32(18, 16, Endian.little);
    header.setInt32(22, -16, Endian.little);
    header.setUint16(26, 1, Endian.little);
    header.setUint16(28, 24, Endian.little);
    header.setUint32(34, bytes.length - headerSize, Endian.little);
    for (var index = 0; index < pixels.length; index++) {
      final color = pixels[index];
      final offset = headerSize + index * 3;
      bytes[offset] = (color & 3) * 85;
      bytes[offset + 1] = ((color >> 2) & 7) * 255 ~/ 7;
      bytes[offset + 2] = (color >> 5) * 255 ~/ 7;
    }
    return bytes;
  }

  /// Leaving a workspace releases its Host without restarting the idle CLI.
  Future<void> stop() async {
    await Future.wait<void>([
      ?_httpsSession.closeActive(),
      ?_devices.draining,
      _stopWorkspace(),
    ]);
  }

  Future<void> _stopWorkspace() async {
    final opening = status == BridgeStatus.connecting;
    var widgetId = _widgetId;
    if (widgetId == null && !opening && view == null) return;
    final workspace = _workspace;
    final workspaceRequest = _workspaceRequest;
    final targeted =
        workspace != null || _windowMode || (opening && widgetId != null);
    final interrupt = !targeted && busy;
    _clear();
    final generation = _generation;
    status = BridgeStatus.disconnected;
    error = null;
    _busy = true;
    _changed();
    try {
      if (interrupt) {
        await runtime.close();
        return;
      }
      if (workspaceRequest != null) {
        try {
          final reply = await workspaceRequest;
          if (reply
              case {
                'status': 'consent' || 'view',
                'widgetId': final int accepted,
              }
              when opening) {
            widgetId = accepted;
          }
        } on CliOperationError catch (error) {
          // A queued action cancelled before dispatch leaves the original
          // widget to close. The local CLI can also reject a replacement.
          if (error.code != 'gui_request_cancelled' &&
              (!opening || workspace != null)) {
            rethrow;
          }
        }
      }
      if (widgetId != null &&
          (workspace != null || runtime.status == RuntimeStatus.ready)) {
        await _releaseWorkspace(workspace, widgetId);
      }
    } catch (_) {
      if (workspace != null) {
        await workspace.account.closeSession(workspace.session);
      } else if (generation == _generation &&
          runtime.status == RuntimeStatus.ready) {
        if (targeted) {
          _fail('gui_widget_close_failed');
        } else {
          await runtime.abort('gui_widget_close_failed');
        }
      }
    } finally {
      if (generation == _generation) _busy = false;
      _changed();
    }
  }

  Future<void> _releaseWorkspace(
    _AccountWorkspace? workspace,
    int widgetId,
  ) async {
    if (workspace == null) {
      Map<String, dynamic> reply;
      try {
        reply = await runtime.closeWidget(widgetId);
      } on CliOperationError catch (error) {
        if (error.code == 'gui_widget_unavailable' ||
            error.code == 'gui_widget_stale') {
          return;
        }
        rethrow;
      }
      if (!exactFields(reply, {'sequence', 'status'}) ||
          reply['status'] != 'ready') {
        throw const FormatException('gui_response_invalid');
      }
    } else if (workspace.account.session == workspace.session) {
      final reply = await workspace.account.workspace(workspace.session, {
        'operation': 'close',
        'widgetId': widgetId,
      });
      if (!(exactFields(reply, {'sequence', 'status', 'widgetId'}) &&
              reply['status'] == 'closed' &&
              reply['widgetId'] == widgetId) &&
          !(exactFields(reply, {'sequence', 'status', 'code'}) &&
              reply['status'] == 'rejected' &&
              reply['code'] == 'gui_widget_stale')) {
        throw const FormatException('gui_response_invalid');
      }
    }
  }

  Future<void> _invalidResponse(
    _AccountWorkspace? workspace,
    String code,
  ) async {
    if (workspace == null) {
      await runtime.abort(code);
    } else {
      _clear();
      _fail(code);
      await workspace.account.closeSession(workspace.session);
    }
  }

  Future<void> close() async {
    // A sibling owns its widget and pending calls, never the shared process.
    if (_sharedLibrary != null) return stop();
    try {
      if (_workspace == null) {
        _clear();
      } else {
        await stop();
      }
    } finally {
      await Future.wait<void>([
        ?_httpsSession.closeActive(),
        ?_devices.draining,
        runtime.close(),
      ]);
    }
  }

  @override
  void dispose() {
    _clear();
    _disposed = true;
    _previewIdle?.complete();
    _previewIdle = null;
    runtime.removeListener(_runtimeChanged);
    if (_sharedLibrary == null) {
      library.dispose();
      runtime.dispose();
    }
    super.dispose();
  }
}
