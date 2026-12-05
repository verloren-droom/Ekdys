import '../client_notice.dart';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../shortcuts.dart';
import '../../keyboard_presence.dart';
import '../../strings.dart';
import '../../presentation_preferences.dart';
import 'settings_row.dart';

/// Mobile settings show keyboard help only while a physical keyboard is present.
class KeyboardShortcutsPanel extends StatefulWidget {
  const KeyboardShortcutsPanel({
    super.key,
    required this.strings,
    required this.preferences,
    this.keyboard,
  });
  final ClientStrings strings;
  final PresentationPreferences preferences;
  final KeyboardPresence? keyboard;

  @override
  State<KeyboardShortcutsPanel> createState() => _KeyboardShortcutsPanelState();
}

class _KeyboardShortcutsPanelState extends State<KeyboardShortcutsPanel> {
  late final KeyboardPresence _keyboard;

  @override
  void initState() {
    super.initState();
    _keyboard = widget.keyboard ?? KeyboardPresence();
  }

  @override
  void dispose() {
    if (widget.keyboard == null) _keyboard.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => ValueListenableBuilder<bool>(
    valueListenable: _keyboard,
    builder: (context, connected, _) =>
        connected ? _shortcuts(context) : const SizedBox.shrink(),
  );

  Future<void> _showShortcuts(BuildContext context) async {
    final navigator = Navigator.of(context, rootNavigator: true);
    final route = DialogRoute<void>(
      context: context,
      builder: (_) => _ShortcutEditor(
        strings: widget.strings,
        preferences: widget.preferences,
      ),
    );
    void dismissWhenDetached() {
      if (!_keyboard.value && route.isActive) navigator.removeRoute(route);
    }

    _keyboard.addListener(dismissWhenDetached);
    try {
      await navigator.push(route);
    } finally {
      _keyboard.removeListener(dismissWhenDetached);
    }
  }

  Widget _shortcuts(BuildContext context) {
    final s = widget.strings;
    return Column(
      children: [
        const Divider(height: 1),
        SettingsRow(
          icon: Icons.keyboard_outlined,
          label: Text(s.keyboardShortcuts),
          control: OutlinedButton(
            key: const ValueKey('keyboard-shortcuts'),
            child: Text(s.editShortcuts, textAlign: TextAlign.center),
            onPressed: () => _showShortcuts(context),
          ),
        ),
      ],
    );
  }
}

class _ShortcutEditor extends StatefulWidget {
  const _ShortcutEditor({required this.strings, required this.preferences});

  final ClientStrings strings;
  final PresentationPreferences preferences;

  @override
  State<_ShortcutEditor> createState() => _ShortcutEditorState();
}

class _ShortcutEditorState extends State<_ShortcutEditor> {
  final _focus = FocusNode();
  late Map<ClientCommand, KeyChord?> _draft = {
    ...widget.preferences.keymap.bindings,
  };
  ClientCommand? _recording;
  bool _saving = false;

  @override
  void dispose() {
    _focus.dispose();
    super.dispose();
  }

  KeyEventResult _capture(FocusNode node, KeyEvent event) {
    final command = _recording;
    if (command == null) return KeyEventResult.ignored;
    if (event is! KeyDownEvent) return KeyEventResult.handled;
    final key = event.logicalKey;
    final chord = KeyChord.capture(key, Theme.of(context).platform);
    if (key == LogicalKeyboardKey.escape || chord != null) {
      setState(() {
        if (chord != null) _draft[command] = chord;
        _recording = null;
      });
    }
    return KeyEventResult.handled;
  }

  Future<void> _save() async {
    if (_saving || widget.preferences.busy) return;
    setState(() {
      _recording = null;
      _saving = true;
    });
    final s = widget.strings;
    try {
      final keymap = ClientKeymap.read({
        for (final entry in _draft.entries) entry.key.name: entry.value?.source,
      });
      await widget.preferences.saveKeymap(keymap);
      if (mounted && ModalRoute.of(context)?.isCurrent == true) {
        Navigator.pop(context);
      }
    } on FormatException {
      if (mounted) {
        await showClientError(
          context,
          s,
          s.shortcutConflict,
          title: s.keyboardShortcuts,
        );
      }
    } catch (_) {
      if (mounted) {
        await showClientError(
          context,
          s,
          s.shortcutSaveFailed,
          title: s.keyboardShortcuts,
        );
      }
    } finally {
      if (mounted) setState(() => _saving = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    return AlertDialog(
      key: const ValueKey('keyboard-shortcuts-dialog'),
      title: Text(s.keyboardShortcuts),
      scrollable: true,
      content: SizedBox(
        width: 400,
        child: Focus(
          focusNode: _focus,
          onKeyEvent: _capture,
          child: Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              for (final command in ClientCommand.values)
                Row(
                  children: [
                    Expanded(child: Text(s.commandLabel(command))),
                    const SizedBox(width: 8),
                    Flexible(
                      child: OutlinedButton(
                        key: ValueKey('record-shortcut-${command.name}'),
                        onPressed: _saving
                            ? null
                            : () {
                                setState(() {
                                  _recording = command;
                                });
                                _focus.requestFocus();
                              },
                        child: Text(
                          _recording == command
                              ? s.recordShortcut
                              : _draft[command]?.label(theme.platform) ??
                                    s.shortcutDisabled,
                          key: ValueKey('shortcut-${command.name}'),
                          textAlign: TextAlign.center,
                        ),
                      ),
                    ),
                    IconButton(
                      key: ValueKey('clear-shortcut-${command.name}'),
                      tooltip: s.clearShortcut,
                      onPressed: _saving || _draft[command] == null
                          ? null
                          : () {
                              setState(() {
                                _draft[command] = null;
                                _recording = null;
                              });
                            },
                      icon: const Icon(Icons.clear, size: 17),
                    ),
                  ],
                ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          key: const ValueKey('keyboard-shortcuts-reset'),
          onPressed: _saving
              ? null
              : () => setState(() {
                  _draft = {...const ClientKeymap().bindings};
                  _recording = null;
                }),
          child: Text(s.resetShortcuts),
        ),
        TextButton(
          key: const ValueKey('keyboard-shortcuts-close'),
          onPressed: _saving ? null : () => Navigator.pop(context),
          child: Text(s.close),
        ),
        FilledButton(
          key: const ValueKey('keyboard-shortcuts-save'),
          onPressed: _saving ? null : _save,
          child: Text(s.save),
        ),
      ],
    );
  }
}
