import 'package:flutter/foundation.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_progress.dart';
import '../../strings.dart';

class PluginProgressIndicator extends StatelessWidget {
  const PluginProgressIndicator({
    super.key,
    required this.progress,
    required this.initial,
    required this.strings,
  });
  const PluginProgressIndicator.stage({
    super.key,
    required this.initial,
    required this.strings,
  }) : progress = null;
  final ValueListenable<PluginProgress?>? progress;
  final PluginStage initial;
  final ClientStrings strings;

  @override
  Widget build(BuildContext context) {
    final updates = progress;
    return updates == null
        ? _indicator(context, null)
        : ValueListenableBuilder(
            valueListenable: updates,
            builder: (context, current, _) => _indicator(context, current),
          );
  }

  Widget _indicator(BuildContext context, PluginProgress? current) {
    final stage = current?.stage ?? initial;
    final label = strings.pluginProgressLabel(stage);
    final received = current?.received, total = current?.total;
    final fraction = received != null && total != null
        ? received / total
        : null;
    final style = Theme.of(context).textTheme.bodySmall;
    if (initial == PluginStage.reading && fraction == null) {
      return Padding(
        padding: const EdgeInsets.symmetric(vertical: 8),
        child: Semantics(liveRegion: true, child: Text(label, style: style)),
      );
    }
    return Padding(
      padding: const EdgeInsets.symmetric(vertical: 8),
      child: Semantics(
        liveRegion: true,
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 6,
          children: [
            Row(
              children: [
                Expanded(child: Text(label, style: style)),
                if (received != null && total != null)
                  Text(
                    '${received * 100 ~/ total}%',
                    style: Theme.of(context).textTheme.labelMedium,
                  ),
              ],
            ),
            LinearProgressIndicator(value: fraction, semanticsLabel: label),
            if (received != null && total != null)
              Text(
                '${strings.storageSize(received)} / ${strings.storageSize(total)}',
                style: style,
              ),
          ],
        ),
      ),
    );
  }
}
