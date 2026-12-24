import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import '../plugin_package.dart';
import 'host_channel.dart';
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
  });

  final String name;
  String? _path;
  final bool archive;
  PluginInput? _input;

  void clear() {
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

  Future<T> withPackage<T>(
    Future<T> Function(PluginInput input) read, {
    required bool Function() current,
  }) async {
    var input = _input;
    _input = null;
    if (input == null) {
      final path = takePath();
      if (archive) {
        final bytes = await readSelectedPath(
          path,
          limit: maxPluginArchiveBytes,
          error: 'package_unreadable',
          current: current,
        );
        if (bytes == null) {
          throw const FormatException('package_selection_invalid');
        }
        input = PluginArchive(bytes);
      } else {
        input = PluginDirectory(path);
      }
    }
    try {
      if (!current()) throw const FormatException('package_selection_invalid');
      return await read(input);
    } finally {
      clearSelectedBytes(input.buffers);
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
  if (files case {'archive': final Uint8List archive}
      when files.length == 1 &&
          archive.isNotEmpty &&
          archive.length <= maxPluginArchiveBytes) {
    return LocalPluginSelection._(
      name,
      archive: true,
      input: PluginArchive(archive),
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
    final resources = files['resources'];
    if (files.length == 2 ||
        (files.length == 3 &&
            resources is Uint8List &&
            resources.isNotEmpty &&
            resources.length <= maxPluginResourcesBytes)) {
      return LocalPluginSelection._(
        name,
        archive: false,
        input: PluginFiles(
          manifest,
          source,
          resources: resources as Uint8List?,
        ),
      );
    }
  }
  clearSelectedBytes(files);
  throw const FormatException('package_selection_invalid');
}

Future<LocalPluginSelection?> pickLocalPlugin({
  required bool Function() current,
  bool folder = false,
}) => fileSelection(() async {
  if (!current()) return null;
  final Object? selected;
  try {
    final method = folder ? 'selectLocalPluginFolder' : 'selectLocalPlugin';
    selected = await clientChannel.invokeMethod<Object>(method);
  } on MissingPluginException {
    if (!current()) return null;
    final path = folder
        ? await getDirectoryPath()
        : (await openFile(acceptedTypeGroups: const [_pluginFiles]))?.path;
    return path == null || !current()
        ? null
        : localPluginPath(path, directory: folder);
  }
  if (selected == null) return null;
  final active = current();
  if (selected case {'name': final String name, 'files': final Object files}
      when active && selected.length == 2 && name.isNotEmpty) {
    return localPluginFiles(name, files);
  }
  if (selected is Map) clearSelectedBytes(selected['files']);
  clearSelectedBytes(selected);
  if (!active) return null;
  throw const FormatException('package_selection_invalid');
}, formatError: 'package_unreadable');
