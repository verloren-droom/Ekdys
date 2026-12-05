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
    final localStep = initial == PluginStage.reading
        ? switch (stage) {
            PluginStage.reading => 1,
            PluginStage.verifying => 2,
            PluginStage.installing => 3,
            _ => null,
          }
        : null;
    final fraction = received != null && total != null
        ? received / total
        : localStep != null && localStep > 1
        ? (localStep - 1) / 3
        : null;
    final amount = localStep != null
        ? '$localStep / 3'
        : fraction == null
        ? null
        : '${(fraction * 100).floor()}%';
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
                Expanded(
                  child: Text(
                    label,
                    style: Theme.of(context).textTheme.bodySmall,
                  ),
                ),
                if (amount != null)
                  Text(amount, style: Theme.of(context).textTheme.labelSmall),
              ],
            ),
            LinearProgressIndicator(value: fraction, semanticsLabel: label),
          ],
        ),
      ),
    );
  }
}
