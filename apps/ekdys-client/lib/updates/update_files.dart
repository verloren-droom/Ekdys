import 'dart:io';

import 'package:file_selector/file_selector.dart';
import 'package:flutter/services.dart';

/// System-mediated export of a fully downloaded and verified public package.
Future<String?> saveUpdateFile(File file) async {
  if (Platform.isAndroid) {
    return const MethodChannel('app.ekdys/client')
        .invokeMethod<String>('saveUpdate', {'path': file.path});
  }
  if (Platform.isIOS) throw UnsupportedError('client_update_platform');
  final name = file.uri.pathSegments.last;
  final location = await getSaveLocation(suggestedName: name);
  if (location == null) return null;
  await XFile(file.path).saveTo(location.path);
  return location.path;
}
