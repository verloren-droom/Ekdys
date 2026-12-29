import '../plugin_package.dart';
import 'plugin_metadata.dart';

enum PluginStage {
  checking,
  reading,
  manifest,
  source,
  resources,
  archive,
  verifying,
  installing,
  starting,
  opening,
  reviewing,
  stopping;

  static PluginStage? initial(String operation) => switch (operation) {
    'server_plugin_check_update' ||
    'plugin_check_update' ||
    'plugin_install_network' => checking,
    'plugin_install_selection' => reading,
    'plugin_update' || 'plugin_enable' => verifying,
    _ => null,
  };
}

typedef PluginProgress = ({PluginStage stage, int? received, int? total});

PluginProgress parsePluginProgress(
  Map<String, dynamic> frame,
  String operation,
  PluginProgress? previous,
) {
  final stage = switch (frame['stage']) {
    'manifest' => PluginStage.manifest,
    'source' => PluginStage.source,
    'resources' => PluginStage.resources,
    'archive' => PluginStage.archive,
    'verifying' => PluginStage.verifying,
    'installing' => PluginStage.installing,
    'starting' => PluginStage.starting,
    _ => throw const FormatException('gui_progress_invalid'),
  };
  final downloadLimit = switch (stage) {
    PluginStage.archive || PluginStage.resources => maxPluginStorageBytes,
    PluginStage.manifest => maxPluginManifestBytes,
    PluginStage.source => maxPluginSourceBytes,
    _ => 0,
  };
  final received = frame['received'];
  final total = frame['total'];
  final hasCounts = frame.containsKey('received') || frame.containsKey('total');
  final initial = PluginStage.initial(operation);
  if (initial == null ||
      frame.length != (hasCounts ? 5 : 3) ||
      stage.index < (previous?.stage ?? initial).index ||
      (operation == 'plugin_enable'
          ? stage != PluginStage.verifying && stage != PluginStage.starting
          : stage == PluginStage.starting) ||
      (downloadLimit != 0 && initial != PluginStage.checking) ||
      ((stage == PluginStage.source || stage == PluginStage.resources) &&
          operation != 'plugin_install_network') ||
      (stage == PluginStage.installing &&
          (operation == 'plugin_check_update' ||
              operation == 'server_plugin_check_update')) ||
      (hasCounts &&
          (received is! int ||
              total is! int ||
              received <= 0 ||
              received > total ||
              total <= 0 ||
              total > downloadLimit)) ||
      (previous != null &&
          stage == previous.stage &&
          (!hasCounts ||
              previous.total != null &&
                  (previous.total != total ||
                      received is! int ||
                      received <= previous.received!)))) {
    throw const FormatException('gui_progress_invalid');
  }
  return (stage: stage, received: received as int?, total: total as int?);
}
