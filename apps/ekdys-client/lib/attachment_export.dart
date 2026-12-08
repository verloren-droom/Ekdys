import 'dart:typed_data';

import 'bridge/plugin_attachments.dart';
import 'file_export.dart';

Future<void> saveAttachmentAs(
  String name, {
  required Future<Uint8List?> Function() read,
  required bool Function() current,
}) async {
  checkedAttachmentName(name);
  await saveSelectedFile(
    name,
    read: read,
    current: current,
    limit: maxPluginAttachmentBytes,
    error: 'attachment_file_size',
  );
}
