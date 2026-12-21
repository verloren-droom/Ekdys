part of 'account_connection.dart';

/// One prompt is bound to the server and role shown before sign-in.
final class AccountUpgrade {
  static const deferredKey = 'account.macos-upgrade-deferred';
  static const completeKey = 'account.macos-upgrade-complete';

  AccountUpgrade._(
    this._account,
    this._reference,
    this._generation,
    this.deferred,
  );

  final AccountConnection _account;
  final _ServerReference _reference;
  final int _generation;
  final bool deferred;

  String get origin => _reference.origin;
  bool get _matches =>
      _account._profileGeneration == _generation &&
      _account._selection?.reference == _reference;
  bool get canContinue => _matches && _account.canConnect;

  static Future<AccountUpgrade?> find(AccountConnection account) async {
    final generation = account._profileGeneration;
    final reference = account._selection?.reference;
    if (!account.capabilities.contains(AccountCapability.sessionUpgrade) ||
        !account.canConnect ||
        !account.canSignIn ||
        reference == null) {
      return null;
    }
    final preferences = account._preferences;
    try {
      if (await preferences.getString(AccountUpgrade.completeKey) ==
          reference.digest) {
        return null;
      }
      if ((await account._history.prefill(reference.digest)).isEmpty &&
          !(await account.recentLogins()).any(
            (login) =>
                login.origin == reference.origin &&
                login.digest == reference.digest &&
                login.administrator == reference.administrator,
          )) {
        return null;
      }
      final deferred =
          await preferences.getString(AccountUpgrade.deferredKey) ==
          reference.digest;
      final upgrade = AccountUpgrade._(
        account,
        reference,
        generation,
        deferred,
      );
      if (await account._platform.canSetUpSession() && upgrade.canContinue) {
        return upgrade;
      }
    } on Exception {
      // Ordinary sign-in remains available when discovery fails.
    }
    return null;
  }

  Future<void> defer() async {
    if (!canContinue) return;
    await _mark(AccountUpgrade.deferredKey);
  }

  Future<void> _mark(String key) async {
    try {
      await _account._preferences.setString(key, _reference.digest);
    } on Exception {
      // The marker controls future prompts only.
    }
  }

  Future<bool?> complete(int owner) async {
    bool current() => _matches && _account.session == owner;
    if (!current()) return null;
    final bool verified;
    try {
      verified = await _account._platform.verifySavedSession(owner);
    } on Exception {
      return current() ? false : null;
    }
    if (!current()) return null;
    if (verified) await _mark(AccountUpgrade.completeKey);
    return current() ? verified : null;
  }
}
