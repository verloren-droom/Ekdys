import 'package:file_selector/file_selector.dart';

Future<XFile?> pickPluginArchive() => openFile(
  acceptedTypeGroups: const [
    XTypeGroup(label: 'TAR.GZ', extensions: ['gz', 'tgz']),
  ],
);
