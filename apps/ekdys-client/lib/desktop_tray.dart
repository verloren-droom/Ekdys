import 'dart:async';
import 'dart:io';

import 'package:flutter/foundation.dart'
    show TargetPlatform, VoidCallback, mapEquals;
import 'package:flutter/services.dart';

import 'strings.dart';
import 'account/account_action.dart';
import 'shortcuts.dart';

/// Owns the desktop tray and routes window actions through GUI cleanup.
final class DesktopTray {
  DesktopTray({
    required this.beforeQuit,
    required this.onOpen,
    this.prepareForTray,
    this.suspensionCancelled,
    this.onRestoreAction,
    this.onHidden,
  });

  final Future<void> Function() beforeQuit;
  final void Function(String page) onOpen;
  final Future<Object> Function()? prepareForTray;
  final VoidCallback? suspensionCancelled;
  final Future<void> Function(String action, (String, String)? account)?
  onRestoreAction;
  final VoidCallback? onHidden;
  static const _channel = MethodChannel('app.ekdys/desktop');
  Future<void> _configuration = Future.value();
  Future<void>? _closing;
  ClientLanguage? _language;
  ClientKeymap? _keymap;
  bool? _keyboardPresent;
  int? _entryGeneration;
  String? _entryLabel;
  String? _entryToken;
  int _entrySerial = 0;
  bool _available = false;
  bool get available => _available;
  bool _busy = false;
  AccountAction? _accountAction;
  int? _accountSession;
  Map<String, (String, int, String)> _shortcutHints = const {};

  static bool get supported =>
      Platform.isMacOS || Platform.isWindows || Platform.isLinux;

  void update(
    ClientStrings strings, {
    int? entryGeneration,
    String? entryLabel,
    AccountAction accountAction = AccountAction.signIn,
    int? accountSession,
    ClientKeymap keymap = const ClientKeymap(),
    bool keyboardPresent = true,
  }) {
    if (!supported || _closing != null) return;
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
    final platform = Platform.isMacOS
        ? TargetPlatform.macOS
        : Platform.isWindows
        ? TargetPlatform.windows
        : TargetPlatform.linux;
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
    _channel.setMethodCallHandler(_handle);
    final menu = {
      'plugins': strings.plugins,
      'settings': strings.settings,
      'account': strings.user,
      'accountAction': accountAction.label(strings),
      'accountActionId': accountAction.name,
      'switchAccount': strings.switchAccount,
      'show': strings.showWindow,
      'quit': strings.quit,
      'pluginEntries': strings.pluginEntries,
      'shortcuts': {
        for (final entry in hints.entries)
          entry.key: [entry.value.$1, entry.value.$2, entry.value.$3],
      },
      'entries': [
        if (_entryToken != null) {'id': _entryToken!, 'label': _entryLabel!},
      ],
    };
    _configuration = _configuration.then((_) async {
      if (_closing != null) return;
      try {
        _available =
            await _channel.invokeMethod<bool>('configure', menu) ?? false;
      } on MissingPluginException {
        _available = false;
      } on PlatformException {
        _available = false;
      }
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

  Future<Object?> _handle(MethodCall call) async {
    if (Platform.isMacOS) {
      switch (call) {
        case MethodCall(method: 'prepareForTray', arguments: null):
          return await prepareForTray?.call() ?? false;
        case MethodCall(method: 'traySuspensionCancelled', arguments: null):
          suspensionCancelled?.call();
          return null;
        case MethodCall(method: 'trayWindowHidden', arguments: null):
          onHidden?.call();
          return null;
        case MethodCall(
          method: 'restoreAction',
          arguments: [final String action, final owner],
        ):
          if (const {
            'plugins',
            'settings',
            'signIn',
            'signOut',
            'switchAccount',
          }.contains(action)) {
            final account = switch (owner) {
              [final String user, final String digest] => (user, digest),
              _ => null,
            };
            await onRestoreAction?.call(action, account);
          }
          return null;
      }
    }
    final accountAction = call.arguments == _accountAction?.name;
    final switchesAccount = call.arguments == 'switchAccount';
    if (call.method == 'action' &&
        ((AccountAction.values.any((value) => value.name == call.arguments) &&
                !accountAction) ||
            (switchesAccount && _accountAction != AccountAction.signOut))) {
      return null;
    }
    final pluginEntry = call.arguments == _entryToken && _entryToken != null;
    if (call.method == 'action' &&
        call.arguments is String &&
        (call.arguments as String).startsWith('entry:') &&
        !pluginEntry) {
      return null;
    }
    if (call.method != 'action' ||
        (!pluginEntry &&
            !accountAction &&
            !switchesAccount &&
            !const [
              'plugins',
              'settings',
              'show',
              'quit',
            ].contains(call.arguments))) {
      throw MissingPluginException();
    }
    if (!_available || _busy || _closing != null) return null;
    _busy = true;
    try {
      if (call.arguments == 'quit') await beforeQuit();
      if (_closing == null) {
        final token = call.arguments;
        final accountSession = _accountSession;
        final action = pluginEntry
            ? 'plugin'
            : accountAction
            ? 'account'
            : call.arguments as String;
        final opensPage = const [
          'plugin',
          'plugins',
          'settings',
          'account',
          'switchAccount',
        ].contains(action);
        await _channel.invokeMethod<void>(opensPage ? 'show' : action);
        if (opensPage &&
            _closing == null &&
            (!(accountAction || switchesAccount) ||
                accountSession == _accountSession) &&
            (!accountAction || token == _accountAction?.name) &&
            (!switchesAccount || _accountAction == AccountAction.signOut) &&
            (!pluginEntry || token == _entryToken)) {
          onOpen(action);
        }
      }
    } finally {
      _busy = false;
    }
    return null;
  }

  Future<void> close() => _closing ??= _close();

  Future<void> suspendHidden() async {
    if (!_available || _closing != null) return;
    try {
      await _channel.invokeMethod<void>('suspendHidden');
    } on PlatformException {
      // The window can reopen before the native handoff starts.
    } on MissingPluginException {
      // The native tray can be disposed during exit.
    }
  }

  Future<void> _close() async {
    _channel.setMethodCallHandler(null);
    await _configuration;
    if (!supported) return;
    try {
      await _channel.invokeMethod<void>('dispose');
    } on MissingPluginException {
      // Widget tests and platforms without a tray have no native owner.
    } on PlatformException {
      // Native window teardown also removes the tray synchronously.
    }
    _available = false;
  }
}
