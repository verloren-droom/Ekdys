import 'dart:io';

import 'bridge/plugin_attachments.dart';
import 'file_export.dart';

Future<void> saveAttachmentAs(
  String name, {
  required Future<AttachmentContent?> Function() read,
  required bool Function() current,
  bool borrowed = false,
}) async {
  checkedAttachmentName(name);
  await withExportDestination(name, current, (path, token) async {
    final content = await read();
    if (content == null) {
      if (!current()) return false;
      throw const FormatException('attachment_unavailable');
    }
    try {
      if (token == null) {
        return await writeSelectedBlocks(
          File(path!),
          content.blocks(),
          current,
        );
      }
      var written = 0;
      await for (final block in content.blocks()) {
        if (!current()) return false;
        written += block.length;
        await writeExportBlock(token, block, last: written == content.size);
      }
      return true;
    } finally {
      if (!borrowed) await content.close();
    }
  });
}
