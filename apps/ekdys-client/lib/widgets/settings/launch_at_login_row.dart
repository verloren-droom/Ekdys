import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import 'settings_row.dart';

enum _LaunchAtLoginStatus {
  disabled,
  enabled,
  approvalRequired,
  conflict,
  unsupported,
  unavailable,
  notFound,
  temporaryLocation,
}

class LaunchAtLoginRow extends StatefulWidget {
  const LaunchAtLoginRow({super.key, required this.strings});

  final ClientStrings strings;

  static bool get supported => Platform.isMacOS || Platform.isWindows;

  @override
  State<LaunchAtLoginRow> createState() => _LaunchAtLoginRowState();
}

class _LaunchAtLoginRowState extends State<LaunchAtLoginRow> {
  static const _channel = MethodChannel('app.ekdys/client');

  late final AppLifecycleListener _lifecycle;
  _LaunchAtLoginStatus? _status;
  bool _busy = false;
  bool _saveFailed = false;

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

  Future<_LaunchAtLoginStatus?> _request(String method, [bool? enabled]) async {
    try {
      final value = await _channel.invokeMethod<Object>(method, enabled);
      return _LaunchAtLoginStatus.values
          .where((status) => status.name == value)
          .firstOrNull;
    } on MissingPluginException {
      return _LaunchAtLoginStatus.unsupported;
    } on PlatformException {
      return null;
    }
  }

  Future<_LaunchAtLoginStatus> _read() async =>
      await _request('getLaunchAtLogin') ?? _LaunchAtLoginStatus.unavailable;

  Future<void> _refresh() async {
    if (_busy) return;
    setState(() => _busy = true);
    final status = await _read();
    if (!mounted) return;
    setState(() {
      _status = status;
      _busy = false;
      _saveFailed = false;
    });
  }

  Future<void> _setEnabled(bool enabled) async {
    if (_busy) return;
    setState(() {
      _busy = true;
      _saveFailed = false;
    });
    final result = await _request('setLaunchAtLogin', enabled);
    final status = result ?? await _read();
    if (!mounted) return;
    setState(() {
      _status = status;
      _busy = false;
      _saveFailed =
          result == null ||
          (enabled
              ? status != _LaunchAtLoginStatus.enabled &&
                    status != _LaunchAtLoginStatus.approvalRequired
              : status != _LaunchAtLoginStatus.disabled);
    });
  }

  @override
  Widget build(BuildContext context) {
    final strings = widget.strings;
    final status = _status;
    if (status == _LaunchAtLoginStatus.unsupported) {
      return const SizedBox.shrink();
    }
    final enabled =
        status == _LaunchAtLoginStatus.enabled ||
        status == _LaunchAtLoginStatus.approvalRequired;
    final editable =
        enabled ||
        status == _LaunchAtLoginStatus.disabled ||
        status == _LaunchAtLoginStatus.notFound;
    final detail = switch (status) {
      _LaunchAtLoginStatus.conflict => strings.launchAtLoginConflict,
      _LaunchAtLoginStatus.temporaryLocation =>
        strings.launchAtLoginTemporaryLocation,
      _LaunchAtLoginStatus.unavailable => strings.launchAtLoginUnavailable,
      _ when _saveFailed => strings.launchAtLoginSaveFailed,
      _LaunchAtLoginStatus.notFound => strings.launchAtLoginNotFound,
      _LaunchAtLoginStatus.approvalRequired => strings.launchAtLoginApproval,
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
          (status != _LaunchAtLoginStatus.notFound || _saveFailed),
      value: enabled,
      onChanged: editable && !_busy ? _setEnabled : null,
    );
  }
}
