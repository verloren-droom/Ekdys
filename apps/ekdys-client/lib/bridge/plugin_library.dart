import 'dart:async';

import 'package:flutter/foundation.dart';

import '../bounded_json.dart';
import '../diagnostics.dart';
import '../display_text.dart';
import '../l10n/locale.dart';
import '../navigation/navigation_badge.dart';
import '../plugin_package.dart';
import '../sha256.dart';
import 'cli_connection.dart';
import 'plugin_inspection.dart';
import 'plugin_logo.dart';
import 'plugin_metadata.dart';
import 'plugin_progress.dart';

class InstalledPlugin {
  const InstalledPlugin(
    this.name,
    this.version,
    this.sha256,
    this.canEnable, {
    this.hasLogo = false,
    this.navigationLabel,
    this.navigationLabels = const {},
    this.serverConnection = false,
    this.badgeOrder = NavigationBadgeType.values,
  });

  factory InstalledPlugin.parse(Object? value) {
    if (value
        case {
          'name': final String name,
          'version': final String version,
          'sha256': final String digest,
          'canEnable': final bool canEnable,
          'navigationLabel': final navigationLabel,
          'navigationLabels': final navigationLabels,
          'badgeOrder': final badgeOrder,
          'serverConnection': final bool serverConnection,
        }
        when (value.length == 8 ||
                value.length == 9 && value['hasLogo'] == true) &&
            (navigationLabel == null ||
                canEnable && navigationLabel is String) &&
            (navigationLabels == null || navigationLabel is String) &&
            isPluginName(name) &&
            isPluginVersion(version) &&
            isSha256Hex(digest)) {
      return InstalledPlugin(
        name,
        version,
        digest,
        canEnable,
        hasLogo: value['hasLogo'] == true,
        serverConnection: serverConnection,
        badgeOrder: _badgeOrder(badgeOrder),
        navigationLabel: navigationLabel == null
            ? null
            : displayTitle(boundedText(navigationLabel, 128)),
        navigationLabels: navigationLabels == null
            ? const {}
            : parsePresentationLanguages(
                navigationLabels,
                (value) => displayTitle(boundedText(value, 128)),
              ),
      );
    }
    throw const FormatException('plugin_library_response_invalid');
  }

  static List<NavigationBadgeType> _badgeOrder(Object? value) {
    if (value == null) return NavigationBadgeType.values;
    final types = {
      for (final type in NavigationBadgeType.values) type.name: type,
    };
    if (value is! List ||
        value.length != types.length ||
        value.toSet().length != types.length ||
        !value.every(types.containsKey)) {
      throw const FormatException('plugin_badge_order_invalid');
    }
    return List.unmodifiable(value.map((name) => types[name]!));
  }

  final String name;
  final String version;
  final String sha256;
  final bool canEnable;
  final bool hasLogo;
  final String? navigationLabel;
  final Map<String, String> navigationLabels;
  String? localizedLabel(String language) =>
      matchLocale(language, navigationLabels) ?? navigationLabel;
  final bool serverConnection;
  final List<NavigationBadgeType> badgeOrder;
}

/// The CLI owns a single sequential scan. Keep incomplete pages private.
final class _CatalogRead {
  final items = <InstalledPlugin>[];
  final digests = <String>{};
  final _names = <String>{};
  final _hash = Sha256Accumulator();
  ({String snapshot, int total, bool pending})? _header;

  Map<String, dynamic> get request => {
    if (_header case final header?)
      'cursor': {'snapshot': header.snapshot, 'offset': items.length},
  };

  bool get cleanupPending => _header!.pending;

  bool accept(Map<String, dynamic> response) {
    const invalid = FormatException('plugin_library_response_invalid');
    final pending = response['cleanupPending'] == true;
    final snapshot = response['snapshot'];
    final total = response['total'];
    final sequence = response['sequence'];
    final rows = response['plugins'];
    if (!exactFields(response, {
          'sequence',
          'status',
          'snapshot',
          'offset',
          'total',
          'plugins',
          if (pending) 'cleanupPending',
        }) ||
        response['status'] != 'plugin_list' ||
        sequence is! int ||
        sequence <= 0 ||
        snapshot is! String ||
        !isSha256Hex(snapshot) ||
        response['offset'] is! int ||
        response['offset'] != items.length ||
        total is! int ||
        total < 0 ||
        total > maxPluginStorageBytes ~/ snapshot.length ||
        rows is! List ||
        rows.length > total - items.length ||
        (rows.isEmpty && total != 0)) {
      throw invalid;
    }
    final header = (snapshot: snapshot, total: total, pending: pending);
    _header ??= header;
    if (_header != header) throw invalid;
    for (final row in rows) {
      final plugin = InstalledPlugin.parse(row);
      if (!_names.add(plugin.name) || !digests.add(plugin.sha256)) {
        throw invalid;
      }
      _hash.add(plugin.sha256.codeUnits);
      items.add(plugin);
    }
    if (items.length < total) return false;
    if (_hash.finish() != snapshot) throw invalid;
    return true;
  }
}

