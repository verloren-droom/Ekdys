import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';

class AccountDeviceList extends StatefulWidget {
  const AccountDeviceList({
    super.key,
    required this.directory,
    required this.strings,
  });
  final AccountDevices directory;
  final ClientStrings strings;
  @override
  State<AccountDeviceList> createState() => _AccountDeviceListState();
}

class _AccountDeviceListState extends State<AccountDeviceList>
    with WidgetsBindingObserver {
  bool _viewing = false;

  void _updateViewer(AppLifecycleState? state) {
    final visible =
        state == null ||
        state == AppLifecycleState.resumed ||
        state == AppLifecycleState.inactive;
    if (_viewing == visible) return;
    _viewing = visible;
    if (visible) {
      widget.directory.enter();
    } else {
      widget.directory.leave();
    }
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _updateViewer(WidgetsBinding.instance.lifecycleState);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) =>
      _updateViewer(state);

  @override
  void didUpdateWidget(AccountDeviceList oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (_viewing && widget.directory != oldWidget.directory) {
      oldWidget.directory.leave();
      widget.directory.enter();
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    if (_viewing) widget.directory.leave();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.directory,
    builder: (context, _) {
      final d = widget.directory, s = widget.strings, theme = Theme.of(context);
      final devices = d.devices;
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(s.myDevices, style: theme.textTheme.titleMedium),
              ),
              if (!d.unavailable)
                IconButton(
                  tooltip: s.refreshDevices,
                  onPressed: d.syncing ? null : d.refresh,
                  icon: const Icon(Icons.refresh),
                ),
            ],
          ),
          if (d.connectionFailed ||
              (d.connectionAvailable && devices.isNotEmpty))
            Padding(
              padding: const EdgeInsets.only(top: 12),
              child: Semantics(
                liveRegion: d.connectionFailed,
                child: Text(
                  d.connectionFailed
                      ? s.deviceConnectionFailed
                      : s.deviceConnectionDetail,
                  style: theme.textTheme.bodySmall?.copyWith(
                    color: theme.colorScheme.onSurfaceVariant,
                  ),
                ),
              ),
            ),
          if (d.unavailable || d.failed || !d.received || devices.isEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 12),
              child: Text(
                d.unavailable
                    ? s.devicesUnavailable
                    : d.failed || d.preferenceFailed
                    ? s.devicesSyncFailed
                    : !d.received
                    ? s.devicesLoading
                    : s.devicesEmpty,
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: theme.colorScheme.onSurfaceVariant,
                ),
              ),
            )
          else
            LayoutBuilder(
              builder: (context, box) {
                final columns =
                    box.maxWidth >= 560 &&
                        MediaQuery.textScalerOf(context).scale(16) <= 24
                    ? 2
                    : 1;
                final labels = <String, int>{};
                for (final device in devices) {
                  labels.update(
                    device.platform,
                    (n) => n + 1,
                    ifAbsent: () => 1,
                  );
                }
                return Padding(
                  padding: const EdgeInsets.only(top: 12),
                  child: Wrap(
                    spacing: 10,
                    runSpacing: 8,
                    children: [
                      for (final device in devices)
                        SizedBox(
                          width: (box.maxWidth - 10 * (columns - 1)) / columns,
                          child: _AccountDeviceCard(
                            device: device,
                            showId: labels[device.platform]! > 1,
                            directory: d,
                            strings: s,
                          ),
                        ),
                    ],
                  ),
                );
              },
            ),
        ],
      );
    },
  );
}

class _AccountDeviceCard extends StatelessWidget {
  const _AccountDeviceCard({
    required this.device,
    required this.showId,
    required this.directory,
    required this.strings,
  });

  final AccountDevice device;
  final bool showId;
  final AccountDevices directory;
  final ClientStrings strings;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final connection = directory.connection;
    final active = connection?.device.id == device.id ? connection : null;
    final canAct = directory.canActOnConnection;
    final name = switch (device.platform) {
      'macos' => 'macOS',
      'ios' => 'iOS',
      'android' => 'Android',
      'windows' => 'Windows',
      _ => 'Linux',
    };
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.surfaceContainerLow,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 14, vertical: 12),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          children: [
            Row(
              children: [
                Icon(
                  switch (device.platform) {
                    'android' || 'ios' => Icons.smartphone_outlined,
                    _ => Icons.computer_outlined,
                  },
                  color: colors.primary,
                  size: 22,
                ),
                const SizedBox(width: 12),
                Expanded(
                  child: Column(
                    crossAxisAlignment: CrossAxisAlignment.start,
                    children: [
                      Text(name, style: theme.textTheme.titleSmall),
                      if (showId)
                        Text(
                          device.id.substring(0, 8),
                          style: theme.textTheme.labelSmall?.copyWith(
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                    ],
                  ),
                ),
                if (directory.connectionAvailable && connection == null)
                  IconButton(
                    key: ValueKey('invite-device-${device.id}'),
                    tooltip: [
                      strings.deviceConnectionInvite,
                      name,
                      if (showId) device.id.substring(0, 8),
                    ].join(' · '),
                    onPressed: canAct ? () => directory.invite(device) : null,
                    icon: const Icon(Icons.link),
                  ),
              ],
            ),
            if (active != null) ...[
              const SizedBox(height: 8),
              Semantics(
                liveRegion: true,
                child: Text(
                  active.confirmed
                      ? strings.deviceConnectionConfirmed
                      : active.incoming
                      ? strings.deviceConnectionIncoming
                      : strings.deviceConnectionPending,
                  style: theme.textTheme.bodyMedium,
                ),
              ),
              Wrap(
                spacing: 8,
                children: [
                  if (active.incoming && !active.confirmed)
                    FilledButton(
                      onPressed: canAct
                          ? () => directory.respond(active, accept: true)
                          : null,
                      child: Text(strings.deviceConnectionConfirm),
                    ),
                  TextButton(
                    onPressed: canAct
                        ? () => directory.respond(active, accept: false)
                        : null,
                    child: Text(
                      active.confirmed
                          ? strings.deviceConnectionEnd
                          : active.incoming
                          ? strings.deviceConnectionDecline
                          : strings.deviceConnectionCancel,
                    ),
                  ),
                ],
              ),
            ],
          ],
        ),
      ),
    );
  }
}
