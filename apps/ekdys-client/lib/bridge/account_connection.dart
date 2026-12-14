import 'dart:async';
import 'dart:convert';
import 'dart:io' show InternetAddress, InternetAddressType;

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../account/account_avatar.dart';
import '../bounded_json.dart';
import '../display_text.dart';
import '../sha256.dart';
import 'account_platform.dart';
import 'cli_connection.dart';
import 'plugin_logo.dart';
import 'plugin_metadata.dart';
import 'registration_mail_template.dart';
import 'server_announcement.dart';
import 'server_plugin_selection.dart';

part 'account_devices.dart';
part 'server_management.dart';
part 'server_network.dart';
part 'server_plugin_management.dart';
part 'server_registration.dart';
part 'server_users.dart';

enum ServerStatus {
  unconfigured,
  saved,
  restoreFailed,
  checking,
  checkFailed,
  checked,
}

enum ServerEntry { account, administrator }

typedef ServerImportPreview = ({
  String origin,
  String? certificate,
  bool disconnectsAccount,
});
typedef MacOSAccountUpgrade = ({String origin, String digest, bool deferred});

enum AvatarSubmission { published, pending, declined }

enum ProfileReviewState { none, published, pending, rejected, withdrawn }

class ProfileModeration {
  ProfileModeration._(
    this.avatar,
    this.nickname,
    this._avatarWait,
    this._nicknameWait,
    this.submission,
  );
  final ProfileReviewState avatar, nickname;
  final int _avatarWait, _nicknameWait;
  final String? submission;
  final _elapsed = Stopwatch()..start();
  int get avatarWait =>
      (_avatarWait - _elapsed.elapsed.inSeconds).clamp(0, _avatarWait);
  int get nicknameWait =>
      (_nicknameWait - _elapsed.elapsed.inSeconds).clamp(0, _nicknameWait);
  static ProfileModeration parse(Object? raw) {
    if (raw
        case {
          'avatar': final String avatar,
          'nickname': final String nickname,
          'avatarWait': final int aw,
          'nicknameWait': final int nw,
          'submission': final submission,
        }
        when raw.length == 5 &&
            aw >= 0 &&
            aw <= 60 &&
            nw >= 0 &&
            nw <= 60 &&
            {'none', 'published', 'rejected'}.contains(nickname) &&
            (avatar == 'pending'
                ? submission is String &&
                      RegExp(r'^[0-9a-f]{32}$').hasMatch(submission)
                : submission == null)) {
      return ProfileModeration._(
        ProfileReviewState.values.byName(avatar),
        ProfileReviewState.values.byName(nickname),
        aw,
        nw,
        submission as String?,
      );
    }
    throw const FormatException('account_profile_invalid');
  }
}

enum SessionStorageIssue { unavailable, signingRequired }

typedef RecentLogin = ({
  String account,
  String? loginName,
  String origin,
  bool administrator,
  String digest,
  String profile,
  String? sharedProfile,
});

typedef _ServerReference = ({
  String origin,
  String digest,
  bool passwordOnly,
  bool administrator,
  bool registration,
});
typedef _ServerSelection = ({_ServerReference reference, String profile});
typedef _ServerConfiguration = ({
  _ServerSelection selection,
  Map<ServerEntry, _ServerSelection> entries,
  List<String> administratorSelectors,
  bool? registrationMailConfigured,
  bool? registrationApprovalRequired,
  ServerEntry? selectedEntry,
  String stored,
});

final class AccountSwitchTarget {
  AccountSwitchTarget._(this._configuration, this.login);
  _ServerConfiguration _configuration;
  final RecentLogin? login;
}

/// The native owner holds the authenticated CLI channel; this holds only its identity.
final class AccountConnection extends ChangeNotifier {
  AccountConnection({
    required this.runtime,
    required this.capabilities,
    SharedPreferencesAsync? storage,
  }) {
    _storage = storage;
    if (supported) _platform.setMethodCallHandler(_handle);
  }

  late final _platform = AccountChannel(capabilities, () => session);
  // Native account exchanges have a 15-second I/O deadline. Bound the
  // additional wait for the platform reply and child exit as well.
  static const _nativeReplyTimeout = Duration(seconds: 18);
  final Set<AccountCapability> capabilities;
  bool get supported => capabilities.contains(AccountCapability.ordinarySignIn);
  bool get _administratorSignIn =>
      capabilities.contains(AccountCapability.administratorSignIn);
  bool get _accountEmail =>
      capabilities.contains(AccountCapability.accountEmail);
  String? get _accountPluginLibrary =>
      capabilities.contains(AccountCapability.accountWorkspace)
      ? runtime.pluginDirectory
      : null;

  static const _publicProfileKey = 'server.public-profile';
  static const _recentAccountKey = 'account.recent-id';
  static const _recentLoginsKey = 'account.recent-logins';
  static const _macOSUpgradeDeferredKey = 'account.macos-upgrade-deferred';
  static const _macOSUpgradeCompleteKey = 'account.macos-upgrade-complete';
  static const _recentLoginLimit = 8;
  static const maxProfileBytes = 131072;
  static const maxOriginLength = 267;
  static final _accountId = RegExp(r'^user:[0-9a-f]{32}$');
  static final _mailbox = RegExp(r'^[!-?A-~]+@[!-?A-~]+$');
  static bool validAccountMailbox(String value) =>
      value.length <= 254 && _mailbox.hasMatch(value);
  static bool _validLoginName(String value) =>
      _accountId.hasMatch(value) || validAccountMailbox(value);