typedef PluginSelection = ({
  int sequence,
  int generation,
  PluginInspection package,
  int? archiveBytes,
});

/// Presents the installed packages managed by the private CLI connection.
class PluginLibrary extends ChangeNotifier {
  PluginLibrary(this.runtime) : _generation = runtime.generation {
    runtime.addListener(_runtimeChanged);
  }

  void _runtimeChanged() {
    if (_generation == runtime.generation) {
      if (runtime.status != RuntimeStatus.ready) _logos.clear();
      return;
    }
    _generation = runtime.generation;
    _refresh = null;
    busy = false;
    error = runtime.error;
    _clearCatalog(failed: runtime.status == RuntimeStatus.failed);
    _progress.value = null;
    notifyListeners();
  }

  final CliConnection runtime;
  int _generation;
  Completer<void>? _refresh;
  final _progress = ValueNotifier<PluginProgress?>(null);
  ValueListenable<PluginProgress?> get progress => _progress;

  void _reportProgress(PluginProgress progress) {
    if (!_disposed) _progress.value = progress;
  }

  bool get available => runtime.capabilities.contains('plugin.library');
  LocalPluginInspector? get localInspector =>
      available ? null : runtime.localPluginInspector;
  LocalPluginUpdateChecker? get localUpdateChecker =>
      available ? null : runtime.localPluginUpdateChecker;
  List<InstalledPlugin> items = const [];
  final _logos = PluginLogos<String>();

  ValueListenable<Uint8List?>? logo(InstalledPlugin plugin) {
    if (!plugin.hasLogo || _disposed || !available || !items.contains(plugin)) {
      return null;
    }
    final digest = plugin.sha256;
    return _logos.source(digest, (wanted) async {
      final response = await runtime.readPluginLogo(digest, wanted);
      if (response == null || !wanted()) return null;
      if (!exactFields(response, {'sequence', 'status', 'sha256', 'png'}) ||
          response['status'] != 'plugin_logo' ||
          response['sha256'] != digest) {
        throw const FormatException('plugin_library_response_invalid');
      }
      return decodePluginLogo(response['png']);
    });
  }

  final _availableUpdates = <String>{};
  bool hasUpdate(InstalledPlugin plugin) =>
      _availableUpdates.contains(plugin.sha256);
  String? error;
  bool busy = false;
  bool _catalogReadFailed = false;
  bool _cleanupPending = false;
  bool get cleanupPending => _cleanupPending;
  bool get catalogReadFailed => _catalogReadFailed;
  bool _disposed = false;

  Future<void> refresh() async {
    if (!available || _disposed) return;
    if (_refresh case final current?) return current.future;
    final refresh = _refresh = Completer<void>();
    try {
      await _run(_read, waitForRuntime: true);
    } finally {
      if (identical(_refresh, refresh)) _refresh = null;
      refresh.complete();
    }
  }

  void _clearCatalog({required bool failed}) {
    items = const [];
    _logos.clear();
    _availableUpdates.clear();
    _cleanupPending = false;
    _catalogReadFailed = failed;
  }

  Future<void> _read() async {
    final generation = runtime.generation;
    final scan = _CatalogRead();
    void check() => _requireOwner(generation, null);
    try {
      while (true) {
        if (runtime.busy) await runtime.waitForIdle();
        check();
        final response = await runtime.request(
          'plugin_list',
          scan.request,
          beforeSend: check,
        );
        if (!_owns(generation)) return;
        if (scan.accept(response)) break;
      }
      items = List.unmodifiable(scan.items);
      _cleanupPending = scan.cleanupPending;
      _availableUpdates.retainWhere(scan.digests.contains);
      final withLogo = {
        for (final item in items)
          if (item.hasLogo) item.sha256,
      };
      _logos.retainWhere(withLogo.contains);
      _catalogReadFailed = false;
    } catch (_) {
      if (!_owns(generation)) return;
      _clearCatalog(failed: true);
      rethrow;
    }
  }

  bool _owns(int generation) =>
      !_disposed && generation == runtime.generation && available;

