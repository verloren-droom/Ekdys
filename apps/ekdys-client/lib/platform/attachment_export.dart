import '../attachment_content.dart';
import '../attachment_metadata.dart';
import 'file_export.dart';

Future<void> saveAttachmentAs(
  String name, {
  required Future<AttachmentContent?> Function() read,
  required bool Function() current,
}) async {
  await saveSelectedContent(
    checkedAttachmentName(name),
    read: read,
    current: current,
  );
}