  static bool _validProfileSize(Uint8List bytes) =>
      bytes.isNotEmpty && bytes.length <= maxProfileBytes;
  final CliConnection runtime;
  late final devices = AccountDevices(this);
  SharedPreferencesAsync? _storage;
  SharedPreferencesAsync get _preferences =>
      _storage ??= SharedPreferencesAsync();
  bool get serverAvailable => runtime.serverProfileAvailable;
  bool get canCheck => !_disposed && serverAvailable && !runtime.busy && !busy;
  bool get canConnect => canCheck && id == null;
  int _attempt = 0;
  int? _active;
  _ServerSelection? _signInSelection;
  bool _signInEnded = false;
  bool _disposed = false;
  Future<void>? _closing;
  Future<bool>? _profileTask;
  Future<void>? _recentAccountWrite;
  String? _submittedLoginName;
  bool _nativeBusy = false;
  Completer<void>? _channelChange;
  SessionStorageIssue? _sessionStorageIssue;
  SessionStorageIssue? get sessionStorageIssue => _sessionStorageIssue;
  bool get busy => _nativeBusy || _profileTask != null || _closing != null;
  _ServerConfiguration? _configuration;
  _ServerSelection? get _selection => _configuration?.selection;
  String? get origin => _selection?.reference.origin;
  ServerEntry? get selectedEntry => _configuration?.selectedEntry;
  bool get sharedServerProfile => selectedEntry != null;
  String? get serverOrigin =>
      _configuration?.entries[ServerEntry.account]?.reference.origin ?? origin;
  bool get hasAccountProfile => _selection?.reference.passwordOnly ?? false;
  bool get canVerifyProfile => _selection != null;
  Map<String, dynamic> get publicServerFields {
    final profile =
        _configuration?.entries[ServerEntry.account]?.profile ??
        _selection?.profile;
    return profile == null
        ? const {}
        : jsonDecode(profile) as Map<String, dynamic>;
  }

  bool get canForget =>
      _selection != null || _profileStatus == ServerStatus.restoreFailed;
  ServerStatus _profileStatus = ServerStatus.unconfigured;
  ServerStatus get profileStatus => _profileStatus;
  String? _id;
  String? get id => _id;
  ServerManagement? _management;
  ServerManagement? get management => _management;
  bool get administrator => id != null && _management != null;
  bool get administratorProfile => _selection?.reference.administrator == true;
  bool get canSignIn =>
      supported &&
      hasAccountProfile &&
      (!administratorProfile || _administratorSignIn);
  bool isCurrentLogin(RecentLogin login) =>
      id == login.account && _selection?.reference.digest == login.digest;
  bool get canRegister =>
      _accountEmail && (_selection?.reference.registration ?? false);
  String? _mailboxAddress;
  String? get mailbox => id == null ? null : _mailboxAddress;
  String? _nickname;
  String? get nickname => id == null ? null : _nickname;
  AccountAvatarImage? _avatar;
  AccountAvatarImage? get avatar => id == null ? null : _avatar;
  int? get session => id == null ? null : _active;
  (String, String)? get authenticatedAccount =>
      switch ((id, _selection?.reference.digest)) {
        (final String user, final String digest) => (user, digest),
        _ => null,
      };

  void _replaceAvatar(AccountAvatarImage? next) {
    final previous = _avatar;
    _avatar = next;
    previous?.dispose();
  }

  ProfileModeration? _moderation;
  ProfileModeration? get moderation => id == null ? null : _moderation;

  void _clearSession() {
    _active = null;
    _id = null;
    _management = null;
    _clearProfile();
  }

  void _clearProfile() {
    _moderation = null;
    _mailboxAddress = null;
    _nickname = null;
    _replaceAvatar(null);
  }

  Future<void> _handle(MethodCall call) async {
    switch (call) {
      case MethodCall(
            method: 'accountSubmitted',
            arguments: {
              'attempt': final int attempt,
              'id': final String account,
            },
          )
          when (call.arguments as Map).length == 2:
        final selection = _signInSelection;
        if (_disposed ||
            !_nativeBusy ||
            _attempt != attempt ||
            selection == null ||
            !_validLoginName(account)) {
          return;
        }
        _submittedLoginName = account;
        await (_recentAccountWrite = _saveRecentAccount(selection, account));
      case MethodCall(method: 'ended', arguments: final int attempt):
        if (_signInSelection != null && _attempt == attempt) {
          _signInEnded = true;
        }
        if (_active != attempt) return;
        _clearSession();
        _changed();
      case MethodCall(method: final method, arguments: final int attempt)
          when method == 'sessionStorageUnavailable' ||
              method == 'sessionSigningRequired':
        if (_active == attempt ||
            (_signInSelection != null && _attempt == attempt)) {
          _sessionStorageIssue = method == 'sessionSigningRequired'
              ? SessionStorageIssue.signingRequired
              : SessionStorageIssue.unavailable;
          _changed();
        }
      default:
        throw MissingPluginException();
    }
  }

  Future<void> _saveRecentAccount(
    _ServerSelection selection,
    String account,
  ) async {
    try {
      await _recentAccountWrite;
      await _preferences.setString(
        _recentAccountKey,
        '${selection.reference.digest}:$account',
      );
    } on Object {
      // Account prefill is optional and independent of authentication.
    }
  }

  Future<String> _recentAccount(_ServerSelection selection) async {
    try {
      await _recentAccountWrite;
      final value = await _preferences.getString(_recentAccountKey);
      final prefix = '${selection.reference.digest}:';
      if (value != null &&
          value.length <= prefix.length + 254 &&
          value.startsWith(prefix)) {
        final account = value.substring(prefix.length);
        if (_validLoginName(account)) return account;
      }
    } on Object {
      // A preference read failure leaves the field empty.
    }
    return '';
  }

  Future<MacOSAccountUpgrade?> macOSAccountUpgrade() async {
    final selection = _selection;
    if (!capabilities.contains(AccountCapability.keychainUpgrade) ||
        !canConnect ||
        !hasAccountProfile ||
        selection == null) {
      return null;
    }
    final reference = selection.reference;
    try {
      if (await _preferences.getString(_macOSUpgradeCompleteKey) ==
          reference.digest) {
        return null;
      }
      if ((await _recentAccount(selection)).isEmpty &&
          !(await recentLogins()).any(
            (login) =>
                login.origin == reference.origin &&
                login.digest == reference.digest,
          )) {
        return null;
      }
      final deferred =
          await _preferences.getString(_macOSUpgradeDeferredKey) ==
          reference.digest;
      final available = await _platform.invokeMethod<bool>(
        'canSetUpKeychainLogin',
      );
      if (available == true && canConnect && _selection == selection) {
        return (
          origin: reference.origin,
          digest: reference.digest,
          deferred: deferred,
        );
      }
    } on Exception {
      // The usual login flow remains available if the migration check fails.
    }
    return null;
  }

  bool canContinueMacOSUpgrade(MacOSAccountUpgrade upgrade) =>
      canConnect && _selection?.reference.digest == upgrade.digest;

  Future<void> deferMacOSUpgrade(MacOSAccountUpgrade upgrade) async {
    if (!canContinueMacOSUpgrade(upgrade)) return;
    try {
      await _preferences.setString(_macOSUpgradeDeferredKey, upgrade.digest);
    } on Exception {
      // Dismissing the current prompt does not require a preference write.
    }
  }