  void _requireOwner(int generation, bool Function()? current) {
    if (!_owns(generation) || current?.call() == false) {
      throw const CliOperationError('plugin_library_unavailable');
    }
  }

  Future<PluginSelection> selectPackage(
    PluginInput input, {
    String? sha256,
    bool Function()? current,
    void Function(PluginProgress)? onProgress,
  }) async {
    final generation = runtime.generation;
    void check() => _requireOwner(generation, current);
    if (runtime.busy) await runtime.waitForIdle();
    check();
    final (operation, fields) = switch (input) {
      PluginPath(:final path, :final archive) => (
        'plugin_select_local',
        {'path': path, 'archive': archive, 'sha256': ?sha256},
      ),
      PluginArchive(:final payload) => (
        'plugin_select_archive',
        {'archiveBytes': payload.length, 'sha256': ?sha256},
      ),
      PluginFiles(:final manifest, :final source, :final payload) => (
        'plugin_select_files',
        {
          'manifestBytes': manifest.length,
          'sourceBytes': source.length,
          if (payload != null) 'resourceBytes': payload.length,
          'sha256': ?sha256,
        },
      ),
    };
    final reply = await runtime.request(
      operation,
      fields,
      body: input.buffers,
      input: input.payload,
      beforeSend: check,
      onProgress: onProgress,
    );
    final sequence = reply['sequence'];
    if (reply['status'] != 'plugin_selection' ||
        sequence is! int ||
        sequence <= 0) {
      throw const FormatException('plugin_library_response_invalid');
    }
    try {
      check();
      if (!exactFields(reply, {'sequence', 'status', 'package'})) {
        throw const FormatException('plugin_library_response_invalid');
      }
      return (
        sequence: sequence,
        generation: generation,
        archiveBytes: input.archive ? input.payload?.length : null,
        package: parsePluginInspection(
          reply['package'],
          archive: input.archive,
        ),
      );
    } catch (_) {
      // The CLI already holds this candidate, even if the dialog has left.
      await _discard(sequence, generation);
      rethrow;
    }
  }

  Future<void> discardSelection(PluginSelection selection) =>
      _discard(selection.sequence, selection.generation);

  Future<void> _discard(int sequence, int generation) async {
    if (!_owns(generation)) return;
    try {
      if (runtime.busy) await runtime.waitForIdle();
      if (!_owns(generation)) return;
      final reply = await runtime.request('plugin_discard_selection', {
        'selection': sequence,
      });
      if (!exactFields(reply, {'sequence', 'status'}) ||
          reply['status'] != 'plugin_discarded') {
        throw const FormatException('plugin_library_response_invalid');
      }
    } catch (_, stack) {
      // A retired session has already released its selections. Never replace
      // the original inspection failure with an error from its cleanup.
      if (!_owns(generation)) return;
      reportFailure('plugin_selection_discard_failed', stack);
    }
  }

  Future<void> installSelection(
    PluginSelection selection,
    String? sha256, {
    bool Function()? current,
  }) => _change(
    'plugin_install_selection',
    {'selection': selection.sequence, 'sha256': ?sha256},
    generation: selection.generation,
    current: current,
  );

  Future<void> installNetwork(
    String url,
    String? sha256, {
    bool Function()? current,
  }) => _change('plugin_install_network', {
    'url': url,
    'sha256': ?sha256,
  }, current: current);

  Future<void> uninstall(InstalledPlugin plugin) =>
      _change('plugin_uninstall', {'sha256': plugin.sha256});

  Future<void> revoke(InstalledPlugin plugin) =>
      _change('plugin_revoke', {'sha256': plugin.sha256});

  Future<PluginUpdateCheck?> checkUpdate(InstalledPlugin plugin) async {
    final owner = runtime.generation;
    PluginUpdateCheck? result;
    await _run(() async {
      final values = await runtime.request('plugin_check_update', {
        'sha256': plugin.sha256,
      }, onProgress: _reportProgress);
      if (!_owns(owner)) return;
      final checked = parseUpdateCheck(values, plugin.sha256);
      if (checked == null) {
        throw const FormatException('plugin_update_response_invalid');
      }
      result = checked;
      if (checked.status == PluginUpdateStatus.available &&
          items.any((item) => item.sha256 == plugin.sha256)) {
        _availableUpdates.add(plugin.sha256);
      } else {
        _availableUpdates.remove(plugin.sha256);
      }
    });
    return result;
  }

  Future<void> update(InstalledPlugin plugin, PluginUpdate candidate) =>
      _change('plugin_update', {
        'sha256': plugin.sha256,
        'candidate': candidate.sha256,
      });

