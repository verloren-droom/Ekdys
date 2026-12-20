import 'dart:typed_data';

import 'package:flutter/foundation.dart' show ValueListenable;
import 'package:material_ui/material_ui.dart';
import 'package:url_launcher/url_launcher.dart';

import '../../bridge/cli_connection.dart';
import '../../bridge/plugin_metadata.dart';
import '../../bridge/server_plugin_selection.dart';
import '../../display_text.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../navigation/navigation_entry.dart';
import 'plugin_package_dialogs.dart';

Uri? _repositoryHomepage(String repository) {
  final homepage = repository.split('#').first;
  final uri = Uri.tryParse(homepage);
  return uri != null &&
          uri.scheme == 'https' &&
          uri.host.isNotEmpty &&
          uri.userInfo.isEmpty &&
          !uri.hasPort &&
          !uri.hasQuery &&
          !uri.pathSegments.contains('..') &&
          RegExp(r'^https://[A-Za-z0-9._/-]+$').hasMatch(homepage)
      ? uri
      : null;
}

Future<void> _openRepository(
  BuildContext context,
  ClientStrings strings,
  Uri uri,
) async {
  try {
    if (await launchUrl(uri, mode: LaunchMode.externalApplication)) return;
  } on Exception {
    // Report platform launcher failures in the same notice as a false result.
  }
  if (context.mounted) {
    await showClientError(
      context,
      strings,
      strings.sourceRepositoryOpenFailed,
      title: strings.sourceRepository,
    );
  }
}

Future<void> showPluginAbout(
  BuildContext context, {
  required ClientStrings strings,
  required String name,
  required String iconLabel,
  ValueListenable<Uint8List?>? logo,
  required String version,
  required Future<PluginAbout> details,
  String? sha256,
  ServerAccountPlugin? accountPlugin,
}) => showDialog<void>(
  context: context,
  builder: (context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return AlertDialog(
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 20),
      title: Row(
        spacing: 12,
        children: [
          Expanded(
            child: PluginDialogTitle(
              title: strings.pluginAbout,
              icon: Icons.info_outline,
            ),
          ),
          IconButton(
            key: const ValueKey('plugin-about-close'),
            tooltip: strings.close,
            onPressed: () => Navigator.pop(context),
            icon: const Icon(Icons.close),
          ),
        ],
      ),
      content: SizedBox(
        width: 370,
        child: SingleChildScrollView(
          child: FutureBuilder<PluginAbout>(
            future: details,
            builder: (context, snapshot) {
              final about = snapshot.data;
              if (about == null) {
                return snapshot.hasError
                    ? Text(
                        strings.pluginLibraryError(switch (snapshot.error) {
                          CliOperationError(:final code) => code,
                          _ => 'plugin_library_unavailable',
                        }),
                      )
                    : const LinearProgressIndicator();
              }
              final repository = about.repository;
              final homepage = repository == null
                  ? null
                  : _repositoryHomepage(repository);
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                mainAxisSize: MainAxisSize.min,
                spacing: 12,
                children: [
                  Row(
                    spacing: 12,
                    children: [
                      IconTheme.merge(
                        data: IconThemeData(color: colors.primary),
                        child: NavigationGraphic(
                          id: name,
                          label: iconLabel,
                          logo: logo,
                          size: 24,
                        ),
                      ),
                      Expanded(
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          children: [
                            Text(
                              strings.pluginPackageName,
                              style: theme.textTheme.labelMedium,
                            ),
                            SelectableText(
                              name,
                              style: theme.textTheme.titleSmall,
                            ),
                          ],
                        ),
                      ),
                    ],
                  ),
                  if (about.description case final description?)
                    SelectableText(visibleManifestText(description)),
                  const Divider(height: 1),
                  for (final (label, value) in [
                    (strings.pluginVersion, displayVersion(version)),
                    if (about.author case final author?)
                      (strings.pluginAuthor, author),
                  ])
                    Row(
                      children: [
                        Expanded(
                          child: Text(
                            label,
                            style: theme.textTheme.labelMedium,
                          ),
                        ),
                        Flexible(
                          child: SelectableText(
                            value,
                            textAlign: TextAlign.end,
                          ),
                        ),
                      ],
                    ),
                  if (homepage != null)
                    Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      spacing: 2,
                      children: [
                        Text(
                          strings.sourceRepository,
                          style: theme.textTheme.labelMedium,
                        ),
                        Align(
                          alignment: AlignmentDirectional.centerStart,
                          child: Semantics(
                            link: true,
                            child: TextButton(
                              key: const ValueKey('plugin-repository-link'),
                              style: TextButton.styleFrom(
                                alignment: AlignmentDirectional.centerStart,
                                minimumSize: const Size(0, 32),
                                padding: const EdgeInsets.symmetric(
                                  vertical: 4,
                                ),
                              ),
                              onPressed: () =>
                                  _openRepository(context, strings, homepage),
                              child: Text(
                                homepage.toString(),
                                style: const TextStyle(
                                  decoration: TextDecoration.underline,
                                ),
                              ),
                            ),
                          ),
                        ),
                      ],
                    ),
                  if (sha256 != null)
                    ExpansionTile(
                      tilePadding: EdgeInsets.zero,
                      title: const Text('SHA-256'),
                      children: [
                        SelectableText(
                          sha256,
                          style: theme.textTheme.bodySmall,
                        ),
                      ],
                    ),
                  if (accountPlugin case final binding?)
                    ExpansionTile(
                      tilePadding: EdgeInsets.zero,
                      title: Text(strings.serverPluginClientBinding),
                      children: [
                        Text(
                          '${strings.serverPluginClientAction} · ${binding.action}',
                        ),
                        SelectableText(
                          binding.sha256,
                          style: theme.textTheme.bodySmall,
                        ),
                      ],
                    ),
                ],
              );
            },
          ),
        ),
      ),
    );
  },
);
