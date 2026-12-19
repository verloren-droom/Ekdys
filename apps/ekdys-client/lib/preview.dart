import 'dart:async';
import 'dart:io';
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import 'bridge/cli_connection.dart';
import 'bridge/client_bridge.dart';
import 'bridge/frames.dart';
import 'bridge/plugin_progress.dart';
import 'strings.dart';
import 'theme/theme.dart';
import 'widgets/server/server_plugin_administration.dart';
import 'widgets/workspace/plugin_workspace.dart';

Stream<PreviewPackage?> previewPackages(FrameReader reader) async* {
  while (true) {
    final header = await reader.readBytes(12, allowEnd: true);
    if (header.isEmpty) return;
    final lengths = ByteData.sublistView(header);
    final manifest = lengths.getUint32(0);
    final source = lengths.getUint32(4);
    final resources = lengths.getUint32(8);
    if (manifest == 0 && source == 0 && resources == 0) {
      yield null;
      continue;
    }
    if (manifest < 1 ||
        manifest > maxPluginManifestBytes ||
        source < 1 ||
        source > maxPluginSourceBytes ||
        resources > maxPluginResourcesBytes) {
      throw const FormatException('gui_package_size');
    }
    yield (
      manifest: await reader.readBytes(manifest),
      source: await reader.readBytes(source),
      resources: await reader.readBytes(resources),
    );
  }
}

Future<void> runPluginPreview(CliConnection runtime) async {
  final bridge = ClientBridge(connection: runtime);
  final builds = ValueNotifier<({PreviewPackage? package})?>(null);
  final reader = FrameReader(stdin);
  Completer<bool>? loading;
  void settingsLoaded(bool success) {
    loading?.complete(success);
    loading = null;
  }

  void runtimeChanged() {
    if (runtime.status != RuntimeStatus.ready) {
      settingsLoaded(false);
      unawaited(reader.close());
    }
  }

  var result = 0;
  try {
    await runtime.connect(runtime.executable);
    if (runtime.status != RuntimeStatus.ready) {
      throw CliOperationError(runtime.error ?? 'preview_runtime_unavailable');
    }
    runtime.addListener(runtimeChanged);
    runApp(PluginPreview(bridge, builds, onSettingsLoaded: settingsLoaded));
    await WidgetsBinding.instance.waitUntilFirstFrameRasterized;
    stdout.writeln('ekdys-preview-v2');
    await stdout.flush();
    await for (final package in previewPackages(reader)) {
      if (package != null) {
        final language = ClientStrings.system();
        await bridge.preview(package, reset: false, locale: language.localeTag);
        if (bridge.error != null) stderr.writeln(bridge.error);
      }
      builds.value = (package: package);
      var accepted =
          package != null &&
          (bridge.view != null || bridge.administration != null) &&
          bridge.error == null;
      if (accepted && bridge.administration != null) {
        loading = Completer<bool>();
        accepted = await loading!.future;
        if (!accepted) stderr.writeln('management_plugin_response_invalid');
      }
      if (WidgetsBinding.instance.framesEnabled) {
        await WidgetsBinding.instance.endOfFrame;
      }
      stdout.writeln(accepted ? 'preview-ready' : 'preview-error');
      await stdout.flush();
    }
    if (runtime.status != RuntimeStatus.ready) {
      throw CliOperationError(runtime.error ?? 'preview_runtime_unavailable');
    }
  } on CliOperationError catch (error) {
    stderr.writeln(error.code);
    result = 1;
  } catch (_) {
    stderr.writeln('preview_channel_failed');
    result = 1;
  } finally {
    runtime.removeListener(runtimeChanged);
    await reader.close();
    await bridge.close();
    bridge.dispose();
    builds.dispose();
  }
  exit(result);
}

class PluginPreview extends StatefulWidget {
  const PluginPreview(
    this.bridge,
    this.builds, {
    super.key,
    this.onSettingsLoaded,
  });
  final ClientBridge bridge;
  final ValueNotifier<({PreviewPackage? package})?> builds;
  final ValueChanged<bool>? onSettingsLoaded;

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
    return MaterialApp(
      locale: strings.selectedLanguage.locale,
      debugShowCheckedModeBanner: false,
      supportedLocales: ClientStrings.supportedLocales,
      localizationsDelegates: GlobalMaterialLocalizations.delegates,
      theme: clientTheme(Brightness.light),
      darkTheme: clientTheme(Brightness.dark),
      home: ListenableBuilder(
        listenable: Listenable.merge([bridge, builds]),
        builder: (context, child) {
          final package = builds.value?.package;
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
                  child: bridge.administration != null
                      ? _SettingsPreview(
                          bridge,
                          strings,
                          bridge.administration!,
                          widget.onSettingsLoaded,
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
