import 'dart:async';
import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import '../bridge/plugin_metadata.dart' show maxPluginStorageBytes;
import '../diagnostics.dart';
import '../plugin_package.dart';
import 'host_channel.dart';
import 'plugin_input.dart';
import 'selected_file.dart';

enum PluginDirectorySelection { path, scoped, folder }

Future<PluginDirectorySelection?> pluginDirectorySelection() async {
  final mode = await clientChannel.probe<String>('pluginDirectorySelection');
  return PluginDirectorySelection.values
      .where((entry) => entry.name == mode)
      .firstOrNull;
}

/// The picker owns the buffers until a single consumer borrows them. A dialog
/// can close during a CLI write without clearing the bytes under that write.
final class LocalPluginSelection {
  LocalPluginSelection._(
    this.name, {
    this._path,
    required this.archive,
    this._input,
    this._grant,
  });

  final String name;
  String? _path;
  final bool archive;
  PluginInput? _input;
  PluginInputGrant? _grant;

  void clear() {
    unawaited(_grant?.release());
    _grant = null;
    clearSelectedBytes(_input?.buffers);
    _input = null;
    _path = null;
  }

  String takePath() {
    final path = _path;
    if (path == null) throw const FormatException('package_selection_invalid');
    _path = null;
    return path;
  }

  Future<void> withPackage(
    Future<void> Function(PluginInput input) read, {
    required bool Function() current,
  }) async {
    final input = _input ?? PluginPath(takePath(), archive: archive);
    final grant = _grant;
    _input = null;
    var completed = false;
    // Keep cancellation available while the caller owns the borrowed bytes.
    try {
      if (!current()) throw const FormatException('package_selection_invalid');
      await read(input);
      completed = true;
    } finally {
      _grant = null;
      clearSelectedBytes(input.buffers);
      if (grant != null) {
        try {
          await grant.release();
        } catch (_) {
          // The grant reports cleanup once. Never mask a failed read.
          if (completed) rethrow;
        }
      }
    }
  }
}

const _pluginFiles = XTypeGroup(
  label: 'Ekdys plugin',
  extensions: ['gz', 'tgz', 'json'],
  mimeTypes: ['application/gzip', 'application/x-gzip', 'application/json'],
  uniformTypeIdentifiers: ['org.gnu.gnu-zip-archive', 'public.json'],
);

LocalPluginSelection localPluginDrop(DroppedFile file) {
  if (file.path case final path?) {
    return localPluginPath(path, directory: file.directory);
  }
  return localPluginFiles(file.name ?? '', file.takeFiles());
}

LocalPluginSelection localPluginPath(String path, {required bool directory}) {
  final file = File(path);
  final name = directory
      ? Directory(path).uri.pathSegments
                .where((part) => part.isNotEmpty)
                .lastOrNull ??
            path
      : file.uri.pathSegments.last;
  if (directory) {
    return LocalPluginSelection._(name, path: path, archive: false);
  }
  if (name == 'plugin.json') {
    return LocalPluginSelection._(name, path: file.parent.path, archive: false);
  }
  final suffix = name.toLowerCase();
  if (suffix.endsWith('.tar.gz') || suffix.endsWith('.tgz')) {
    return LocalPluginSelection._(name, path: path, archive: true);
  }
  throw const FormatException('package_selection_invalid');
}

