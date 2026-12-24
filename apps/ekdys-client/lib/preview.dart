import 'package:material_ui/material_ui.dart';

import 'bridge/client_bridge.dart';
import 'bridge/preview_session.dart';
import 'strings.dart';
import 'theme/client_material_app.dart';
import 'widgets/server/server_plugin_administration.dart';
import 'widgets/workspace/plugin_workspace.dart';

Future<int> runPluginPreview(PreviewSession session) => session.run(
  showWindow: () async {
    runApp(
      PluginPreview(
        session.bridge,
        session.builds,
        onSettingsLoaded: session.settingsLoaded,
      ),
    );
    await WidgetsBinding.instance.waitUntilFirstFrameRasterized;
  },
  endOfFrame: () async {
    if (WidgetsBinding.instance.framesEnabled) {
      await WidgetsBinding.instance.endOfFrame;
    }
  },
  locale: () => ClientStrings.system().localeTag,
);

class PluginPreview extends StatefulWidget {
  const PluginPreview(
    this.bridge,
    this.builds, {
    super.key,
    this.onSettingsLoaded,
  });
  final ClientBridge bridge;
  final ValueNotifier<({PreviewPackage? package})?> builds;
  final void Function(int, bool)? onSettingsLoaded;

  @override
  State<PluginPreview> createState() => _PluginPreviewState();
}

class _PluginPreviewState extends State<PluginPreview>
    with WidgetsBindingObserver {
  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeLocales(List<Locale>? locales) => setState(() {});

  @override
  Widget build(BuildContext context) {
    final strings = ClientStrings.system();
    final bridge = widget.bridge;
    final builds = widget.builds;
    return ClientMaterialApp(
      locale: strings.selectedLanguage.locale,
      home: ListenableBuilder(
        listenable: Listenable.merge([bridge, builds]),
        builder: (context, child) {
          final package = builds.value?.package;
          final settings = bridge.administration;
          final error = builds.value != null && package == null
              ? strings.previewBuildFailed
              : bridge.error;
          return Scaffold(
            appBar: AppBar(
              title: Text(
                bridge.plugin.isEmpty ? strings.pluginPreview : bridge.plugin,
              ),
              actions: [
                IconButton(
                  tooltip: strings.previewReset,
                  icon: const Icon(Icons.restart_alt),
                  onPressed: package == null || bridge.busy
                      ? null
                      : () => bridge.preview(
                          package,
                          reset: true,
                          locale: strings.localeTag,
                        ),
                ),
              ],
            ),
            body: Column(
              children: [
                if (error != null)
                  Padding(
                    padding: const EdgeInsets.all(12),
                    child: Text(
                      error,
                      style: TextStyle(
                        color: Theme.of(context).colorScheme.error,
                      ),
                    ),
                  ),
                Expanded(
                  key: ValueKey(bridge.widgetGeneration),
                  child: settings != null
                      ? _SettingsPreview(
                          bridge,
                          strings,
                          settings,
                          (success) => widget.onSettingsLoaded?.call(
                            settings.id,
                            success,
                          ),
                        )
                      : bridge.view != null
                      ? PluginWorkspace(bridge: bridge, strings: strings)
                      : builds.value == null
                      ? const Center(child: CircularProgressIndicator())
                      : const SizedBox.shrink(),
                ),
              ],
            ),
          );
        },
      ),
    );
  }
}

class _SettingsPreview extends StatefulWidget {
  const _SettingsPreview(
    this.bridge,
    this.strings,
    this.settings,
    this.onLoaded,
  );
  final ClientBridge bridge;
  final ClientStrings strings;
  final PreviewAdministration settings;
  final ValueChanged<bool>? onLoaded;

  @override
  State<_SettingsPreview> createState() => _SettingsPreviewState();
}

class _SettingsPreviewState extends State<_SettingsPreview> {
  String? _section;
  bool _details = false;

  @override
  void didUpdateWidget(_SettingsPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.settings.id != oldWidget.settings.id) _details = false;
  }

  @override
  Widget build(BuildContext context) {
    final bridge = widget.bridge;
    final settings = widget.settings;
    return SingleChildScrollView(
      padding: const EdgeInsets.all(20),
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          if (_details)
            BackButton(onPressed: () => setState(() => _details = false)),
          ServerPluginAdministration(
            key: ValueKey(settings.id),
            strings: widget.strings,
            busy: bridge.busy,
            allowImport: false,
            current: () => bridge.administration?.id == settings.id,
            command: (command) async =>
                command['operation'] == 'describe' &&
                    command['locale'] == settings.locale
                ? settings.description
                : bridge.previewCommand(settings.id, command),
            initialSection: _section,
            onLoaded: widget.onLoaded,
            onSection: (section) => _section = section,
            showDetails: _details,
            onOpenDetails: () => setState(() => _details = true),
          ),
        ],
      ),
    );
  }
}
