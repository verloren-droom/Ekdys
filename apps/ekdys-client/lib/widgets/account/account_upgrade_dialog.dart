import 'package:material_ui/material_ui.dart';

import '../../strings.dart';

Future<bool?> showMacOSAccountUpgrade(
  BuildContext context,
  ClientStrings strings,
  String origin,
) => showDialog<bool>(
  context: context,
  builder: (dialog) => AlertDialog(
    scrollable: true,
    icon: const Icon(Icons.lock_outline),
    title: Text(strings.accountUpgradeTitle),
    content: SizedBox(
      width: 420,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        crossAxisAlignment: CrossAxisAlignment.start,
        spacing: 12,
        children: [
          Text(strings.accountUpgradeMessage),
          Text(
            origin,
            textDirection: TextDirection.ltr,
            style: Theme.of(dialog).textTheme.labelLarge,
          ),
        ],
      ),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(dialog, false),
        child: Text(strings.accountUpgradeLater),
      ),
      FilledButton(
        onPressed: () => Navigator.pop(dialog, true),
        child: Text(strings.accountUpgradeContinue),
      ),
    ],
  ),
);
