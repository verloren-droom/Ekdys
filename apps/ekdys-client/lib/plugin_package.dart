import 'dart:typed_data';

// File pickers, previews and downloads share the Rust host’s package limits.
const maxPluginManifestBytes = 16 * 1024;
const maxPluginSourceBytes = 1024 * 1024;
const maxPluginResourcesBytes = 8 * 1024 * 1024;
const maxPluginArchiveBytes = 10 * 1024 * 1024;

/// A single CLI input. The caller owns the buffers until the request finishes.
sealed class PluginInput {
  const PluginInput();
  List<Uint8List> get buffers;
}

final class PluginDirectory extends PluginInput {
  const PluginDirectory(this.path);
  final String path;
  @override
  List<Uint8List> get buffers => const [];
}

final class PluginArchive extends PluginInput {
  const PluginArchive(this.bytes);
  final Uint8List bytes;
  @override
  List<Uint8List> get buffers => [bytes];
}

final class PluginFiles extends PluginInput {
  const PluginFiles(this.manifest, this.source, {this.resources});
  final Uint8List manifest;
  final Uint8List source;
  final Uint8List? resources;
  @override
  List<Uint8List> get buffers => [manifest, source, ?resources];
}
