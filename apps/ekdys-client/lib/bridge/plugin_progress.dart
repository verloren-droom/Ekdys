// These bridge limits mirror package admission in the Rust host.
const maxPluginManifestBytes = 16 * 1024;
const maxPluginSourceBytes = 1024 * 1024;
const maxPluginResourcesBytes = 8 * 1024 * 1024;
const maxPluginArchiveBytes = 10 * 1024 * 1024;

enum PluginStage {
  checking('pluginProgressChecking'),
  reading('pluginProgressReading'),
  manifest('pluginProgressManifest'),
  source('pluginProgressSource'),
  resources('pluginProgressResources'),
  archive('pluginProgressArchive'),
  verifying('pluginProgressVerifying'),
  installing('pluginProgressInstalling'),
  starting('pluginProgressStarting'),
  opening('pluginProgressOpening'),
  reviewing('pluginProgressReviewing'),
  stopping('pluginProgressStopping');

  const PluginStage(this.messageKey);
  final String messageKey;

  static PluginStage? initial(String operation) => switch (operation) {
    'server_plugin_check_update' ||
    'plugin_check_update' ||
    'plugin_install_network' => checking,
    'plugin_install_local' ||
    'plugin_install_selected' ||
    'plugin_install_archive' => reading,
    'plugin_update' || 'plugin_enable' => verifying,
    _ => null,
  };
}

typedef PluginProgress = ({PluginStage stage, int? received, int? total});

PluginProgress parsePluginProgress(
  Map<String, dynamic> frame,
  String operation,
  PluginProgress previous,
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
    PluginStage.archive => maxPluginArchiveBytes,
    PluginStage.manifest => maxPluginManifestBytes,
    PluginStage.source => maxPluginSourceBytes,
    PluginStage.resources => maxPluginResourcesBytes,
    _ => 0,
  };
  final received = frame['received'];
  final total = frame['total'];
  final hasCounts = frame.containsKey('received') || frame.containsKey('total');
  if (frame.length != (hasCounts ? 5 : 3) ||
      stage.index < previous.stage.index ||
      (operation == 'plugin_enable'
          ? stage != PluginStage.verifying && stage != PluginStage.starting
          : stage == PluginStage.starting) ||
      (downloadLimit != 0 &&
          PluginStage.initial(operation) != PluginStage.checking) ||
      ((stage == PluginStage.source || stage == PluginStage.resources) &&
          operation != 'plugin_install_network') ||
      (stage == PluginStage.installing && operation == 'plugin_check_update') ||
      (hasCounts &&
          (received is! int ||
              total is! int ||
              received < 0 ||
              received > total ||
              total <= 0 ||
              total > downloadLimit)) ||
      (stage == previous.stage &&
          previous.total != null &&
          (previous.total != total ||
              received is! int ||
              received < previous.received!))) {
    throw const FormatException('gui_progress_invalid');
  }
  return (stage: stage, received: received as int?, total: total as int?);
}
