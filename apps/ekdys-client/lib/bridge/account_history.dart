part of 'account_connection.dart';

typedef RecentLogin = ({
  String account,
  String? loginName,
  String origin,
  bool administrator,
  String digest,
  String profile,
  String? sharedProfile,
});

/// Stores public hints only. Adapter capabilities filter the picker, never a write.
final class _LoginHistory {
  factory _LoginHistory(AccountPreferences storage) =>
      _stores[storage] ??= _LoginHistory._(storage);

  _LoginHistory._(this._preferences);

  static final _stores = Expando<_LoginHistory>();
  final AccountPreferences _preferences;
  static const _recentAccountKey = 'account.recent-id';
  static const _recentLoginsKey = 'account.recent-logins';
  static const _recentLoginLimit = 8;
  Future<void> _pending = Future.value();

  Future<void> get settled => _pending;

  // A preference write can outlive its window. The queue always advances,
  // but a failed removal must still be reported to its caller.
  Future<T> _enqueue<T>(Future<T> Function() write) {
    final result = _pending.then((_) => write());
    _pending = result.then<void>((_) {}, onError: (Object _) {});
    return result;
  }

  Future<void> _hint(Future<void> Function() write) {
    _enqueue(write);
    return _pending;
  }

  Future<void> submit(String digest, String account) => _hint(
    () => _preferences.setString(_recentAccountKey, '$digest:$account'),
  );

  Future<String> prefill(String digest) async {
    try {
      await _pending;
      final value = await _preferences.getString(_recentAccountKey);
      final prefix = '$digest:';
      if (value != null &&
          value.length <= prefix.length + 254 &&
          value.startsWith(prefix)) {
        final account = value.substring(prefix.length);
        if (AccountConnection._validLoginName(account)) return account;
      }
    } on Object {
      // A preference read failure leaves the field empty.
    }
    return '';
  }

  Future<List<RecentLogin>> read() async {
    await _pending;
    return _read();
  }

  Future<List<RecentLogin>> _read() async {
    final entries = await _preferences.getStringList(_recentLoginsKey);
    return [
      for (final entry in (entries ?? const <String>[]).take(_recentLoginLimit))
        ?_decodeRecentLogin(entry),
    ];
  }

  static RecentLogin? _decodeRecentLogin(String entry) {
    if (entry.length > AccountConnection.maxProfileBytes * 2 + 1024) {
      return null;
    }
    try {
      final decoded = jsonDecode(entry);
      if (decoded
          case {
            'account': final String account,
            'origin': final String origin,
            'administrator': final bool administrator,
            'digest': final String digest,
            'profile': final String profile,
          }
          when AccountConnection._accountId.hasMatch(account) &&
              isSha256Hex(digest) &&
              origin.startsWith('https://') &&
              origin.length <= AccountConnection.maxOriginLength &&
              AccountConnection._validProfileSize(utf8.encode(profile))) {
        final name = decoded['loginName'];
        final shared = decoded['sharedProfile'];
        return (
          account: account,
          loginName: name is String && AccountConnection._validLoginName(name)
              ? name
              : null,
          origin: origin,
          administrator: administrator,
          digest: digest,
          profile: profile,
          sharedProfile:
              shared is String &&
                  shared.length <= AccountConnection.maxProfileBytes + 64
              ? shared
              : null,
        );
      }
    } on FormatException {
      return null;
    }
    return null;
  }

  Future<void> _writeRecentLogins(Iterable<RecentLogin> logins) =>
      _preferences.setStringList(_recentLoginsKey, [
        for (final login in logins.take(_recentLoginLimit))
          jsonEncode({
            'account': login.account,
            if (login.loginName != null) 'loginName': login.loginName,
            'origin': login.origin,
            'administrator': login.administrator,
            'digest': login.digest,
            'profile': login.profile,
            if (login.sharedProfile != null)
              'sharedProfile': login.sharedProfile,
          }),
      ]);

  Future<void> remember(
    _ServerConfiguration configuration,
    String account,
    String? loginName, {
    required bool Function() current,
  }) => _hint(() async {
    final selection = configuration.selection;
    final reference = selection.reference;
    final logins = await _read();
    if (!current()) return;
    bool matches(RecentLogin login) =>
        login.account == account && login.digest == reference.digest;
    final previous = logins.where(matches).firstOrNull;
    await _writeRecentLogins([
      (
        account: account,
        loginName: loginName ?? previous?.loginName,
        origin: reference.origin,
        administrator: reference.administrator,
        digest: reference.digest,
        profile: selection.profile,
        sharedProfile: configuration.selectedEntry == null
            ? null
            : configuration.stored,
      ),
      ...logins.where((login) => !matches(login)),
    ]);
  });

  Future<bool> remove({
    required Set<String> digests,
    String? account,
    required Future<void> Function(RecentLogin) forgetNative,
  }) => _enqueue(() async {
    final logins = await _read();
    bool matches(RecentLogin login) =>
        digests.contains(login.digest) &&
        (account == null || login.account == account);
    final removed = logins.where(matches).toList();
    if (account != null && removed.isEmpty) return false;
    for (final login in removed) {
      await forgetNative(login);
    }
    final prefill = await _preferences.getString(_recentAccountKey);
    if (prefill != null &&
        (account == null
            ? digests.any((digest) => prefill.startsWith('$digest:'))
            : removed.any(
                (login) =>
                    prefill == '${login.digest}:${login.account}' ||
                    prefill == '${login.digest}:${login.loginName}',
              ))) {
      await _preferences.remove(_recentAccountKey);
    }
    if (removed.isNotEmpty) {
      await _writeRecentLogins(logins.where((login) => !matches(login)));
    }
    return removed.isNotEmpty;
  });
}
