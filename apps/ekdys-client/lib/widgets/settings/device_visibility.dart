import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../client_notice.dart';
import 'settings_row.dart';

class DeviceVisibility extends StatefulWidget {
  const DeviceVisibility({
    super.key,
    required this.directory,
    required this.strings,
  });
  final AccountDevices directory;
  final ClientStrings strings;
  @override
  State<DeviceVisibility> createState() => _DeviceVisibilityState();
}

class _DeviceVisibilityState extends State<DeviceVisibility> {
  @override
  void initState() {
    super.initState();
    unawaited(widget.directory.load());
  }

  @override
  void didUpdateWidget(DeviceVisibility oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.directory != oldWidget.directory) {
      unawaited(widget.directory.load());
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.directory,
    builder: (context, _) {
      final d = widget.directory, s = widget.strings;
      Future<void> change(Future<void> Function() update) async {
        try {
          await update();
        } catch (_) {
          if (context.mounted) {
            await showClientError(context, s, s.devicePreferenceFailed);
          }
        }
      }

      if (d.preferenceFailed) {
        return ListTile(
          contentPadding: EdgeInsets.zero,
          leading: const Icon(Icons.visibility_off_outlined),
          title: Text(s.hideThisDevice),
          subtitle: Text(s.devicePreferenceFailed),
          trailing: IconButton(
            tooltip: s.retryManagement,
            onPressed: d.saving ? null : () => change(d.retryPreference),
            icon: const Icon(Icons.refresh),
          ),
        );
      }
      return SettingsSwitchRow(
        switchKey: const ValueKey('hide-this-device'),
        icon: Icons.visibility_off_outlined,
        label: s.hideThisDevice,
        help: s.hiddenDeviceDetail,
        value: d.hidden,
        onChanged: !d.loaded || d.saving
            ? null
            : (value) => change(() => d.setHidden(value)),
      );
    },
  );
}
