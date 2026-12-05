import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

/// Local presentation commands only. Consent and plugin actions are excluded.
enum ClientCommand { plugins, workspace, settings, account, toggleNavigation }

const _defaultBindings = {
  ClientCommand.plugins: KeyChord(LogicalKeyboardKey.digit1, primary: true),
  ClientCommand.workspace: KeyChord(LogicalKeyboardKey.digit2, primary: true),
  ClientCommand.settings: KeyChord(LogicalKeyboardKey.comma, primary: true),
  ClientCommand.account: KeyChord(
    LogicalKeyboardKey.keyA,
    primary: true,
    shift: true,
  ),
  ClientCommand.toggleNavigation: KeyChord(
    LogicalKeyboardKey.keyB,
    primary: true,
  ),
};

final _keys = <String, LogicalKeyboardKey>{
  for (var i = 0; i < 26; i++)
    String.fromCharCode(65 + i): LogicalKeyboardKey(97 + i),
  for (var i = 0; i < 10; i++) '$i': LogicalKeyboardKey(48 + i),
  for (var i = 1; i <= 12; i++)
    'F$i': LogicalKeyboardKey(LogicalKeyboardKey.f1.keyId + i - 1),
  'Comma': LogicalKeyboardKey.comma,
  'Period': LogicalKeyboardKey.period,
  'Slash': LogicalKeyboardKey.slash,
  'Backslash': LogicalKeyboardKey.backslash,
  'BracketLeft': LogicalKeyboardKey.bracketLeft,
  'BracketRight': LogicalKeyboardKey.bracketRight,
  'Minus': LogicalKeyboardKey.minus,
  'Equal': LogicalKeyboardKey.equal,
  'Backquote': LogicalKeyboardKey.backquote,
};

class KeyChord {
  const KeyChord(
    this.key, {
    this.primary = false,
    this.control = false,
    this.meta = false,
    this.alt = false,
    this.shift = false,
  });

  final LogicalKeyboardKey key;
  final bool primary;
  final bool control;
  final bool meta;
  final bool alt;
  final bool shift;

  static KeyChord? capture(LogicalKeyboardKey key, TargetPlatform platform) {
    if (!_keys.containsValue(key)) return null;
    final keyboard = HardwareKeyboard.instance;
    final apple =
        platform == TargetPlatform.macOS || platform == TargetPlatform.iOS;
    final control = keyboard.isControlPressed;
    final meta = keyboard.isMetaPressed;
    final functionKey =
        key.keyId >= LogicalKeyboardKey.f1.keyId &&
        key.keyId <= LogicalKeyboardKey.f12.keyId;
    if (!control && !meta && !functionKey) return null;
    return KeyChord(
      key,
      primary: apple ? meta : control,
      control: apple && control,
      meta: !apple && meta,
      alt: keyboard.isAltPressed,
      shift: keyboard.isShiftPressed,
    );
  }

  factory KeyChord.parse(String source) {
    if (source.length > 64) throw const FormatException('shortcut_size');
    final tokens = source
        .split('+')
        .map((part) => part.trim().toLowerCase())
        .toList();
    final modifiers = tokens.take(tokens.length - 1).toSet();
    if (tokens.length > 6 ||
        modifiers.length != tokens.length - 1 ||
        modifiers.any(
          (part) =>
              !const {'primary', 'ctrl', 'meta', 'alt', 'shift'}.contains(part),
        )) {
      throw const FormatException('shortcut_modifier');
    }
    final key = _keys.entries
        .where((entry) => entry.key.toLowerCase() == tokens.last)
        .firstOrNull
        ?.value;
    if (key == null ||
        (!modifiers.any(const {'primary', 'ctrl', 'meta'}.contains) &&
            !RegExp(r'^f([1-9]|1[0-2])$').hasMatch(tokens.last))) {
      throw const FormatException('shortcut_key');
    }
    return KeyChord(
      key,
      primary: modifiers.contains('primary'),
      control: modifiers.contains('ctrl'),
      meta: modifiers.contains('meta'),
      alt: modifiers.contains('alt'),
      shift: modifiers.contains('shift'),
    );
  }

