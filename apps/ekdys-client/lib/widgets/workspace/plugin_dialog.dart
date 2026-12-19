import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';
import '../overflow_label.dart';
import '../settings/settings_row.dart';
import 'plugin_avatar.dart';
import 'plugin_input_formatter.dart';

/// Renders the current plugin snapshot inside its workspace.
class PluginDialogPanel extends StatefulWidget {
  const PluginDialogPanel({
    super.key,
    required this.view,
    required this.localization,
    required this.busy,
    required this.closeLabel,
    required this.splitWidth,
    required this.onClose,
    required this.onSelect,
    required this.onSubmit,
    required this.onAction,
    required this.onSetting,
    required this.onEntryAction,
    required this.accountAvatar,
  });

  final PluginView view;
  final PluginLocalization? localization;
  final bool busy;
  final String closeLabel;
  final double splitWidth;
  final VoidCallback onClose;
  final ValueChanged<String> onSelect;
  final Future<bool> Function(String) onSubmit;
  final ValueChanged<PluginAction> onAction;
  final void Function(PluginSetting, bool) onSetting;
  final void Function(String, String) onEntryAction;
  final ImageProvider? Function(String?) accountAvatar;

  @override
  State<PluginDialogPanel> createState() => _PluginDialogPanelState();
}

class _PluginDialogPanelState extends State<PluginDialogPanel> {
  final _draft = TextEditingController();
  final _filter = TextEditingController();
  late final _formatter = PluginInputFormatter(() => widget.view.input!);

  @override
  void dispose() {
    _filter.dispose();
    _draft.dispose();
    super.dispose();
  }

  String _label(String id, String fallback) =>
      widget.localization?.labels[id] ?? fallback;

  bool _canSubmit(TextEditingValue draft) =>
      !widget.busy &&
      !widget.view.dialog!.blocked &&
      draft.composing.isCollapsed &&
      widget.view.input!.accepts(draft.text);

  Future<void> _submit() async {
    final draft = _draft.value;
    if (!_canSubmit(draft)) return;
    await widget.onSubmit(draft.text);
  }

