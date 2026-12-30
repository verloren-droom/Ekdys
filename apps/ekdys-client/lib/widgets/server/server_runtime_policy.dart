import 'package:flutter/foundation.dart' show mapEquals;
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/server_limits.dart';
import '../../strings.dart';
import 'server_policy_editor.dart';

Future<void> editServerRuntimePolicy(
  BuildContext context,
  AccountConnection connection,
  ClientStrings s,
) => editServerPolicy<ServerRuntimePolicy>(
  context,
  connection,
  s,
  request: (management, update) => management.runtimePolicy(update: update),
  editor: _RuntimeDialog.new,
  savedMessage: s.serverRuntimeSaved,
);

class _RuntimeDialog extends ServerPolicyDialog<ServerRuntimePolicy> {
  const _RuntimeDialog(super.strings, super.settings, super.send)
    : super(
        changedCode: 'runtime_policy_changed',
        unknownCode: 'runtime_policy_unknown',
      );

  @override
  ServerPolicyEditor<ServerRuntimePolicy> createState() => _RuntimeEditor();
}

class _RuntimeEditor extends ServerPolicyEditor<ServerRuntimePolicy> {
  late final inputs = {
    for (final field in RuntimeLimit.values)
      field: TextEditingController(text: original.limits[field]?.toString()),
  };
  final conflicts = <RuntimeLimit, int?>{};

  @override
  bool get hasConflicts => conflicts.isNotEmpty;

  @override
  void dispose() {
    for (final input in inputs.values) {
      input.dispose();
    }
    super.dispose();
  }

  void _display(RuntimeLimits values) {
    for (final entry in inputs.entries) {
      entry.value.text = values[entry.key]?.toString() ?? '';
    }
  }

  @override
  String? reconcile(
    ServerRuntimePolicy latest,
    ServerRuntimePolicy draft, {
    required bool unknown,
  }) {
    final s = widget.strings;
    if (latest.scope != original.scope) {
      _display(latest.limits);
      return s.serverNetworkScopeChanged;
    }
    if (latest.revision < original.revision ||
        latest.revision == original.revision &&
            !mapEquals(latest.limits, original.limits)) {
      return null;
    }
    final result = reviewRuntimeChanges(
      original.limits,
      draft.limits,
      latest.limits,
    );
    for (final field in result.conflicts) {
      conflicts[field] = draft.limits[field];
    }
    _display(result.merged);
    if (!unknown) return s.serverNetworkChanged;
    return mapEquals(latest.limits, draft.limits)
        ? s.serverNetworkVerified
        : s.serverNetworkUnknown;
  }

  String _label(RuntimeLimit field) {
    final s = widget.strings;
    return switch (field) {
      RuntimeLimit.workers => s.serverRuntimeWorkers,
      RuntimeLimit.acceptsPerSecond => s.serverRuntimeAccepts,
      RuntimeLimit.loginsPerSecond => s.serverRuntimeLogins,
      RuntimeLimit.messagesPerSecond => s.serverRuntimeMessageRate,
      RuntimeLimit.inboundBytesPerSecond => s.serverRuntimeInboundRate,
      RuntimeLimit.actorQueue => s.serverRuntimeActorQueue,
      RuntimeLimit.outboundQueue => s.serverRuntimeOutboundQueue,
      RuntimeLimit.selectionWorkers => s.serverRuntimeSelectionWorkers,
    };
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final limits = <RuntimeLimit, int>{};
    final invalid = <RuntimeLimit>{};
    for (final MapEntry(key: field, value: input) in inputs.entries) {
      final text = input.text.trim();
      if (text.isEmpty) continue;
      final n = parseServerLimit(text, minimum: field.minimum);
      if (n == null) {
        invalid.add(field);
      } else {
        limits[field] = n;
      }
    }
    final canSave = invalid.isEmpty && !mapEquals(limits, original.limits);
    String automatic(RuntimeLimit field) =>
        s.serverRuntimeAutomatic(original.defaults[field]!);
    Widget input(RuntimeLimit field) => TextField(
      key: ValueKey(field),
      controller: inputs[field],
      enabled: editable,
      keyboardType: TextInputType.number,
      autocorrect: false,
      enableSuggestions: false,
      decoration: InputDecoration(
        labelText: _label(field),
        floatingLabelBehavior: FloatingLabelBehavior.always,
        hintText: automatic(field),
        border: const OutlineInputBorder(),
        errorText: invalid.contains(field)
            ? s.serverRuntimeInvalid(
                minimum: field.minimum,
                maximum: maxServerUint32,
              )
            : null,
        errorMaxLines: 3,
      ),
      onChanged: (_) => setState(() => notice = null),
    );
    final groups = [
      (
        s.serverRuntimeConnections,
        RuntimeLimit.acceptsPerSecond,
        RuntimeLimit.loginsPerSecond,
      ),
      (
        s.serverRuntimeMessages,
        RuntimeLimit.messagesPerSecond,
        RuntimeLimit.inboundBytesPerSecond,
      ),
      (
        s.serverRuntimeQueues,
        RuntimeLimit.actorQueue,
        RuntimeLimit.outboundQueue,
      ),
      (
        s.serverRuntimeCompute,
        RuntimeLimit.workers,
        RuntimeLimit.selectionWorkers,
      ),
    ];
    // Keep the same fields mounted when the dialog reflows. Wrap can also
    // report intrinsic sizes while the dialog measures a resized window.
    const gap = 12.0;
    final fieldWidth = MediaQuery.textScalerOf(context).scale(252);
    return dialog(
      scope: original.scope,
      title: s.serverRuntimePolicy,
      hint: s.serverRuntimeHint,
      width: fieldWidth * 2 + gap,
      update: canSave ? () => original.withLimits(limits) : null,
      fields: [
        if (conflicts.isNotEmpty)
          ServerPolicyConflicts(
            strings: s,
            fields: [
              for (final field in conflicts.keys)
                (
                  label: _label(field),
                  current:
                      original.limits[field]?.toString() ?? automatic(field),
                  edited: conflicts[field]?.toString() ?? automatic(field),
                ),
            ],
            useCurrent: () => setState(conflicts.clear),
            useEdits: () => setState(() {
              for (final entry in conflicts.entries) {
                inputs[entry.key]!.text = entry.value?.toString() ?? '';
              }
              conflicts.clear();
            }),
          ),
        for (final (title, first, second) in groups) ...[
          Text(title, style: Theme.of(context).textTheme.titleSmall),
          Wrap(
            spacing: gap,
            runSpacing: gap,
            children: [
              for (final field in [first, second])
                SizedBox(width: fieldWidth, child: input(field)),
            ],
          ),
        ],
        TextButton(
          onPressed: !editable || limits.isEmpty && invalid.isEmpty
              ? null
              : () => setState(() {
                  _display(const {});
                  notice = null;
                }),
          child: Text(s.serverRuntimeReset),
        ),
      ],
    );
  }
}
