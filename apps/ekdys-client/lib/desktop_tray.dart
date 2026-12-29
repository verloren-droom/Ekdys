import 'package:flutter/foundation.dart'
    show TargetPlatform, VoidCallback, mapEquals;

import 'account/account_action.dart';
import 'platform/desktop_platform.dart';
import 'shortcuts.dart';
import 'strings.dart';

// Generations are local to a workspace. Two open plugins can share both
// the same counter and the same localized label.
typedef TrayEntry = ({Object owner, int generation, String label});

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
    VoidCallback? onAvailabilityChanged,
  }) {
    _platform = DesktopPlatform(
      onAction: _action,
      prepareForTray: prepareForTray,
      suspensionCancelled: suspensionCancelled,
      onRestoreAction: onRestoreAction,
      onHidden: onHidden,
      onAvailabilityChanged: onAvailabilityChanged,
    );
  }

  final Future<void> Function() beforeQuit;
  final void Function(String page) onOpen;
  late final DesktopPlatform _platform;

  ClientLanguage? _language;
  ClientKeymap? _keymap;
  bool? _keyboardPresent;
  TrayEntry? _entry;
  String? _entryToken;
  // An action from a retired window must never match its replacement.
  static int _entrySerial = 0;
  static int _accountSerial = 0;
  bool get available => _platform.available;
  bool _busy = false;
  (AccountAction, int?)? _account;
  String? _accountToken;
  String? _switchToken;
  Map<String, (String, int, String)> _shortcutHints = const {};

  void update(
    ClientStrings strings, {
    TrayEntry? entry,
    AccountAction accountAction = AccountAction.signIn,
    int? accountSession,
    ClientKeymap keymap = const ClientKeymap(),
    required bool keyboardPresent,
  }) {
    if (_language != null && !_platform.current) return;
    final account = (accountAction, accountSession);
    final language = strings.selectedLanguage;
    final sameLanguage = identical(language, _language);
    final sameEntry = entry == _entry;
    final sameAccount = account == _account;
    if (sameLanguage &&
        sameEntry &&
        sameAccount &&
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
      if (entry != null) 'workspace': ClientCommand.workspace,
    };
    final hints = {
      if (keyboardPresent)
        for (final entry in commands.entries)
          if (keymap.bindings[entry.value] case final chord?)
            entry.key: _shortcut(chord, platform),
    };
    if (sameLanguage &&
        sameAccount &&
        sameEntry &&
        mapEquals(hints, _shortcutHints)) {
      return;
    }
    if (!sameEntry) {
      _entry = entry;
      _entryToken = entry != null && _entrySerial < 9007199254740991
          ? 'entry:${++_entrySerial}'
          : null;
    }
    if (!sameAccount) {
      // A direct account switch keeps the same labels and shortcut.
      _account = account;
      final serial = ++_accountSerial;
      _accountToken = '${accountAction.name}:$serial';
      _switchToken = accountAction == AccountAction.signOut
          ? 'switchAccount:$serial'
          : null;
    }
    _language = language;
    _shortcutHints = hints;
    _platform.configure({
      'plugins': strings.plugins,
      'settings': strings.settings,
      'account': strings.user,
      'accountAction': accountAction.label(strings),
      'accountActionId': _accountToken,
      'switchAccount': strings.switchAccount,
      'switchAccountId': _switchToken ?? '',
      'quit': strings.quit,
      'pluginEntries': strings.pluginEntries,
      'shortcuts': {
        for (final entry in hints.entries)
          entry.key: [entry.value.$1, entry.value.$2, entry.value.$3],
      },
      'entries': [
        if (_entryToken != null) {'id': _entryToken!, 'label': entry!.label},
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

  String? _page(String token) {
    if (token == _accountToken) return 'account';
    if (token == _switchToken) return 'switchAccount';
    if (token == _entryToken) return 'plugin';
    if (token == 'plugins' || token == 'settings') return token;
    return null;
  }

  Future<void> _action(String token) async {
    if (!available || _busy) return;
    final page = _page(token);
    if (page == null && token != 'show' && token != 'quit') return;
    _busy = true;
    try {
      if (token == 'quit') {
        await beforeQuit();
        if (_platform.current) await _platform.quit();
        return;
      }
      if (await _platform.show() && page != null && _page(token) == page) {
        onOpen(page);
      }
    } finally {
      _busy = false;
    }
  }

  Future<void> close() => _platform.close();
  Future<void> suspendHidden() => _platform.suspendHidden();
}
