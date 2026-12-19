import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';

class ServerLogConsole extends StatelessWidget {
  const ServerLogConsole({
    super.key,
    required this.controller,
    required this.page,
    required this.strings,
    required this.compact,
    required this.filtered,
  });

  final ScrollController controller;
  final ServerLogPage? page;
  final ClientStrings strings;
  final bool compact;
  final bool filtered;

  @override
  Widget build(BuildContext context) {
    final entries = page?.entries;
    return Container(
      decoration: BoxDecoration(
        color: const Color(0xff11161d),
        borderRadius: BorderRadius.circular(10),
        border: Border.all(color: const Color(0xff303a47)),
      ),
      clipBehavior: Clip.antiAlias,
      child: entries == null
          ? null
          : entries.isEmpty
          ? Center(
              child: Text(
                filtered ? strings.logEmpty : strings.emptyManagementList,
                style: const TextStyle(color: Color(0xffb5c2d4)),
              ),
            )
          : SelectionArea(
              child: ListView.builder(
                controller: controller,
                padding: const EdgeInsets.symmetric(vertical: 10),
                itemCount: entries.length,
                itemBuilder: (_, index) => _LogLine(
                  entry: entries[index],
                  strings: strings,
                  compact: compact,
                ),
              ),
            ),
    );
  }
}

class _LogLine extends StatelessWidget {
  const _LogLine({
    required this.entry,
    required this.strings,
    required this.compact,
  });

  final ServerLogEntry entry;
  final ClientStrings strings;
  final bool compact;

  @override
  Widget build(BuildContext context) {
    const muted = Color(0xff98aabe);
    final (level, color) = switch (entry.level) {
      ServerLogLevel.info => ('INFO ', const Color(0xff6bd9b2)),
      ServerLogLevel.warn => ('WARN ', const Color(0xffffc870)),
      ServerLogLevel.error => ('ERROR', const Color(0xffff898e)),
    };
    final time = entry.time?.toIso8601String().replaceFirst('T', ' ') ?? '—';
    final label = entry.action
        .split('.')
        .map(strings.serverLogAction)
        .join(' · ');
    final source = '[${entry.source}]';
    final result = strings.serverLogResult(entry.result);
    final generation = strings.logGeneration(entry.generation);
    final style = TextStyle(
      fontFamily: 'monospace',
      fontFamilyFallback: [?Theme.of(context).textTheme.bodyMedium?.fontFamily],
      fontSize: compact ? 12 : 13,
      height: 1.65,
      color: const Color(0xffe1e8ef),
    );
    return Container(
      padding: EdgeInsets.symmetric(
        horizontal: compact ? 10 : 16,
        vertical: compact ? 6 : 4,
      ),
      color: entry.level == ServerLogLevel.info
          ? null
          : color.withValues(alpha: 0.055),
      child: Text.rich(
        TextSpan(
          children: [
            TextSpan(
              text: time,
              style: const TextStyle(color: muted),
            ),
            TextSpan(
              text: '  $level',
              style: TextStyle(color: color, fontWeight: FontWeight.bold),
            ),
            TextSpan(
              text: compact
                  ? '\n$source '
                  : '  ${source.padRight('[management]'.length)} ',
              style: const TextStyle(color: Color(0xff86c6fa)),
            ),
            TextSpan(text: label),
            TextSpan(
              text: '  $result',
              style: TextStyle(color: color),
            ),
            TextSpan(
              text: '  $generation  #${entry.id}',
              style: const TextStyle(color: muted),
            ),
            if (entry.code case final code?)
              TextSpan(
                text: '${compact ? '\n' : '  '}$code',
                style: TextStyle(color: color),
              ),
          ],
        ),
        style: style,
      ),
    );
  }
}
