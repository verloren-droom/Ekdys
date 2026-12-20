import 'package:material_ui/material_ui.dart';

import '../../platform/launch_at_login.dart';
import '../../strings.dart';
import 'settings_row.dart';

class LaunchAtLoginRow extends StatefulWidget {
  const LaunchAtLoginRow({super.key, required this.strings});

  final ClientStrings strings;

  @override
  State<LaunchAtLoginRow> createState() => _LaunchAtLoginRowState();
}

class _LaunchAtLoginRowState extends State<LaunchAtLoginRow> {
  static const _login = LaunchAtLogin();

  late final AppLifecycleListener _lifecycle;
  LaunchAtLoginStatus? _status;
  bool _busy = false;
  bool _saveFailed = false;
  bool _refreshPending = false;

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(onResume: _refresh);
    _refresh();
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    super.dispose();
  }

  void _refresh() {
    if (_busy) {
      _refreshPending = true;
      return;
    }
    _update();
  }

  Future<void> _update([bool? enabled]) async {
    if (_busy) return;
    setState(() => _busy = true);
    var result = enabled == null
        ? (status: await _login.read(), failed: false)
        : await _login.setEnabled(enabled);
    while (mounted && _refreshPending) {
      _refreshPending = false;
      result = (status: await _login.read(), failed: false);
    }
    if (!mounted) return;
    setState(() {
      _status = result.status;
      _saveFailed = result.failed;
      _busy = false;
    });
  }

  @override
  Widget build(BuildContext context) {
    final strings = widget.strings;
    final status = _status;
    if (status == null || status == LaunchAtLoginStatus.unsupported) {
      return const SizedBox.shrink();
    }
    final detail = switch (status) {
      LaunchAtLoginStatus.conflict => strings.launchAtLoginConflict,
      LaunchAtLoginStatus.temporaryLocation =>
        strings.launchAtLoginTemporaryLocation,
      LaunchAtLoginStatus.unavailable => strings.launchAtLoginUnavailable,
      _ when _saveFailed => strings.launchAtLoginSaveFailed,
      LaunchAtLoginStatus.notFound => strings.launchAtLoginNotFound,
      LaunchAtLoginStatus.approvalRequired => strings.launchAtLoginApproval,
      _ => null,
    };
    return SettingsSwitchRow(
      switchKey: const ValueKey('settings-launch-at-login'),
      icon: Icons.power_settings_new_rounded,
      label: strings.launchAtLogin,
      help: strings.launchAtLoginDescription,
      helpDetail: detail,
      helpNeedsAttention:
          detail != null &&
          (status != LaunchAtLoginStatus.notFound || _saveFailed),
      value: status.active,
      onChanged: status.editable && !_busy ? _update : null,
    );
  }
}
