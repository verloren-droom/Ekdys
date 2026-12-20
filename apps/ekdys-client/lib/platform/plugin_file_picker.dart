import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import '../bridge/plugin_progress.dart';

const _platform = MethodChannel('app.ekdys/client');

enum PluginDirectorySelection { path, scoped, folder }

Future<PluginDirectorySelection?> pluginDirectorySelection() async {
  try {
    final mode = await _platform.invokeMethod<String>(
      'pluginDirectorySelection',
    );
    return PluginDirectorySelection.values
        .where((entry) => entry.name == mode)
        .firstOrNull;
  } on MissingPluginException {
    return null;
  } on PlatformException {
    return null;
  }
}

typedef LocalPluginSelection = ({
  String name,
  String? path,
  bool archive,
  Map<String, Uint8List>? files,
});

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
  if (directory) return (name: name, path: path, archive: false, files: null);
  if (name == 'plugin.json') {
    return (name: name, path: file.parent.path, archive: false, files: null);
  }
  final suffix = name.toLowerCase();
  if (suffix.endsWith('.tar.gz') || suffix.endsWith('.tgz')) {
    return (name: name, path: path, archive: true, files: null);
  }
  throw const FormatException('package_selection_invalid');
}

LocalPluginSelection localPluginFiles(String name, Object? files) {
  if (files case {'archive': final Uint8List archive}
      when files.length == 1 &&
          archive.isNotEmpty &&
          archive.length <= maxPluginArchiveBytes) {
    return (name: name, path: null, archive: true, files: {'archive': archive});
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
      return (
        name: name,
        path: null,
        archive: false,
        files: {
          'manifest': manifest,
          'source': source,
          if (resources is Uint8List) 'resources': resources,
        },
      );
    }
  }
  throw const FormatException('package_selection_invalid');
}

Future<LocalPluginSelection?> pickLocalPlugin({bool folder = false}) async {
  try {
    final method = folder ? 'selectLocalPluginFolder' : 'selectLocalPlugin';
    final selected = await _platform.invokeMethod<Object>(method);
    if (selected == null) return null;
    if (selected case {'name': final String name, 'files': final Object files}
        when selected.length == 2 && name.isNotEmpty) {
      return localPluginFiles(name, files);
    }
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
