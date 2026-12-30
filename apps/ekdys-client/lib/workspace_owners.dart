import 'dart:async';

import 'package:flutter/foundation.dart';

import 'bridge/account_connection.dart';
import 'bridge/client_bridge.dart';

/// Removing eligibility retires this entry even if the same widget later
/// regains its grant. Only a subsequent round may use the new entry.
final class _SyncEntry {
  _SyncEntry(this.owner, this.generation);
  final ClientBridge owner;
  final int generation;
}

/// One index for the main workspace and every window sharing its runtime.
final class WorkspaceOwners extends ChangeNotifier {
  WorkspaceOwners(this._changed);

  final void Function(ClientBridge owner) _changed;
  final _listeners = <ClientBridge, VoidCallback>{};
  final _plugins = <String, ClientBridge>{};
  final _unassigned = <ClientBridge>{};
  final _foreground = <ClientBridge, _SyncEntry>{};
  final _tray = <ClientBridge, _SyncEntry>{};
  List<ClientBridge>? _owners;
  bool _hidden = false;
  AccountConnection? _trayAccount;
  int? _releasing;
  Future<void>? _closing;
  bool get hidden => _hidden;
  void setHidden(bool value, {AccountConnection? tray}) {
    _trayAccount = tray;
    if (_hidden != value) {
      _hidden = value;
      for (final owner in all) {
        owner.hidden = value;
      }
    }
    if (tray != null) unawaited(_releaseForeground(tray));
  }

  Future<void> _releaseForeground(AccountConnection account) async {
    final session = account.session;
    if (session == null || _releasing == session) return;
    bool needed() =>
        _trayAccount == account &&
        account.session == session &&
        all.any((owner) => owner.foregroundSession == session);
    if (!needed()) return;
    _releasing = session;
    try {
      await account.releaseForeground(
        session,
        needed: needed,
        released: () {
          for (final owner in all) {
            owner.foregroundReleased(session);
          }
        },
      );
    } finally {
      if (_releasing == session) _releasing = null;
    }
  }

  // A caller can hold the snapshot across an asynchronous window operation.
  List<ClientBridge> get all => _owners ??= List.unmodifiable(_listeners.keys);
  ClientBridge? forPlugin(String name) => _plugins[name];
  ClientBridge? availableWhere(bool Function(ClientBridge) accepts) =>
      _unassigned
          .where((owner) => owner.canReuse && accepts(owner))
          .firstOrNull;

  // The first bridge owns the shared runtime and outlives all its siblings.
  void releaseUnused(Set<ClientBridge> retained) {
    if (_unassigned.isEmpty) return;
    final primary = _listeners.keys.first;
    for (final owner in _unassigned.difference(retained)) {
      if (owner == primary || !owner.canReuse) continue;
      owner.removeListener(_listeners.remove(owner)!);
      _unassigned.remove(owner);
      _foreground.remove(owner);
      _tray.remove(owner);
      _owners = null;
      owner.dispose();
    }
  }

  void _indexSync(
    Map<ClientBridge, _SyncEntry> entries,
    ClientBridge owner,
    bool eligible,
  ) {
    if (!eligible) {
      entries.remove(owner);
    } else if (entries[owner]?.generation != owner.widgetGeneration) {
      // A replacement joins the tail instead of inheriting its predecessor's turn.
      entries.remove(owner);
      entries[owner] = _SyncEntry(owner, owner.widgetGeneration);
    }
  }

  void add(ClientBridge owner) {
    if (_listeners.containsKey(owner)) return;
    owner.hidden = hidden;
    String? name;
    void index() {
      if (name != owner.plugin) {
        if (_plugins[name] == owner) _plugins.remove(name);
        name = owner.plugin;
        if (owner.plugin.isEmpty) {
          _unassigned.add(owner);
        } else {
          _unassigned.remove(owner);
          _plugins[owner.plugin] = owner;
        }
      }
      _indexSync(_foreground, owner, owner.canSync);
      _indexSync(_tray, owner, owner.canSyncInTray);
    }

    void observe() {
      index();
      // An opening or a device reply can acquire its first lease after hiding.
      if (_trayAccount case final account?
          when owner.foregroundSession != null) {
        unawaited(_releaseForeground(account));
      }
      _changed(owner);
      // Rebuilding on resume reads the latest state of every plugin.
      if (!hidden) notifyListeners();
    }

    _owners = null;
    _listeners[owner] = observe;
    owner.addListener(observe);
    index();
  }

  bool hasWork({required bool background}) =>
      (background ? _tray : _foreground).isNotEmpty;

  Future<void> sync({
    required bool background,
    required bool Function() currentRound,
    Future<void>? Function()? restIfDue,
  }) async {
    final eligible = background ? _tray : _foreground;
    // A reply may close a window or replace its plugin. New instances join
    // the next round, and siblings use the account channel one at a time.
    for (final entry in eligible.values.toList(growable: false)) {
      if (!currentRound()) return;
      final owner = entry.owner;
      if (eligible[owner] != entry || owner.busy) continue;
      if (restIfDue?.call() case final waiting?) {
        await waiting;
        if (!currentRound()) return;
        if (eligible[owner] != entry || owner.busy) continue;
      }
      // Rotate before awaiting. If the round stops, unserved peers stay first
      // and a late reply cannot put a retired entry back in the queue.
      eligible.remove(owner);
      eligible[owner] = entry;
      await owner.syncWorkspace(
        background: background,
        currentRound: () => eligible[owner] == entry && currentRound(),
      );
    }
  }

  Future<void> close() {
    if (_closing case final pending?) return pending;
    // Disconnecting the shared runtime can notify every bridge synchronously.
    final closing = Completer<void>();
    _closing = closing.future;
    closing.complete(_closeAll());
    return closing.future;
  }

  Future<void> _closeAll() async {
    _trayAccount = null;
    // Capture the full set before closing the primary. Its disconnect cancels
    // sibling requests, but the siblings still own their individual receipts.
    final owners = all;
    await Future.wait<void>([for (final owner in owners) owner.close()]);
  }

  @override
  void dispose() {
    _trayAccount = null;
    _foreground.clear();
    _tray.clear();
    _listeners.forEach((owner, observe) => owner.removeListener(observe));
    // The first bridge owns the runtime shared by the other windows.
    for (final owner in all.reversed) {
      owner.dispose();
    }
    _listeners.clear();
    _plugins.clear();
    _unassigned.clear();
    _owners = null;
    super.dispose();
  }
}