LocalPluginSelection localPluginFiles(String name, Object? files) {
  const error = FormatException('package_selection_invalid');
  try {
    if (files
        case {'pluginInput': final int token, 'archiveBytes': final int length}
        when files.length == 2 &&
            token > 0 &&
            length > 0 &&
            length <= maxPluginStorageBytes) {
      final grant = PluginInputGrant(token);
      return LocalPluginSelection._(
        name,
        archive: true,
        grant: grant,
        input: PluginArchive(grant.archive(length)),
      );
    }
    if (files
        case {
          'manifest': final Uint8List manifest,
          'source': final Uint8List source,
        }
        when manifest.isNotEmpty &&
            manifest.length <= maxPluginManifestBytes &&
            source.isNotEmpty &&
            source.length <= maxPluginSourceBytes) {
      final token = files['pluginInput'];
      if (files.length != 2 &&
          (files.length != 3 || token is! int || token <= 0)) {
        throw error;
      }
      final grant = token is int ? PluginInputGrant(token) : null;
      return LocalPluginSelection._(
        name,
        archive: false,
        grant: grant,
        input: PluginFiles(
          manifest,
          source,
          payload: grant?.resources(manifest),
        ),
      );
    }
    throw error;
  } catch (_) {
    clearSelectedBytes(files);
    rethrow;
  }
}

typedef _PendingPick = ({
  int id,
  bool Function() current,
  Completer<LocalPluginSelection?> reply,
});

/// A native picker can outlive its dialog. Only its owner can cancel the
/// selection, and a late result must release its grant even after a new pick.
final class PluginFilePicker {
  static int _next = 0;
  _PendingPick? _active;

  void cancel() {
    final pending = _active;
    if (pending == null) return;
    _active = null;
    pending.reply.complete(null);
    unawaited(_cancelNative(pending.id));
  }

  static Future<void> _cancelNative(int id) async {
    try {
      await fileSelection<void>(
        () =>
            clientChannel.invokeMethod<void>('cancelLocalPluginSelection', id),
      ).timeout(selectedFileReadBudget);
    } catch (error, stack) {
      // file_selector has no native cancellation method on this platform.
      if (error == SelectionFailure.unavailable ||
          error == SelectionFailure.cancelled) {
        return;
      }
      reportFailure('plugin_picker_cancel_failed', stack);
    }
  }

  Future<LocalPluginSelection?> pick({
    required bool Function() current,
    bool folder = false,
  }) async {
    if (!current()) return null;
    if (_active != null) throw SelectionFailure.failed;
    final reply = Completer<LocalPluginSelection?>();
    final id = ++_next;
    _active = (id: id, current: current, reply: reply);
    unawaited(_select(id, folder));
    return reply.future;
  }

  // A system picker can stay open after cancellation. Keep the caller's
  // callback only in _active so the platform wait cannot retain its dialog.
  Future<void> _select(int id, bool folder) async {
    bool active() => _active?.id == id && _active!.current();
    try {
      final selection = await fileSelection(() async {
        final Object? selected;
        try {
          final method = folder
              ? 'selectLocalPluginFolder'
              : 'selectLocalPlugin';
          selected = await clientChannel.invokeMethod<Object>(method, {
            'selection': id,
            'timeoutMs': selectedFileReadBudget.inMilliseconds,
          });
        } on MissingPluginException {
          if (!active()) return null;
          final path = folder
              ? await getDirectoryPath()
              : (await openFile(acceptedTypeGroups: const [_pluginFiles]))
                    ?.path;
          return path == null || !active()
              ? null
              : localPluginPath(path, directory: folder);
        }
        if (selected == null) return null;
        if (selected
            case {'name': final String name, 'files': final Object files}
            when active() && selected.length == 2 && name.isNotEmpty) {
          return localPluginFiles(name, files);
        }
        if (selected is Map) clearSelectedBytes(selected['files']);
        clearSelectedBytes(selected);
        if (!active()) return null;
        throw const FormatException('package_selection_invalid');
      }, formatError: 'package_unreadable');
      final pending = _active;
      if (pending == null || pending.id != id) {
        selection?.clear();
        return;
      }
      if (!pending.current()) {
        selection?.clear();
        pending.reply.complete(null);
      } else {
        pending.reply.complete(selection);
      }
    } catch (error, stack) {
      final pending = _active;
      if (pending != null && pending.id == id) {
        pending.reply.completeError(error, stack);
      }
    } finally {
      if (_active?.id == id) _active = null;
    }
  }
}