  Widget _formBody(BuildContext context) {
    final view = widget.view;
    final dialog = view.dialog!;
    final navigation = view.navigation!;
    final input = view.input!;
    final picker = dialog.picker;
    final typography = Theme.of(context).textTheme;
    final note = widget.localization?.text ?? view.text;
    final entries = view.items;
    bool result(PluginPageEntry entry) =>
        entry.detail != null ||
        entry.group ||
        navigation.accountIds.containsKey(entry.id) ||
        navigation.entryActions.any(
          (action) => action.items.contains(entry.id),
        );
    final choices = navigation.items.where((entry) => !result(entry));
    final rows = navigation.items.where(result);
    final section = widget.localization?.navigationLabel ?? navigation.label;
    final empty =
        widget.localization?.navigationEmptyText ?? navigation.emptyText;

    final secondaryActions = [
      for (final action in view.actions)
        if (action.id != dialog.closeAction)
          Align(
            alignment: AlignmentDirectional.centerEnd,
            child: TextButton(
              onPressed: widget.busy ? null : () => widget.onAction(action),
              child: Text(_label('action.${action.id}', action.label)),
            ),
          ),
    ];
    final submit = ValueListenableBuilder(
      valueListenable: _draft,
      builder: (context, draft, _) => FilledButton(
        key: const ValueKey('plugin-dialog-submit'),
        onPressed: _canSubmit(draft) ? _submit : null,
        child: OverflowLabel(_label('dialog.submit', dialog.submitLabel!)),
      ),
    );
    final field = TextField(
      key: const ValueKey('plugin-dialog-input'),
      controller: _draft,
      inputFormatters: [_formatter],
      onEditingComplete: () {},
      onSubmitted: (_) => _submit(),
      decoration: InputDecoration(
        labelText: _label('input', input.label),
        border: const OutlineInputBorder(),
        isDense: true,
      ),
    );

    return picker == null
        ? Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 16,
            children: [
              LayoutBuilder(
                builder: (context, constraints) => constraints.maxWidth < 220
                    ? Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        spacing: 8,
                        children: [field, submit],
                      )
                    : Row(
                        spacing: 8,
                        children: [
                          Expanded(child: field),
                          ConstrainedBox(
                            constraints: BoxConstraints(
                              maxWidth: constraints.maxWidth * 0.38,
                            ),
                            child: submit,
                          ),
                        ],
                      ),
              ),
              if (choices.isNotEmpty)
                Wrap(
                  spacing: 8,
                  runSpacing: 4,
                  children: [
                    for (final entry in choices)
                      ChoiceChip(
                        key: ValueKey('plugin-dialog-entry-${entry.id}'),
                        label: Text(_label('entry.${entry.id}', entry.label)),
                        selected: entry.id == navigation.selected,
                        onSelected: widget.busy
                            ? null
                            : (selected) {
                                if (selected) widget.onSelect(entry.id);
                              },
                      ),
                  ],
                ),
              if (rows.isNotEmpty) ...[
                if (choices.isEmpty)
                  Text(section, style: typography.labelLarge),
                for (final entry in rows)
                  _resultRow(context, navigation, entry),
              ],
              if (note.isNotEmpty)
                Text(
                  note,
                  style: typography.bodyMedium?.copyWith(
                    color: Theme.of(context).colorScheme.onSurfaceVariant,
                  ),
                )
              else if (entries.isEmpty &&
                  navigation.items.isEmpty &&
                  dialog.submitLabel == null)
                Text(empty),
              for (final item in entries) Text(item.text!),
              ...secondaryActions,
            ],
          )
        : LayoutBuilder(
            builder: (context, bounds) {
              final candidates = Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 12,
                children: [
                  Text(section, style: typography.labelLarge),
                  TextField(
                    key: const ValueKey('plugin-dialog-filter'),
                    controller: _filter,
                    inputFormatters: [LengthLimitingTextInputFormatter(128)],
                    decoration: InputDecoration(
                      labelText: _label('dialog.filter', picker.filterLabel),
                      prefixIcon: const Icon(Icons.search, size: 18),
                      isDense: true,
                      border: const OutlineInputBorder(),
                    ),
                  ),
                  ValueListenableBuilder(
                    valueListenable: _filter,
                    builder: (context, filter, _) {
                      final query = filter.text.trim().toLowerCase();
                      final matching = navigation.items
                          .where(
                            (entry) => _label(
                              'entry.${entry.id}',
                              entry.label,
                            ).toLowerCase().contains(query),
                          )
                          .toList();
                      if (matching.isEmpty) return Text(empty);
                      return Column(
                        children: [
                          for (final entry in matching)
                            ListTile(
                              key: ValueKey('plugin-dialog-entry-${entry.id}'),
                              title: OverflowLabel(
                                _label('entry.${entry.id}', entry.label),
                              ),
                              selected: picker.selected.containsKey(entry.id),
                              trailing: picker.selected.containsKey(entry.id)
                                  ? const Icon(Icons.check, size: 18)
                                  : null,
                              onTap: widget.busy
                                  ? null
                                  : () => widget.onSelect(entry.id),
                            ),
                        ],
                      );
                    },
                  ),
                  ...secondaryActions,
                ],
              );
              final details = Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 12,
                children: [
                  field,
                  Text(
                    _label('dialog.selection', picker.selectionLabel),
                    style: typography.labelLarge,
                  ),
                  for (final entry in picker.selected.values)
                    Text(_label('entry.${entry.id}', entry.label)),
                  if (note.isNotEmpty) Text(note),
                  Align(
                    alignment: AlignmentDirectional.centerEnd,
                    child: submit,
                  ),
                ],
              );
              return bounds.maxWidth < 490
                  ? Column(
                      spacing: 16,
                      children: [candidates, const Divider(), details],
                    )
                  : Row(
                      spacing: 20,
                      crossAxisAlignment: CrossAxisAlignment.start,
                      children: [
                        Expanded(child: candidates),
                        Expanded(child: details),
                      ],
                    );
            },
          );
  }

  Widget _resultRow(
    BuildContext context,
    PluginWorkspaceNavigation navigation,
    PluginPageEntry entry,
  ) {
    final theme = Theme.of(context);
    final title = _label('entry.${entry.id}', entry.label);
    final identity = navigation.accountIds[entry.id];
    final actions = navigation.entryActions.where(
      (action) => action.items.contains(entry.id),
    );
    return DecoratedBox(
      key: ValueKey('plugin-dialog-entry-${entry.id}'),
      decoration: BoxDecoration(
        color: theme.colorScheme.surfaceContainerLow,
        borderRadius: BorderRadius.circular(12),
      ),
      child: Padding(
        padding: const EdgeInsets.symmetric(horizontal: 10, vertical: 8),
        child: Row(
          spacing: 10,
          children: [
            PluginAvatar(
              label: title,
              radius: 19,
              group: entry.group,
              image: widget.accountAvatar(identity),
            ),
            Expanded(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.start,
                children: [
                  OverflowLabel(title, style: theme.textTheme.titleSmall),
                  if (entry.detail case final detail?)
                    OverflowLabel(
                      _label('entry.${entry.id}.detail', detail),
                      style: theme.textTheme.bodySmall?.copyWith(
                        color: theme.colorScheme.onSurfaceVariant,
                      ),
                    ),
                ],
              ),
            ),
            if (actions.isNotEmpty)
              Flexible(
                child: Align(
                  alignment: AlignmentDirectional.centerEnd,
                  child: Wrap(
                    alignment: WrapAlignment.end,
                    spacing: 4,
                    children: [
                      for (final action in actions)
                        OutlinedButton(
                          key: ValueKey((
                            'plugin-dialog-row-action',
                            entry.id,
                            action.id,
                          )),
                          onPressed: widget.busy
                              ? null
                              : () => widget.onEntryAction(action.id, entry.id),
                          child: OverflowLabel(
                            _label('action.${action.id}', action.label),
                          ),
                        ),
                    ],
                  ),
                ),
              )
            else if (identity == null && !entry.group)
              IconButton(
                tooltip: title,
                onPressed: widget.busy ? null : () => widget.onSelect(entry.id),
                icon: const Icon(Icons.chevron_right_rounded),
              ),
          ],
        ),
      ),
    );
  }

  Widget _actionBody(BuildContext context) {
    final view = widget.view;
    final dialog = view.dialog!;
    final navigation = view.navigation;
    final tabs = dialog.tabs;
    final actions = {for (final action in view.actions) action.id: action};
    final theme = Theme.of(context);
    final note = widget.localization?.text ?? view.text;
    String title(PluginAction action) =>
        _label('action.${action.id}', action.label);
    Widget settingRow(PluginSetting setting) {
      final label = _label('setting.${setting.id}', setting.label);
      return Padding(
        padding: const EdgeInsets.symmetric(horizontal: 16),
        child: SettingsSwitchRow(
          switchKey: ValueKey('plugin-dialog-setting-${setting.id}'),
          label: label,
          title: OverflowLabel(label),
          value: setting.enabled,
          onChanged: widget.busy
              ? null
              : (value) => widget.onSetting(setting, value),
        ),
      );
    }

    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      mainAxisSize: MainAxisSize.min,
      spacing: 8,
      children: [
        if (tabs != null)
          Wrap(
            spacing: 8,
            runSpacing: 4,
            children: [
              for (final id in tabs.actions)
                ChoiceChip(
                  key: ValueKey('plugin-dialog-tab-$id'),
                  label: Text(title(actions[id]!)),
                  selected: id == tabs.selected,
                  onSelected: widget.busy || id == tabs.selected
                      ? null
                      : (_) => widget.onAction(actions[id]!),
                ),
            ],
          ),
        if (note.isNotEmpty) Text(note, style: theme.textTheme.bodyMedium),
        if (view.settings.isNotEmpty)
          Material(
            color: theme.colorScheme.surfaceContainerLow,
            borderRadius: BorderRadius.circular(12),
            clipBehavior: Clip.antiAlias,
            child: Column(
              children: [
                for (final (index, setting) in view.settings.indexed) ...[
                  if (index > 0)
                    const Divider(height: 1, indent: 16, endIndent: 16),
                  settingRow(setting),
                ],
              ],
            ),
          ),
        if (view.items.isNotEmpty)
          DecoratedBox(
            decoration: BoxDecoration(
              color: theme.colorScheme.surfaceContainerLow,
              borderRadius: BorderRadius.circular(12),
            ),
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                for (final (index, item) in view.items.indexed) ...[
                  if (index > 0)
                    const Divider(height: 1, indent: 12, endIndent: 12),
                  Padding(
                    padding: const EdgeInsets.symmetric(
                      horizontal: 12,
                      vertical: 8,
                    ),
                    child: SelectableText(
                      _label('item.${item.id}', item.text!),
                      style: theme.textTheme.bodyMedium,
                    ),
                  ),
                ],
              ],
            ),
          ),
        if (navigation != null)
          if (navigation.items.isEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 20),
              child: Text(
                widget.localization?.navigationEmptyText ??
                    navigation.emptyText,
                textAlign: TextAlign.center,
                style: theme.textTheme.bodyMedium?.copyWith(
                  color: theme.colorScheme.onSurfaceVariant,
                ),
              ),
            )
          else
            for (final entry in navigation.items)
              if (navigation.accountIds.containsKey(entry.id) ||
                  navigation.entryActions.any(
                    (action) => action.items.contains(entry.id),
                  ))
                _resultRow(context, navigation, entry)
              else
                ListTile(
                  key: ValueKey('plugin-dialog-entry-${entry.id}'),
                  shape: RoundedRectangleBorder(
                    borderRadius: BorderRadius.circular(10),
                  ),
                  tileColor: theme.colorScheme.surfaceContainerLow,
                  title: OverflowLabel(
                    _label('entry.${entry.id}', entry.label),
                  ),
                  subtitle: entry.detail == null
                      ? null
                      : OverflowLabel(entry.detail!),
                  trailing: const Icon(Icons.chevron_right_rounded, size: 20),
                  onTap: widget.busy ? null : () => widget.onSelect(entry.id),
                ),
        for (final action in view.actions)
          if (action.id != dialog.closeAction &&
              tabs?.actions.contains(action.id) != true)
            ListTile(
              key: ValueKey('action-${action.id}'),
              shape: RoundedRectangleBorder(
                borderRadius: BorderRadius.circular(10),
              ),
              tileColor: theme.colorScheme.surfaceContainerLow,
              title: action.destructive
                  ? Text(
                      title(action),
                      textAlign: TextAlign.center,
                      style: TextStyle(color: theme.colorScheme.error),
                    )
                  : OverflowLabel(title(action)),
              trailing: action.destructive
                  ? null
                  : const Icon(Icons.chevron_right_rounded, size: 20),
              onTap: widget.busy ? null : () => widget.onAction(action),
            ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final dialog = widget.view.dialog!;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final close = widget.busy ? null : widget.onClose;
    return PopScope(
      canPop: false,
      onPopInvokedWithResult: (didPop, _) {
        if (!didPop) close?.call();
      },
      child: CallbackShortcuts(
        bindings: {const SingleActivator(LogicalKeyboardKey.escape): ?close},
        child: Focus(
          autofocus: true,
          child: Stack(
            fit: StackFit.expand,
            children: [
              ModalBarrier(
                color: Colors.black54,
                dismissible: close != null,
                onDismiss: close,
                semanticsLabel: widget.closeLabel,
              ),
              LayoutBuilder(
                builder: (context, bounds) {
                  final sheet =
                      dialog.menu && bounds.maxWidth < widget.splitWidth;
                  final fixedTitle = sheet && bounds.maxHeight > 150;
                  final title = Row(
                    children: [
                      Expanded(
                        child: OverflowLabel(
                          _label('dialog.title', dialog.title),
                          style: theme.textTheme.titleLarge,
                        ),
                      ),
                      IconButton(
                        key: const ValueKey('plugin-dialog-close'),
                        tooltip: widget.closeLabel,
                        onPressed: close,
                        icon: const Icon(Icons.close_rounded),
                      ),
                    ],
                  );
                  final body = widget.view.input == null
                      ? _actionBody(context)
                      : _formBody(context);
                  final scroll = SingleChildScrollView(
                    padding: fixedTitle
                        ? const EdgeInsets.fromLTRB(18, 4, 18, 18)
                        : const EdgeInsets.all(18),
                    keyboardDismissBehavior:
                        ScrollViewKeyboardDismissBehavior.onDrag,
                    child: fixedTitle
                        ? body
                        : Column(
                            mainAxisSize: MainAxisSize.min,
                            crossAxisAlignment: CrossAxisAlignment.stretch,
                            spacing: 12,
                            children: [title, body],
                          ),
                  );
                  return Align(
                    alignment: sheet
                        ? Alignment.bottomCenter
                        : dialog.menu
                        ? AlignmentDirectional.topEnd
                        : Alignment.center,
                    child: Padding(
                      padding: sheet
                          ? const EdgeInsets.only(top: 8)
                          : dialog.menu
                          ? EdgeInsetsDirectional.fromSTEB(
                              12,
                              bounds.maxHeight > 240 ? 62 : 12,
                              12,
                              12,
                            )
                          : const EdgeInsets.all(12),
                      child: ConstrainedBox(
                        constraints: BoxConstraints(
                          maxWidth: sheet
                              ? bounds.maxWidth
                              : dialog.picker == null
                              ? 480
                              : 680,
                        ),
                        child: Material(
                          key: const ValueKey('plugin-dialog'),
                          color: colors.surface,
                          elevation: 8,
                          shape: RoundedRectangleBorder(
                            borderRadius: sheet
                                ? const BorderRadius.vertical(
                                    top: Radius.circular(20),
                                  )
                                : BorderRadius.circular(20),
                            side: BorderSide(
                              color: colors.outlineVariant,
                              width: dialog.menu && !sheet ? 0.5 : 1,
                            ),
                          ),
                          clipBehavior: Clip.antiAlias,
                          child: SafeArea(
                            top: false,
                            bottom: sheet,
                            child: fixedTitle
                                ? Column(
                                    mainAxisSize: MainAxisSize.min,
                                    crossAxisAlignment:
                                        CrossAxisAlignment.stretch,
                                    children: [
                                      Padding(
                                        padding: const EdgeInsets.fromLTRB(
                                          18,
                                          8,
                                          8,
                                          0,
                                        ),
                                        child: title,
                                      ),
                                      Flexible(child: scroll),
                                    ],
                                  )
                                : scroll,
                          ),
                        ),
                      ),
                    ),
                  );
                },
              ),
            ],
          ),
        ),
      ),
    );
  }
}
