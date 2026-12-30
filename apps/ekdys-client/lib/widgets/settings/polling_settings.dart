import 'package:flutter/foundation.dart' show mapEquals;
import 'package:material_ui/material_ui.dart';

import '../../polling.dart';
import '../../presentation_preferences.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../help_label.dart';
import 'settings_action_button.dart';
import 'settings_row.dart';

class PollingSettingsRow extends StatelessWidget {
  const PollingSettingsRow({
    super.key,
    required this.strings,
    required this.preferences,
  });

  final ClientStrings strings;
  final PresentationPreferences preferences;

  @override
  Widget build(BuildContext context) => SettingsRow(
    icon: Icons.sync_rounded,
    label: Text(strings.syncIntervals),
    control: SettingsActionButton(
      key: const ValueKey('sync-intervals'),
      label: preferences.polling.overrides.isEmpty
          ? strings.syncAutomatic
          : strings.syncCustom,
      tooltip: strings.syncIntervals,
      icon: const Icon(Icons.tune_rounded, size: 18),
      onPressed: preferences.busy
          ? null
          : () => showDialog<void>(
              context: context,
              builder: (_) =>
                  _Editor(strings: strings, preferences: preferences),
            ),
    ),
  );
}

class _Editor extends StatefulWidget {
  const _Editor({required this.strings, required this.preferences});

  final ClientStrings strings;
  final PresentationPreferences preferences;

  @override
  State<_Editor> createState() => _EditorState();
}

class _EditorState extends State<_Editor> {
  late final _fields = {
    for (final period in PollPeriod.values)
      period: TextEditingController(
        text: widget.preferences.polling.overrides[period]?.toString(),
      ),
  };
  bool _saving = false;

  @override
  void dispose() {
    for (final field in _fields.values) {
      field.dispose();
    }
    super.dispose();
  }

  Future<void> _save(Map<PollPeriod, int> overrides) async {
    if (_saving || widget.preferences.busy) return;
    setState(() => _saving = true);
    final s = widget.strings;
    try {
      await widget.preferences.savePolling(PollingSettings(overrides));
      if (mounted && ModalRoute.of(context)?.isCurrent == true) {
        Navigator.pop(context);
      }
    } catch (_) {
      if (mounted && ModalRoute.of(context)?.isCurrent == true) {
        await showClientError(
          context,
          s,
          s.preferenceSaveFailed,
          title: s.syncIntervals,
        );
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  (Map<PollPeriod, int>, Map<PollPeriod, String>) _draft() {
    final s = widget.strings;
    final overrides = <PollPeriod, int>{};
    final errors = <PollPeriod, String>{};
    for (final entry in _fields.entries) {
      final text = entry.value.text.trim();
      if (text.isEmpty) continue;
      final period = entry.key;
      final value = int.tryParse(text, radix: 10);
      if (value == null || !PollPeriod.valid(value)) {
        errors[period] = s.syncIntervalInvalid(PollPeriod.maxSeconds);
      } else if (value < period.minimum(overrides)) {
        errors[period] = s.syncBackgroundMinimum(period.minimum(overrides));
      } else {
        overrides[period] = value;
      }
    }
    return (overrides, errors);
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final (overrides, errors) = _draft();
    final canSave =
        !_saving &&
        errors.isEmpty &&
        !mapEquals(overrides, widget.preferences.polling.overrides);
    return PopScope(
      canPop: !_saving,
      child: AlertDialog(
        title: HelpLabel(
          message: s.syncIntervalGuide,
          child: Text(s.syncIntervals),
        ),
        scrollable: true,
        insetPadding: const EdgeInsets.all(16),
        content: SizedBox(
          width: 400,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            spacing: 16,
            children: [
              for (final period in PollPeriod.values)
                TextField(
                  key: ValueKey('sync-${period.name}'),
                  controller: _fields[period],
                  enabled: !_saving,
                  keyboardType: TextInputType.number,
                  onChanged: (_) => setState(() {}),
                  decoration: InputDecoration(
                    labelText: switch (period) {
                      PollPeriod.workspaceForeground =>
                        s.syncWorkspaceForeground,
                      PollPeriod.workspaceBackground =>
                        s.syncWorkspaceBackground,
                      PollPeriod.approvalForeground => s.syncApprovalForeground,
                      PollPeriod.approvalBackground => s.syncApprovalBackground,
                    },
                    floatingLabelBehavior: FloatingLabelBehavior.always,
                    hintText: s.syncAutomaticSeconds(
                      period.automatic(overrides),
                    ),
                    suffixText: _fields[period]!.text.isEmpty
                        ? null
                        : s.syncSecondsUnit,
                    errorText: errors[period],
                    errorMaxLines: 4,
                  ),
                ),
            ],
          ),
        ),
        actions: [
          TextButton(
            key: const ValueKey('sync-reset'),
            onPressed: _saving || overrides.isEmpty && errors.isEmpty
                ? null
                : () => setState(() {
                    for (final field in _fields.values) {
                      field.clear();
                    }
                  }),
            child: Text(s.syncReset),
          ),
          TextButton(
            onPressed: _saving ? null : () => Navigator.pop(context),
            child: Text(s.cancel),
          ),
          FilledButton(
            key: const ValueKey('sync-save'),
            onPressed: canSave ? () => _save(overrides) : null,
            child: Text(s.save),
          ),
        ],
      ),
    );
  }
}