  Future<bool> completeMacOSUpgrade(
    MacOSAccountUpgrade upgrade,
    int owner,
  ) async {
    if (!capabilities.contains(AccountCapability.keychainUpgrade) ||
        _disposed ||
        session != owner) {
      return false;
    }
    try {
      final verified = await _platform.invokeMethod<bool>(
        'verifySavedSession',
        owner,
      );
      if (verified != true || _disposed || session != owner) return false;
    } on Exception {
      return false;
    }
    try {
      await _preferences.setString(_macOSUpgradeCompleteKey, upgrade.digest);
    } on Exception {
      // Read-back already confirmed the stored session independently.
    }
    return !_disposed && session == owner;
  }

  Future<List<RecentLogin>> recentLogins({bool strict = false}) async {
    try {
      final entries = await _preferences.getStringList(_recentLoginsKey);
      return [
        for (final entry in (entries ?? const <String>[]).take(
          _recentLoginLimit,
        ))
          if (_decodeRecentLogin(entry) case final login?
              when !login.administrator || _administratorSignIn)
            login,
      ];
    } on Object {
      if (strict) rethrow;
      return const [];
    }
  }

  static RecentLogin? _decodeRecentLogin(String entry) {
    if (entry.length > maxProfileBytes * 2 + 1024) return null;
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
          when _accountId.hasMatch(account) &&
              isSha256Hex(digest) &&
              origin.startsWith('https://') &&
              origin.length <= maxOriginLength &&
              _validProfileSize(utf8.encode(profile))) {
        final name = decoded['loginName'];
        final shared = decoded['sharedProfile'];
        return (
          account: account,
          loginName: name is String && _validLoginName(name) ? name : null,
          origin: origin,
          administrator: administrator,
          digest: digest,
          profile: profile,
          sharedProfile:
              shared is String && shared.length <= maxProfileBytes + 64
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

  Future<void> _rememberLogin(
    _ServerSelection selection,
    String account,
    String? loginName,
  ) async {
    final reference = selection.reference;
    try {
      final logins = await recentLogins(strict: true);
      if (_disposed || id != account || !identical(_selection, selection)) {
        return;
      }
      final previous = logins
          .where(
            (login) =>
                login.account == account && login.digest == reference.digest,
          )
          .firstOrNull;
      await _writeRecentLogins([
        (
          account: account,
          loginName: loginName ?? previous?.loginName,
          origin: reference.origin,
          administrator: reference.administrator,
          digest: reference.digest,
          profile: selection.profile,
          sharedProfile: sharedServerProfile ? _configuration?.stored : null,
        ),
        ...logins.where(
          (login) =>
              login.account != account || login.digest != reference.digest,
        ),
      ]);
    } on Object {
      // The server has already authenticated this session.
    }
  }

  Future<bool> removeRecentLogin(RecentLogin login) async {
    if (session == null || isCurrentLogin(login)) return false;
    var removed = false;
    await _runProfile(() async {
      final logins = await recentLogins(strict: true);
      final retained = logins
          .where(
            (saved) =>
                saved.account != login.account || saved.digest != login.digest,
          )
          .toList();
      if (retained.length != logins.length && !_disposed) {
        await _recentAccountWrite;
        final prefill = await _preferences.getString(_recentAccountKey);
        if (prefill == '${login.digest}:${login.loginName ?? login.account}') {
          await _preferences.remove(_recentAccountKey);
        }
        if (supported) {
          await _platform.invokeMethod<void>('forgetRecentLogin', {
            'id': login.account,
            'digest': login.digest,
          });
        }
        await _writeRecentLogins(retained);
        removed = true;
      }
    }, allowActive: true);
    return removed;
  }

  Future<bool> selectRecentLogin(RecentLogin login) {
    if (!canConnect) return Future.value(false);
    return _runProfile(() async {
      final configuration = await _recentConfiguration(login);
      if (!_disposed) await _saveConfiguration(configuration);
    });
  }

  Future<_ServerConfiguration> _recentConfiguration(RecentLogin login) async {
    final selection = await _readSelection(
      utf8.encode(login.profile),
      requireAccount: true,
    );
    final reference = selection.reference;
    if (reference.digest != login.digest ||
        reference.origin != login.origin ||
        reference.administrator != login.administrator ||
        (reference.administrator && !_administratorSignIn)) {
      throw const FormatException('server_profile_response_invalid');
    }
    if (login.sharedProfile case final stored?) {
      final shared = await _readConfiguration(
        utf8.encode(stored),
        requireAccount: true,
        restoring: true,
      );
      if (shared.selectedEntry case final entry?) {
        final resolved = await _discoverConfiguration(shared);
        if (resolved.entries[entry]?.reference != reference) {
          throw const FormatException('server_profile_response_invalid');
        }
        return _chooseEntry(resolved, entry);
      }
      throw const FormatException('server_profile_response_invalid');
    }
    final configuration = _configuration;
    final entry = configuration?.entries.entries
        .where((entry) => entry.value.reference == reference)
        .firstOrNull;
    return configuration != null && entry != null
        ? _chooseEntry(configuration, entry.key)
        : _singleSelection(selection);
  }

  Future<AccountSwitchTarget?> prepareSwitch({
    RecentLogin? login,
    Uint8List? profile,
    Future<bool> Function(ServerImportPreview)? confirm,
  }) async {
    final owner = session;
    if (owner == null || !canCheck) return null;
    AccountSwitchTarget? result;
    await _runProfile(() async {
      final current = _configuration!;
      final target = profile != null
          ? await _discoverIfShared(
              await _readConfiguration(profile, requireAccount: true),
            )
          : login != null
          ? await _recentConfiguration(login)
          : current.selectedEntry == ServerEntry.administrator &&
                current.entries.containsKey(ServerEntry.account)
          ? _chooseEntry(current, ServerEntry.account)
          : current;
      final selection = target.selection;
      if (!selection.reference.passwordOnly ||
          (selection.reference.administrator && !_administratorSignIn) ||
          session != owner) {
        return;
      }
      if (confirm != null && !await confirm(_preview(target))) return;
      if (session == owner && !_disposed) {
        result = AccountSwitchTarget._(target, login);
      }
    }, allowActive: true);
    return result;
  }

  Future<_ServerConfiguration> _discoverIfShared(
    _ServerConfiguration configuration,
  ) async => configuration.selectedEntry != null
      ? _discoverConfiguration(configuration)
      : configuration;

  Future<bool> checkSwitchTarget(AccountSwitchTarget target) async {
    if (!canCheck || session == null) return false;
    final configuration = target._configuration;
    final selection = configuration.selection;
    return _runProfile(() async {
      if (configuration.selectedEntry == ServerEntry.account &&
          identical(configuration.entries, _configuration?.entries)) {
        final verified = await _discoverConfiguration(configuration);
        if (verified.selection.reference != selection.reference) {
          throw const FormatException('server_profile_response_invalid');
        }
        target._configuration = verified;
        return;
      }
      if (await _verifyPublicProfile(
            utf8.encode(selection.profile),
            selection.reference.origin,
          ) !=
          selection.reference) {
        throw const FormatException('server_profile_response_invalid');
      }
    }, allowActive: true);
  }

  Future<void> _saveConfiguration(_ServerConfiguration configuration) async {
    await _writeProfile(
      () => _preferences.setString(_publicProfileKey, configuration.stored),
    );
    _applyConfiguration(configuration);
  }

  Uint8List? exportServerLoginProfile() {
    final configuration = _configuration;
    if (configuration == null || !hasAccountProfile) return null;
    final fields = jsonDecode(configuration.stored) as Map<String, dynamic>;
    // selectedEntry belongs to this installation's preferences. The exported
    // file uses the existing administrator-supplied public format.
    fields.remove('selectedEntry');
    final bytes = utf8.encode('${jsonEncode(fields)}\n');
    return _validProfileSize(bytes) ? bytes : null;
  }

  Future<bool> saveServer(
    String? origin,
    Uint8List profile, {
    bool requireAccount = false,
    Future<bool> Function(ServerImportPreview)? confirm,
  }) async {
    if (!canCheck) return false;
    final owner = session;
    if (!_validProfileSize(profile)) {
      throw const FormatException('server_profile_size');
    }
    final bytes = Uint8List.fromList(profile);
    var saved = false;
    await _runProfile(() async {
      final configuration = await _readConfiguration(
        bytes,
        requireAccount: requireAccount,
      );
      final selection = configuration.selection;
      if (origin != null && selection.reference.origin != origin) {
        throw PlatformException(code: 'server_origin_mismatch');
      }
      final same = owner != null && _sameServerConfiguration(configuration);
      if (confirm != null) {
        final approved = await confirm(
          _preview(configuration, disconnectsAccount: owner != null && !same),
        );
        if (!approved) return;
      }
      if (_disposed || session != owner) return;
      if (owner == null) {
        await _saveConfiguration(configuration);
      } else if (!same) {
        // Commit the validated public profile before retiring the old connection.
        // A failed preference write leaves the authenticated session intact.
        await _writeProfile(
          () => _preferences.setString(_publicProfileKey, configuration.stored),
        );
        try {
          await _close();
        } on Exception {
          throw PlatformException(code: 'server_profile_replaced_close_failed');
        } finally {
          _applyConfiguration(configuration);
        }
      }
      saved = true;
    }, allowActive: true);
    return saved;
  }

  bool _sameServerConfiguration(_ServerConfiguration next) {
    final current = _configuration;
    if (current == null ||
        (current.selectedEntry == null) != (next.selectedEntry == null)) {
      return false;
    }
    if (next.selectedEntry == null) {
      return current.selection.reference == next.selection.reference;
    }
    // Discovery adds role-specific routes. Compare the original public trust settings.
    Map<String, dynamic> publicFields(_ServerConfiguration config) =>
        (jsonDecode(config.stored) as Map)['account'] as Map<String, dynamic>;
    return mapEquals(publicFields(current), publicFields(next));
  }

  ServerImportPreview _preview(
    _ServerConfiguration configuration, {
    bool disconnectsAccount = false,
  }) {
    final selection =
        configuration.entries[ServerEntry.account] ?? configuration.selection;
    final fields = jsonDecode(selection.profile) as Map<String, dynamic>;
    final certificate = fields['certificate'];
    return (
      origin: selection.reference.origin,
      disconnectsAccount: disconnectsAccount,
      certificate: certificate is String && isSha256Hex(certificate)
          ? certificate
          : null,
    );
  }

  Future<bool> restoreServer() {
    if (!canConnect) return Future.value(false);
    return _runProfile(() async {
      late final _ServerConfiguration? configuration;
      try {
        final profile = await _preferences.getString(_publicProfileKey);
        if (profile != null && profile.length > maxProfileBytes + 64) {
          throw const FormatException('server_profile_size');
        }
        configuration = profile == null
            ? null
            : await _readConfiguration(utf8.encode(profile), restoring: true);
      } on Object {
        _profileStatus = ServerStatus.restoreFailed;
        return;
      }
      _applyConfiguration(configuration);
    });
  }

  Future<bool> recheckConnection() async {
    final selection = _selection;
    if (!canCheck || selection == null) {
      return false;
    }
    if (id != null && !administrator) {
      return _recheckActiveAccount();
    }
    final previousStatus = _profileStatus;
    final checked = await _runProfile(
      () async {
        try {
          final original = _configuration!;
          final discover = original.selectedEntry != null && id == null;
          final resolved = discover
              ? await _discoverConfiguration(original)
              : original;
          final selected = resolved.selection;
          if (!discover) {
            final verified = await _verifyPublicProfile(
              utf8.encode(selected.profile),
              selected.reference.origin,
            );
            if (verified != selected.reference) {
              throw const FormatException('server_profile_response_invalid');
            }
          }
          _configuration = resolved;
          _profileStatus = ServerStatus.checked;
        } on Object catch (error) {
          _profileStatus =
              error is CliOperationError &&
                  error.code == 'gui_request_cancelled'
              ? previousStatus
              : ServerStatus.checkFailed;
          rethrow;
        }
      },
      checking: true,
      allowActive: true,
    );
    return checked && !_disposed;
  }

  Future<bool> _recheckActiveAccount() async {
    _profileStatus = ServerStatus.checking;
    try {
      final verified = await checkSession();
      _profileStatus = verified
          ? ServerStatus.checked
          : ServerStatus.checkFailed;
      return verified;
    } catch (_) {
      _profileStatus = ServerStatus.checkFailed;
      rethrow;
    } finally {
      _changed();
    }
  }

  Future<void> forget() async {
    if (!canForget) return;
    await _runProfile(() async {
      if (supported &&
          (hasAccountProfile || _profileStatus == ServerStatus.restoreFailed)) {
        try {
          await _platform.invokeMethod<void>('forgetLogin');
        } on MissingPluginException {
          // This adapter has no persisted login.
        }
      }
      if (_selection case final selection?) {
        final logins = await recentLogins(strict: true);
        final digests = {
          selection.reference.digest,
          for (final entry
              in _configuration?.entries.values ?? const <_ServerSelection>[])
            entry.reference.digest,
        };
        final retained = logins
            .where((login) => !digests.contains(login.digest))
            .toList();
        if (retained.length != logins.length) {
          if (supported) {
            for (final login in logins.where(
              (login) => digests.contains(login.digest),
            )) {
              await _platform.invokeMethod<void>('forgetRecentLogin', {
                'id': login.account,
                'digest': login.digest,
              });
            }
          }
          await _writeProfile(() => _writeRecentLogins(retained));
        }
      }
      await _writeProfile(() => _preferences.remove(_publicProfileKey));
      _applyConfiguration(null);
    });
  }

  void _applyConfiguration(_ServerConfiguration? configuration) {
    _configuration = configuration;
    _profileStatus = configuration == null
        ? ServerStatus.unconfigured
        : ServerStatus.saved;
  }

  Future<void> _writeProfile(Future<void> Function() write) async {
    try {
      await write();
    } on Object {
      throw PlatformException(code: 'server_profile_store_failed');
    }
  }

  Future<bool> _runProfile(
    Future<void> Function() operation, {
    bool checking = false,
    bool allowActive = false,
  }) {
    if (_disposed || busy || (id != null && !allowActive)) {
      return Future.value(false);
    }
    final task = Future<bool>.microtask(() async {
      try {
        await operation();
        return true;
      } on CliOperationError catch (error) {
        throw PlatformException(code: error.code);
      } finally {
        _profileTask = null;
        _changed();
      }
    });
    _profileTask = task;
    if (checking) _profileStatus = ServerStatus.checking;
    _changed();
    return task;
  }

  _ServerConfiguration _singleSelection(_ServerSelection selection) => (
    selection: selection,
    entries: const {},
    administratorSelectors: const <String>[],
    registrationMailConfigured: null,
    registrationApprovalRequired: null,
    selectedEntry: null,
    stored: selection.profile,
  );

  _ServerConfiguration _chooseEntry(
    _ServerConfiguration configuration,
    ServerEntry entry,
  ) => (
    selection: configuration.entries[entry]!,
    entries: configuration.entries,
    administratorSelectors: configuration.administratorSelectors,
    registrationMailConfigured: configuration.registrationMailConfigured,
    registrationApprovalRequired: configuration.registrationApprovalRequired,
    selectedEntry: entry,
    stored: jsonEncode({
      ...jsonDecode(configuration.stored) as Map<String, dynamic>,
      'selectedEntry': entry.name,
    }),
  );

  Future<_ServerConfiguration> _readConfiguration(
    Uint8List bytes, {
    bool requireAccount = false,
    bool restoring = false,
  }) async {
    final source = utf8.decode(bytes);
    final fields = decodeBoundedObject(
      source,
      maxBytes: maxProfileBytes + (restoring ? 64 : 0),
      maxDepth: 3,
    );
    if (!fields.containsKey('formatVersion')) {
      return _singleSelection(
        await _readSelection(bytes, requireAccount: requireAccount),
      );
    }
    final hasSelected = restoring && fields.containsKey('selectedEntry');
    if (fields['formatVersion'] is! int ||
        fields['formatVersion'] != 1 ||
        !exactFields(fields, {
          'formatVersion',
          'account',
          if (hasSelected) 'selectedEntry',
        }) ||
        fields['account'] is! Map<String, dynamic>) {
      throw const FormatException('server_profile_invalid');
    }
    final account = fields['account'] as Map<String, dynamic>;
    if (account.keys.any(
      const {
        'account_role',
        'registration_authority',
        'registration_port',
      }.contains,
    )) {
      throw const FormatException('server_profile_invalid');
    }
    final primary = await _readSelection(
      utf8.encode(jsonEncode(account)),
      requireAccount: true,
    );
    if (primary.reference.administrator || primary.reference.registration) {
      throw const FormatException('server_profile_invalid');
    }
    final selected = hasSelected
        ? ServerEntry.values
              .where((entry) => entry.name == fields['selectedEntry'])
              .firstOrNull
        : ServerEntry.account;
    if (selected == null) throw const FormatException('server_profile_invalid');
    return (
      selection: primary,
      entries: {ServerEntry.account: primary},
      administratorSelectors: const <String>[],
      registrationMailConfigured: null,
      registrationApprovalRequired: null,
      selectedEntry: selected,
      stored: jsonEncode(fields),
    );
  }

  Future<_ServerConfiguration> _discoverConfiguration(
    _ServerConfiguration configuration,
  ) async {
    final source = jsonDecode(configuration.stored) as Map<String, dynamic>;
    final account = source['account'] as Map<String, dynamic>;
    final origin = account['origin'] as String;
    final address = Uri.parse(origin);
    late Map<String, dynamic> services;
    final base = utf8.encode(jsonEncode(account));
    final verified = await _verifyPublicProfile(
      base,
      origin,
      onServices: (value) => services = value,
      requireAccount: true,
    );
    if (verified.administrator || verified.registration) {
      throw const FormatException('server_profile_response_invalid');
    }
    final ports = {address.port};
    Map<String, dynamic>? route(String name) {
      if (!services.containsKey(name)) return null;
      final value = services[name];
      if (value is! Map<String, dynamic> ||
          !exactFields(value, {
            'port',
            'authority',
            if (name == 'registration') ...{
              'mailConfigured',
              if (value.containsKey('approvalRequired')) 'approvalRequired',
            },
            if (name == 'administrator') 'selectors',
          }) ||
          value['port'] is! int ||
          value['authority'] is! String ||
          (name == 'registration' &&
              (value['mailConfigured'] is! bool ||
                  (value.containsKey('approvalRequired') &&
                      value['approvalRequired'] is! bool)))) {
        throw const FormatException('server_profile_response_invalid');
      }
      final port = value['port'] as int;
      if (port < 1 || port > 65535 || !ports.add(port)) {
        throw const FormatException('server_profile_response_invalid');
      }
      return value;
    }

    final registration = route('registration');
    late final _ServerSelection primary;
    if (registration != null) {
      primary = await _readSelection(
        utf8.encode(
          jsonEncode({
            ...account,
            'registration_authority': registration['authority'],
            'registration_port': '${registration['port']}',
          }),
        ),
        requireAccount: true,
      );
      if (!primary.reference.registration ||
          primary.reference.origin != origin) {
        throw const FormatException('server_profile_response_invalid');
      }
    } else {
      primary = (reference: verified, profile: utf8.decode(base));
    }
    final entries = {ServerEntry.account: primary};
    var selectors = const <String>[];
    if (route('administrator') case final service?) {
      final raw = service['selectors'];
      if (raw is! List ||
          raw.isEmpty ||
          raw.length > 2 ||
          raw.toSet().length != raw.length ||
          !raw.every((item) => item is String && isSha256Hex(item))) {
        throw const FormatException('server_profile_response_invalid');
      }
      selectors = List<String>.unmodifiable(raw);
      final profile = {
        ...account,
        'origin': 'https://${address.host}:${service['port']}',
        'account_authority': service['authority'],
        'account_role': 'administrator',
      };
      final selection = await _readSelection(
        utf8.encode(jsonEncode(profile)),
        requireAccount: true,
      );
      if (!selection.reference.administrator ||
          selection.reference.registration ||
          selection.reference.origin != profile['origin']) {
        throw const FormatException('server_profile_response_invalid');
      }
      entries[ServerEntry.administrator] = selection;
    }
    final selected = entries.containsKey(configuration.selectedEntry)
        ? configuration.selectedEntry!
        : ServerEntry.account;
    return (
      selection: entries[selected]!,
      entries: entries,
      administratorSelectors: selectors,
      registrationMailConfigured: registration?['mailConfigured'] as bool?,
      registrationApprovalRequired: registration?['approvalRequired'] as bool?,
      selectedEntry: selected,
      stored: configuration.stored,
    );
  }

  Future<_ServerSelection> _readSelection(
    Uint8List bytes, {
    bool requireAccount = false,
  }) async => (
    reference: await _verifyPublicProfile(
      bytes,
      null,
      requireAccount: requireAccount,
    ),
    profile: utf8.decode(bytes),
  );

  Future<_ServerReference> _verifyPublicProfile(
    Uint8List profile,
    String? expectedOrigin, {
    bool requireAccount = false,
    void Function(Map<String, dynamic>)? onServices,
  }) async {
    if (!_validProfileSize(profile)) {
      throw const FormatException('server_profile_size');
    }
    final response = await runtime.requestServerProfile(
      profile,
      expectedOrigin: expectedOrigin,
      discoverServices: onServices != null,
    );
    final address = response['origin'];
    final digest = response['connectionSha256'];
    final password = response.containsKey('passwordOnly');
    final administrator = response.containsKey('administrator');
    final registration = response.containsKey('registration');
    if (!exactFields(response, {
          'status',
          'origin',
          'connectionSha256',
          if (password) 'passwordOnly',
          if (administrator) 'administrator',
          if (registration) 'registration',
          if (onServices != null) 'services',
        }) ||
        response['status'] != 'server_profile' ||
        address is! String ||
        address.length > maxOriginLength ||
        !address.startsWith('https://') ||
        (expectedOrigin != null && address != expectedOrigin) ||
        (password && response['passwordOnly'] != true) ||
        (administrator && (!password || response['administrator'] != true)) ||
        (registration &&
            (!password || administrator || response['registration'] != true)) ||
        digest is! String ||
        !isSha256Hex(digest)) {
      throw const FormatException('server_profile_response_invalid');
    }
    if (requireAccount && !password) {
      throw PlatformException(code: 'account_profile_required');
    }
    if (onServices != null) {
      final services = response['services'];
      if (services is! Map<String, dynamic> ||
          services.keys.any(
            (key) => !const {
              'registration',
              'application',
              'administrator',
            }.contains(key),
          )) {
        throw const FormatException('server_profile_response_invalid');
      }
      onServices(services);
    }
    return (
      origin: address,
      digest: digest,
      passwordOnly: password,
      administrator: administrator,
      registration: registration,
    );
  }

  Future<bool> signIn(
    Map<String, Object> labels, {
    String? account,
    Map<String, String>? emailLabels,
    bool? darkAppearance,
    AccountSwitchTarget? switchTarget,
  }) async {
    final configuration = switchTarget?._configuration ?? _configuration;
    if (configuration == null) return false;
    final fresh = switchTarget?.login == null;
    final selection = fresh
        ? configuration.entries[ServerEntry.account] ?? configuration.selection
        : configuration.selection;
    if (!selection.reference.passwordOnly ||
        (selection.reference.administrator && !_administratorSignIn)) {
      return false;
    }
    final administrator = selection.reference.administrator;
    final alternate =
        _administratorSignIn &&
            !administrator &&
            fresh &&
            configuration.administratorSelectors.isNotEmpty
        ? configuration.entries[ServerEntry.administrator]
        : null;
    return _begin(
      administrator ? 'signInAdministrator' : 'signIn',
      selection,
      {
        ...labels,
        'darkAppearance': ?darkAppearance,
        if (_accountEmail && !administrator && emailLabels != null) ...{
          'mailConfigured': ?configuration.registrationMailConfigured,
          'approvalRequired': ?configuration.registrationApprovalRequired,
        },
        if (alternate != null)
          'management': {
            'selectors': configuration.administratorSelectors,
            'profile': alternate.profile,
            'digest': alternate.reference.digest,
          },
      },
      administrator ? _acceptAdministrator : _acceptOrdinaryAccount,
      prefill: account,
      emailLabels: _accountEmail && !administrator ? emailLabels : null,
      switchTarget: switchTarget,
      administratorSelection: alternate,
    );
  }

  Future<bool> restoreAccount(Map<String, String> labels) async {
    if (sharedServerProfile && id == null) {
      try {
        if (!await recheckConnection()) return false;
      } on PlatformException {
        return false;
      } on FormatException {
        return false;
      }
    }
    final selection = _selection;
    if (selection == null ||
        !hasAccountProfile ||
        id != null ||
        (administratorProfile && !_administratorSignIn)) {
      return false;
    }
    try {
      return await _begin(
        administratorProfile ? 'resumeAdministrator' : 'resume',
        selection,
        labels,
        administratorProfile ? _acceptAdministrator : _acceptOrdinaryAccount,
      );
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
  }

  void _acceptOrdinaryAccount(Object response) {
    if (response case {'id': final String value, 'traffic': final sample}
        when response.length == 2 && _accountId.hasMatch(value)) {
      _validateTraffic(sample);
      _clearProfile();
      _management = null;
      _id = value;
    } else {
      throw const FormatException('account_response_invalid');
    }
  }

  Future<bool> _begin(
    String method,
    _ServerSelection selection,
    Map<String, Object> fields,
    void Function(Object) accept, {
    String? prefill,
    Map<String, String>? emailLabels,
    AccountSwitchTarget? switchTarget,
    _ServerSelection? administratorSelection,
  }) async {
    final previous = session;
    final previousConfiguration = _configuration;
    final switching = switchTarget != null;
    if (!supported || _disposed || busy || switching != (previous != null)) {
      return false;
    }
    final attempt = ++_attempt;
    final previousIssue = _sessionStorageIssue;
    _sessionStorageIssue = null;
    if (!switching) _active = attempt;
    _signInSelection = selection;
    _signInEnded = false;
    _submittedLoginName = null;
    _nativeBusy = true;
    _changed();
    try {
      final initialAccount =
          prefill != null && (prefill.isEmpty || _validLoginName(prefill))
          ? prefill
          : await _recentAccount(selection);
      if (_disposed || _attempt != attempt) return false;
      final response = await _platform.invokeMethod<Object>(method, {
        ...fields,
        'connectionSha256': selection.reference.digest,
        'publicProfile': selection.profile,
        'origin': selection.reference.origin,
        'initialAccount': initialAccount,
        'attempt': attempt,
        if (switching) 'switchFrom': previous,
        if (switchTarget?.login case final login?) 'restoreUser': login.account,
        'emailLabels': ?emailLabels,
        'pluginLibrary': ?_accountPluginLibrary,
      });
      if (_attempt != attempt || response == null) return false;
      if (_signInEnded) {
        await close();
        return false;
      }
      final promoted =
          administratorSelection != null &&
          response is Map &&
          response['role'] == 'administrator';
      final accepted = promoted ? administratorSelection : selection;
      if (promoted) {
        _acceptAdministrator(response);
      } else {
        accept(response);
      }
      _active = attempt;
      var configuration = switchTarget?._configuration ?? _configuration!;
      if (!identical(configuration.selection, accepted)) {
        final entry = promoted
            ? ServerEntry.administrator
            : ServerEntry.account;
        configuration = _chooseEntry(configuration, entry);
      }
      if (switchTarget != null || !identical(_configuration, configuration)) {
        _applyConfiguration(configuration);
        final stored = configuration.stored;
        if (stored != previousConfiguration?.stored) {
          try {
            await _writeProfile(
              () => _preferences.setString(_publicProfileKey, stored),
            );
          } on PlatformException {
            _sessionStorageIssue ??= SessionStorageIssue.unavailable;
          }
        }
        if (_active == attempt) _profileStatus = ServerStatus.checked;
      }
      if (id case final authenticated?) {
        await _rememberLogin(accepted, authenticated, _submittedLoginName);
      }
      return _active == attempt;
    } on FormatException {
      if (_attempt == attempt) await close();
      rethrow;
    } finally {
      if (_attempt == attempt) {
        if (id == null) _active = null;
        if (switching && _active != attempt) {
          _sessionStorageIssue = previousIssue;
        }
        _signInSelection = null;
        _nativeBusy = false;
        _changed();
      }
    }
  }

  void _acceptAdministrator(Object response) {
    if (response
        case {
          'id': final String user,
          'role': 'administrator',
          'status': final Map status,
        }
        when response.length == 3 && _accountId.hasMatch(user)) {
      _management = ServerManagement._(this, status);
      _clearProfile();
      _mailboxAddress = _management!.status['accountMailbox'] as String?;
      _id = user;
    } else {
      throw const FormatException('account_response_invalid');
    }
  }

  // Closing a session takes ownership of the channel until cancellation ends.
  Future<T> _withNativeChannel<T>(Future<T> Function() work) async {
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      return await work();
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<void> signOut() async {
    final owner = session;
    if (owner == null || busy) return;
    final selection = _selection;
    if (administrator && selection != null) {
      return _withNativeChannel(() async {
        await _platform.invokeMethod<void>('signOut', {
          'connectionSha256': selection.reference.digest,
          'publicProfile': selection.profile,
        });
        if (session == owner) await close();
      });
    }
    await _ordinaryRequest('signOut', (response) {
      _validateTraffic(response);
      _clearSession();
      return true;
    });
  }

  Future<bool> changePassword(Map<String, String> labels) async {
    final owner = session;
    if (owner == null || administrator || busy) return false;
    final attempt = _attempt;
    return _withNativeChannel(() async {
      final changed = await _platform.invokeMethod<bool>('changePassword', {
        ...labels,
        'attempt': owner,
      });
      // A confirmed rotation can end its own session before the method returns.
      return _attempt == attempt && changed == true;
    });
  }

  Future<bool> checkSession() async {
    return await _ordinaryRequest('checkSession', (response) {
          _validateTraffic(response);
          return true;
        }) ??
        false;
  }

  Future<AnnouncementDelivery?> readAnnouncement({
    required String? showing,
    required String? ack,
  }) async {
    final value = await _announcement({'ack': ack, 'showing': showing});
    return value == null ? null : AnnouncementDelivery.parse(value);
  }

  Future<AnnouncementHistory?> readAnnouncementHistory({String? rule}) async {
    if (rule != null && !announcementId(rule)) {
      throw const FormatException('announcement_history_invalid');
    }
    final value = await _announcement({
      'ack': null,
      'showing': null,
      'history': {'rule': rule},
    });
    return value == null ? null : AnnouncementHistory.parse(value, rule);
  }

  Future<Map?> _announcement(Map<String, Object?> request) async {
    final current = session;
    if (current == null || administrator || busy) return null;
    return _withNativeChannel(() async {
      final value = await _platform.invokeMethod<Map>('announcement', request);
      return session == current ? value : null;
    });
  }

  bool get hasWorkspaceSession =>
      session != null && _accountPluginLibrary != null;

  bool get hasDeviceSession => supported && session != null;

  Future<Map<String, dynamic>> workspace(
    int owner,
    Map<String, Object?> request,
  ) async {
    final operation = request['operation'];
    final deviceOperation =
        operation == 'presence' || operation == 'connection';
    final waitForChannel =
        operation == 'close' || (!deviceOperation && devices.syncing);
    if (waitForChannel && busy && session == owner) {
      final elapsed = Stopwatch()..start();
      const budget = Duration(seconds: 16);
      while (!_disposed && busy && session == owner) {
        final remaining = budget - elapsed.elapsed;
        if (remaining <= Duration.zero) {
          throw TimeoutException('account_workspace_unavailable');
        }
        // Other workspaces wake together. Only the first can claim the native
        // channel; its siblings keep the original deadline for their next turn.
        await (_channelChange ??= Completer<void>()).future.timeout(remaining);
      }
    }
    if (_disposed ||
        !(deviceOperation ? hasDeviceSession : hasWorkspaceSession) ||
        session != owner ||
        busy) {
      throw const CliOperationError('account_workspace_unavailable');
    }
    return _withNativeChannel(() async {
      try {
        final raw = await _platform
            .invokeMethod<String>('workspace', {
              'attempt': owner,
              'request': request,
            })
            .timeout(_nativeReplyTimeout);
        if (_disposed || session != owner || raw == null) {
          throw const CliOperationError('account_workspace_unavailable');
        }
        return decodeBoundedObject(raw, maxBytes: 16384, maxDepth: 12);
      } on TimeoutException {
        throw CliOperationError(
          request['operation'] == 'action'
              ? 'account_workspace_unknown'
              : 'account_workspace_transport',
        );
      } on PlatformException catch (error) {
        throw CliOperationError(switch (error.code) {
          'account_workspace_unavailable' ||
          'account_workspace_unknown' ||
          'gui_permission_state_unavailable' => error.code,
          _ when request['operation'] == 'action' =>
            'account_workspace_unknown',
          _ => 'account_workspace_transport',
        });
      }
    });
  }

  Future<T?> _ordinaryRequest<T>(
    String method,
    FutureOr<T> Function(Object? response) accept, {
    Object? argument,
  }) async {
    final owner = session;
    if (owner == null || administrator || busy) return null;
    return _withNativeChannel(() async {
      if (session != owner) return null;
      try {
        final response = await _platform.invokeMethod<Object>(method, argument);
        if (session != owner) return null;
        return await accept(response);
      } catch (_) {
        if (session == owner) await close();
        rethrow;
      }
    });
  }

  Future<bool> refreshProfile() async {
    return await _ordinaryRequest('profile', _acceptProfile) ?? false;
  }

  Future<bool> _acceptProfile(Object? response) async {
    if (response
        case {
          'nickname': final String saved,
          'mailbox': final String mailbox,
          'pixels': final Uint8List? pixels,
          'moderation': final moderation,
          'traffic': final traffic,
        }
        when response.length == 5 &&
            validAccountMailbox(mailbox) &&
            validNickname(saved)) {
      _validateTraffic(traffic);
      final status = ProfileModeration.parse(moderation);
      final owner = session;
      final image = pixels == null
          ? null
          : await AccountAvatarImage.decode(pixels);
      if (session != owner || _disposed) {
        image?.dispose();
        return false;
      }
      _replaceAvatar(image);
      _moderation = status;
      _mailboxAddress = mailbox;
      _nickname = saved.isEmpty ? null : saved;
      return true;
    }
    throw const FormatException('account_profile_invalid');
  }

  Future<AvatarSubmission?> setAvatar(Uint8List pixels) async {
    if (administrator) return null;
    AccountAvatarImage.validate(pixels);
    final owner = session;
    final submission = await _ordinaryRequest('setAvatar', (response) {
      if (response
          case {'published': final bool? published, 'traffic': final traffic}
          when response.length == 2) {
        _validateTraffic(traffic);
        return switch (published) {
          true => AvatarSubmission.published,
          false => AvatarSubmission.pending,
          null => AvatarSubmission.declined,
        };
      }
      throw const FormatException('account_profile_invalid');
    }, argument: pixels);
    if (submission == null || owner != session || !await refreshProfile()) {
      return null;
    }
    return submission;
  }

  Future<bool> setNickname(String value) async {
    if (!validNickname(value)) return false;
    return _editProfile('setNickname', value);
  }

  Future<bool> withdrawAvatar(String submission) async {
    if (moderation?.submission != submission) return false;
    return _editProfile('withdrawAvatar', submission);
  }

  Future<bool> _editProfile(String method, String value) async {
    final owner = session;
    final accepted = await _ordinaryRequest(method, (response) {
      if (response
          case {'accepted': final bool accepted, 'traffic': final traffic}
          when response.length == 2) {
        _validateTraffic(traffic);
        return accepted;
      }
      throw const FormatException('account_profile_invalid');
    }, argument: value);
    // A declined change can still update the moderation status.
    return accepted != null &&
        owner == session &&
        await refreshProfile() &&
        accepted;
  }

  static void _validateTraffic(Object? raw) {
    if (raw
        case {
          'uploaded': final int upload,
          'downloaded': final int download,
          'elapsedMicros': final int elapsed,
        }
        when raw.length == 3 &&
            upload >= 0 &&
            upload <= 9007199254740991 &&
            download >= 0 &&
            download <= 9007199254740991 &&
            elapsed > 0 &&
            elapsed <= 16000000) {
      return;
    }
    throw const FormatException('server_traffic_invalid');
  }

  Future<void> close() {
    if (_closing case final pending?) return pending;
    if (_profileTask case final task?) {
      // Finish the in-flight profile change, then close any session it retained.
      if (_profileStatus == ServerStatus.checking) {
        runtime.cancelServerProfileCheck();
      }
      return task.then<void>(
        (_) => close(),
        onError: (Object error, StackTrace stack) => close(),
      );
    }
    if (_active == null && !_nativeBusy) {
      return _recentAccountWrite ?? Future.value();
    }
    return _closing = _close();
  }

  Future<void> _close() async {
    final attempt = ++_attempt;
    _clearSession();
    _signInSelection = null;
    _signInEnded = false;
    _nativeBusy = true;
    _changed();
    try {
      if (supported) await _platform.invokeMethod<void>('cancel');
    } on MissingPluginException {
      // A missing native owner cannot keep an authenticated session.
    } finally {
      _closing = null;
      if (_attempt == attempt) _nativeBusy = false;
      _changed();
    }
  }

  void _wakeChannelWaiters() {
    final waiting = _channelChange;
    _channelChange = null;
    waiting?.complete();
  }

  void _changed() {
    _wakeChannelWaiters();
    if (!_disposed) {
      devices.observe();
      notifyListeners();
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _wakeChannelWaiters();
    runtime.cancelServerProfileCheck();
    devices.dispose();
    _clearSession();
    if (supported) _platform.setMethodCallHandler(null);
    super.dispose();
  }
}