  SingleActivator activator(TargetPlatform platform) {
    final primaryIsMeta =
        platform == TargetPlatform.macOS || platform == TargetPlatform.iOS;
    return SingleActivator(
      key,
      control: control || (primary && !primaryIsMeta),
      meta: meta || (primary && primaryIsMeta),
      alt: alt,
      shift: shift,
      includeRepeats: false,
    );
  }

  String get source => [
    if (primary) 'Primary',
    if (control) 'Ctrl',
    if (meta) 'Meta',
    if (alt) 'Alt',
    if (shift) 'Shift',
    _keys.entries.firstWhere((entry) => entry.value == key).key,
  ].join('+');

  String label(TargetPlatform platform) {
    final apple =
        platform == TargetPlatform.macOS || platform == TargetPlatform.iOS;
    final effective = activator(platform);
    return [
      if (effective.control) 'Ctrl',
      if (effective.meta) apple ? 'Cmd' : 'Meta',
      if (effective.alt) 'Alt',
      if (effective.shift) 'Shift',
      key.keyLabel,
    ].join('+');
  }
}

class ClientKeymap {
  const ClientKeymap() : bindings = _defaultBindings;
  const ClientKeymap._(this.bindings);

  final Map<ClientCommand, KeyChord?> bindings;

  factory ClientKeymap.read(Object? value) {
    if (value == null || value == '') return const ClientKeymap();
    if (value is! Map<String, dynamic>) {
      throw const FormatException('shortcuts_object');
    }
    final bindings = <ClientCommand, KeyChord?>{..._defaultBindings};
    for (final entry in value.entries) {
      final command = ClientCommand.values
          .where((command) => command.name == entry.key)
          .firstOrNull;
      if (command == null) throw const FormatException('shortcut_command');
      final source = entry.value;
      if (source != null && source is! String) {
        throw const FormatException('shortcut_value');
      }
      bindings[command] = source == null || (source as String).trim().isEmpty
          ? null
          : KeyChord.parse(source);
    }
    // Check both platform mappings, including conflicts with default bindings.
    for (final platform in [TargetPlatform.macOS, TargetPlatform.windows]) {
      final seen = <Object>{};
      for (final chord in bindings.values.nonNulls) {
        final key = chord.activator(platform);
        if (!seen.add((
          key.trigger,
          key.control,
          key.meta,
          key.alt,
          key.shift,
        ))) {
          throw const FormatException('shortcut_conflict');
        }
      }
    }
    return ClientKeymap._(Map.unmodifiable(bindings));
  }

  Map<String, String> toJson() => {
    for (final entry in bindings.entries)
      entry.key.name: entry.value?.source ?? '',
  };
}

/// Scoped to the home route: dialogs and menus keep their own keyboard handling.
class ClientShortcuts extends StatelessWidget {
  const ClientShortcuts({
    super.key,
    required this.keymap,
    required this.commands,
    required this.child,
  });

  final ClientKeymap keymap;
  final Map<ClientCommand, VoidCallback> commands;
  final Widget child;

  @override
  Widget build(BuildContext context) {
    final bindings = {
      for (final entry in commands.entries)
        if (keymap.bindings[entry.key] case final chord?)
          chord.activator(Theme.of(context).platform): entry.value,
    };
    return FocusScope(
      autofocus: true,
      onKeyEvent: (_, event) {
        // Preserve text editing shortcuts and IME composition when a user
        // assigns an editing combination to navigation.
        final focused = FocusManager.instance.primaryFocus?.context;
        if (focused?.findAncestorStateOfType<EditableTextState>() != null) {
          return KeyEventResult.ignored;
        }
        for (final binding in bindings.entries) {
          if (binding.key.accepts(event, HardwareKeyboard.instance)) {
            binding.value();
            return KeyEventResult.handled;
          }
        }
        return KeyEventResult.ignored;
      },
      child: child,
    );
  }
}
