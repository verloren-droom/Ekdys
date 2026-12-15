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
  void runtimeChanged() {
    if (runtime.status != RuntimeStatus.ready) unawaited(reader.close());
  }

  var result = 0;
  try {
    await loadClientLanguages();
    await runtime.connect(runtime.executable);
    if (runtime.status != RuntimeStatus.ready) {
      throw CliOperationError(runtime.error ?? 'preview_runtime_unavailable');
    }
    runtime.addListener(runtimeChanged);
    runApp(PluginPreview(bridge, builds));
    await WidgetsBinding.instance.waitUntilFirstFrameRasterized;
    stdout.writeln('ekdys-preview-v1');
    await stdout.flush();
    await for (final package in previewPackages(reader)) {
      if (package != null) {
        await bridge.preview(package, reset: false);
        if (bridge.error != null) stderr.writeln(bridge.error);
      }
      builds.value = (package: package);
      final accepted =
          package != null && bridge.view != null && bridge.error == null;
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

class PluginPreview extends StatelessWidget {
  const PluginPreview(this.bridge, this.builds, {super.key});
  final ClientBridge bridge;
  final ValueNotifier<({PreviewPackage? package})?> builds;

  @override
  Widget build(BuildContext context) {
    return MaterialApp(
      debugShowCheckedModeBanner: false,
      supportedLocales: [
        for (final language in clientLanguages) language.locale,
      ],
      localizationsDelegates: GlobalMaterialLocalizations.delegates,
      theme: clientTheme(Brightness.light),
      darkTheme: clientTheme(Brightness.dark),
      home: ListenableBuilder(
        listenable: Listenable.merge([bridge, builds]),
        builder: (context, child) {
          final strings = ClientStrings.resolve(
            Localizations.localeOf(context),
          );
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
                      : () => bridge.preview(package, reset: true),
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
                  child: bridge.view != null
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