  Future<void> _change(
    String operation,
    Map<String, Object> fields, {
    int? generation,
    bool Function()? current,
  }) {
    final owner = runtime.generation;
    void check() => _requireOwner(owner, current);
    return _run(() async {
      if (runtime.busy) await runtime.waitForIdle();
      if (generation != null && generation != runtime.generation) {
        throw const CliOperationError('package_selection_invalid');
      }
      check();
      final Map<String, dynamic> response;
      try {
        response = await runtime.request(
          operation,
          fields,
          beforeSend: check,
          onProgress: _reportProgress,
        );
      } on CliOperationError catch (failure) {
        if (_owns(owner) &&
            const {
              'plugin_library_selection_unknown',
              'plugin_update_cleanup_failed',
              'plugin_uninstall_cleanup_failed',
            }.contains(failure.code)) {
          // Only the CLI catalog can confirm which packages are still installed.
          // Invalidate stale actions even when the subsequent read fails.
          try {
            await _read();
          } on Object {
            // Preserve the original commit or cleanup outcome for the operator.
          }
        }
        rethrow;
      }
      if (!_owns(owner)) return;
      if (!exactFields(response, {'sequence', 'status'}) ||
          response['status'] != 'plugin_changed') {
        throw const FormatException('plugin_library_response_invalid');
      }
      try {
        await _read();
      } on Object {
        throw const CliOperationError('plugin_change_refresh_failed');
      }
    }, waitForRuntime: true);
  }

  Future<PluginAbout> about(InstalledPlugin plugin) async {
    final values = await runtime.request('plugin_about', {
      'sha256': plugin.sha256,
    });
    final author = values['author'];
    final description = values['description'];
    final repository = values['repository'];
    if (!exactFields(values, {
          'sequence',
          'status',
          'name',
          'version',
          'author',
          'description',
          'repository',
        }) ||
        values['status'] != 'plugin_about' ||
        values['name'] != plugin.name ||
        values['version'] != plugin.version ||
        (repository != null &&
            (repository is! String || repository.length > 1024))) {
      throw const FormatException('plugin_library_response_invalid');
    }
    return (
      author: author == null ? null : pluginAuthor(author),
      description: description == null
          ? null
          : displayTitle(boundedText(description, 512), maxCharacters: 512),
      repository: repository as String?,
    );
  }

  Future<PluginStorageUsage> storageUsage(
    InstalledPlugin plugin, {
    PluginStorageKind? clear,
  }) async {
    final reply = await runtime.request(
      clear == null ? 'plugin_storage' : 'plugin_clear_storage',
      {'sha256': plugin.sha256, if (clear != null) 'kind': clear.name},
    );
    if (reply
        case {
          'status': 'plugin_storage',
          'packageBytes': final int package,
          'dataBytes': final int data,
          'cacheBytes': final int cache,
        }
        when package > 0 &&
            package <= maxPluginStorageBytes &&
            data >= 0 &&
            data <= maxPluginStorageBytes - package &&
            cache >= 0 &&
            cache <= maxPluginStorageBytes - package - data &&
            exactFields(reply, {
              'sequence',
              'status',
              'packageBytes',
              'dataBytes',
              'cacheBytes',
            })) {
      return PluginStorageUsage(
        packageBytes: package,
        dataBytes: data,
        cacheBytes: cache,
        canDeleteData: data > 0,
        canClearCache: cache > 0,
      );
    }
    throw const FormatException('plugin_library_response_invalid');
  }

  Future<void> _run(
    Future<void> Function() action, {
    bool waitForRuntime = false,
  }) async {
    if (_disposed) return;
    if (!available || busy || (runtime.busy && !waitForRuntime)) {
      error = available
          ? 'plugin_library_busy'
          : runtime.error ?? 'plugin_library_unavailable';
      notifyListeners();
      return;
    }
    final owner = runtime.generation;
    busy = true;
    error = null;
    notifyListeners();
    try {
      if (_owns(owner)) await action();
    } on CliOperationError catch (failure) {
      if (_owns(owner)) error = failure.code;
    } on FormatException catch (failure) {
      if (_owns(owner)) error = failure.message;
    } catch (_) {
      if (_owns(owner)) error = runtime.error ?? 'plugin_library_unavailable';
    } finally {
      if (!_disposed && owner == runtime.generation) {
        busy = false;
        _progress.value = null;
        notifyListeners();
      }
    }
  }

  @override
  void dispose() {
    _disposed = true;
    runtime.removeListener(_runtimeChanged);
    _logos.clear();
    _progress.dispose();
    super.dispose();
  }
}
