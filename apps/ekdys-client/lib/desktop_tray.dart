import 'package:flutter/foundation.dart'
    show TargetPlatform, VoidCallback, mapEquals;

import 'account/account_action.dart';
import 'platform/desktop_platform.dart';
import 'shortcuts.dart';
import 'strings.dart';

/// Owns the desktop tray and routes window actions through GUI cleanup.
final class DesktopTray {
  DesktopTray({
    required this.beforeQuit,
    required this.onOpen,
    Future<Object> Function()? prepareForTray,
    VoidCallback? suspensionCancelled,
    Future<void> Function(String action, (String, String)? account)?
    onRestoreAction,
    VoidCallback? onHidden,
  }) {
    _platform = DesktopPlatform(
      onAction: _action,
      prepareForTray: prepareForTray,
      suspensionCancelled: suspensionCancelled,
      onRestoreAction: onRestoreAction,
      onHidden: onHidden,
    );
  }

  final Future<void> Function() beforeQuit;
  final void Function(String page) onOpen;
  late final DesktopPlatform _platform;

  ClientLanguage? _language;
  ClientKeymap? _keymap;
  bool? _keyboardPresent;
  int? _entryGeneration;
  String? _entryLabel;
  String? _entryToken;
  // An action from a retired window must never match its replacement.
  static int _entrySerial = 0;
  bool get available => _platform.available;
  bool _busy = false;
  AccountAction? _accountAction;
  int? _accountSession;
  Map<String, (String, int, String)> _shortcutHints = const {};

  void update(
    ClientStrings strings, {
    int? entryGeneration,
    String? entryLabel,
    AccountAction accountAction = AccountAction.signIn,
    int? accountSession,
    ClientKeymap keymap = const ClientKeymap(),
    required bool keyboardPresent,
  }) {
    if (_language != null && !_platform.current) return;
    _accountSession = accountSession;
    final language = strings.selectedLanguage;
    final sameLanguage = identical(language, _language);
    final sameEntry =
        entryGeneration == _entryGeneration && entryLabel == _entryLabel;
    final sameAction = accountAction == _accountAction;
    if (sameLanguage &&
        sameEntry &&
        sameAction &&
        identical(keymap, _keymap) &&
        keyboardPresent == _keyboardPresent) {
      return;
    }
    _keymap = keymap;
    _keyboardPresent = keyboardPresent;
    final platform = _platform.platform;
    final commands = {
      'plugins': ClientCommand.plugins,
      'settings': ClientCommand.settings,
      'accountAction': ClientCommand.account,
      if (entryGeneration != null && entryLabel != null)
        'workspace': ClientCommand.workspace,
    };
    final hints = {
      if (keyboardPresent)
        for (final entry in commands.entries)
          if (keymap.bindings[entry.value] case final chord?)
            entry.key: _shortcut(chord, platform),
    };
    if (sameLanguage &&
        sameAction &&
        sameEntry &&
        mapEquals(hints, _shortcutHints)) {
      return;
    }
    if (!sameEntry) {
      _entryGeneration = entryGeneration;
      _entryLabel = entryLabel;
      _entryToken =
          entryGeneration != null &&
              entryLabel != null &&
              _entrySerial < 9007199254740991
          ? 'entry:${++_entrySerial}'
          : null;
    }
    _language = language;
    _accountAction = accountAction;
    _shortcutHints = hints;
    _platform.configure({
      'plugins': strings.plugins,
      'settings': strings.settings,
      'account': strings.user,
      'accountAction': accountAction.label(strings),
      'accountActionId': accountAction.name,
      'switchAccount': strings.switchAccount,
      'quit': strings.quit,
      'pluginEntries': strings.pluginEntries,
      'shortcuts': {
        for (final entry in hints.entries)
          entry.key: [entry.value.$1, entry.value.$2, entry.value.$3],
      },
      'entries': [
        if (_entryToken != null) {'id': _entryToken!, 'label': _entryLabel!},
      ],
    });
  }

  // The platform renders the key column. Flags come from the same resolved
  // chord that Flutter handles, including the platform's Primary mapping.
  static (String, int, String) _shortcut(
    KeyChord chord,
    TargetPlatform platform,
  ) {
    final key = chord.activator(platform);
    final modifiers =
        (key.control ? 1 : 0) |
        (key.alt ? 2 : 0) |
        (key.shift ? 4 : 0) |
        (key.meta ? 8 : 0);
    return (key.trigger.keyLabel, modifiers, chord.label(platform));
  }

  Future<void> _action(String token) async {
    if (!available || _busy) return;
    final accountAction = token == _accountAction?.name;
    final switchesAccount = token == 'switchAccount';
    final pluginEntry = token == _entryToken;
    if (switchesAccount && _accountAction != AccountAction.signOut) return;
    if (!accountAction &&
        !pluginEntry &&
        !switchesAccount &&
        !const {'show', 'plugins', 'settings', 'quit'}.contains(token)) {
      return;
    }
    _busy = true;
    try {
      if (token == 'quit') {
        await beforeQuit();
        if (_platform.current) await _platform.quit();
        return;
      }
      final session = _accountSession;
      await _platform.show();
      if (!_platform.current || token == 'show') return;
      if ((accountAction || switchesAccount) && session != _accountSession) {
        return;
      }
      if (accountAction && token != _accountAction?.name) return;
      if (switchesAccount && _accountAction != AccountAction.signOut) return;
      if (pluginEntry && token != _entryToken) return;
      onOpen(
        pluginEntry
            ? 'plugin'
            : accountAction
            ? 'account'
            : token,
      );
    } finally {
      _busy = false;
    }
  }

  Future<void> close() => _platform.close();
  Future<void> suspendHidden() => _platform.suspendHidden();
}
