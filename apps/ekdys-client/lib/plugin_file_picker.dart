import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

import 'bridge/plugin_progress.dart';
import 'selected_file.dart';

const _platform = MethodChannel('app.ekdys/client');

enum PluginDirectorySelection { path, scoped }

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

Future<Map<String, Uint8List>?> selectScopedPluginDirectory() =>
    _platform.invokeMapMethod<String, Uint8List>('selectPackage');

const _archive = XTypeGroup(
  label: 'TAR.GZ',
  extensions: ['gz', 'tgz'],
  mimeTypes: ['application/gzip', 'application/x-gzip'],
  uniformTypeIdentifiers: ['org.gnu.gnu-zip-archive'],
);

Future<Uint8List?> selectPluginArchive() => pickSelectedFile(
  limit: maxPluginArchiveBytes,
  error: 'package_unreadable',
  nativeMethod: 'selectPluginArchive',
  type: _archive,
);

Future<XFile?> pickPluginArchive() =>
    openFile(acceptedTypeGroups: const [_archive]);
