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
    this.path,
    required this.archive,
    this._files,
  });

  final String name;
  final String? path;
  final bool archive;
  Map<String, Uint8List>? _files;

  void clear() {
    clearSelectedBytes(_files);
    _files = null;
  }

  Future<T> withFiles<T>(
    Future<T> Function(Map<String, Uint8List>? files) read, {
    required bool Function() current,
  }) async {
    var files = _files;
    _files = null;
    if (files == null && path == null) {
      throw const FormatException('package_selection_invalid');
    }
    if (files == null && archive) {
      final bytes = await readSelectedPath(
        path!,
        limit: maxPluginArchiveBytes,
        error: 'package_unreadable',
        current: current,
      );
      if (bytes == null) {
        throw const FormatException('package_selection_invalid');
      }
      files = {'archive': bytes};
    }
    try {
      if (!current()) throw const FormatException('package_selection_invalid');
      return await read(files);
    } finally {
      clearSelectedBytes(files);
    }
  }
}

const _pluginFiles = XTypeGroup(
  label: 'Ekdys plugin',
  extensions: ['gz', 'tgz', 'json'],
  mimeTypes: ['application/gzip', 'application/x-gzip', 'application/json'],
  uniformTypeIdentifiers: ['org.gnu.gnu-zip-archive', 'public.json'],
);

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
      files: {'archive': archive},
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
        files: {
          'manifest': manifest,
          'source': source,
          if (resources is Uint8List) 'resources': resources,
        },
      );
    }
  }
  clearSelectedBytes(files);
  throw const FormatException('package_selection_invalid');
}

Future<LocalPluginSelection?> pickLocalPlugin({bool folder = false}) async {
  try {
    final method = folder ? 'selectLocalPluginFolder' : 'selectLocalPlugin';
    final selected = await clientChannel.invokeMethod<Object>(method);
    if (selected == null) return null;
    if (selected case {'name': final String name, 'files': final Object files}
        when selected.length == 2 && name.isNotEmpty) {
      return localPluginFiles(name, files);
    }
    if (selected is Map) clearSelectedBytes(selected['files']);
    throw const FormatException('package_selection_invalid');
  } on MissingPluginException {
    if (!folder) {
      final selected = await openFile(acceptedTypeGroups: const [_pluginFiles]);
      return selected == null
          ? null
          : localPluginPath(selected.path, directory: false);
    }
    final selected = await getDirectoryPath();
    return selected == null ? null : localPluginPath(selected, directory: true);
  }
}
