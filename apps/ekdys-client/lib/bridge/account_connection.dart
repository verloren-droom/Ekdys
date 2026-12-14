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
part 'server_network.dart';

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

List<int> packagePublicationBytes(String digest) => [
  for (var i = 0; i < digest.length; i += 2)
    int.parse(digest.substring(i, i + 2), radix: 16),
];

typedef AvatarReviewEntry = ({String user, String name, String id, int bytes});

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

enum ServerManagementAction { status, restart, stop, start, publishPackages }

typedef ServerUser = ({String id, bool enabled, String? deletionStatus});
bool validServerUserQuery(String value) =>
    value.isNotEmpty &&
    value.length <= 254 &&
    value.codeUnits.every((unit) => unit >= 33 && unit <= 126);

typedef ServerUserPage = ({List<ServerUser> users, String? next});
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
  static final _mailDomainCharacters = RegExp(r'[^a-z0-9.-]');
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
  String? id;
  Map<String, Object?>? _serverManagement;
  Map<String, Object?>? get serverManagement => _serverManagement;
  bool get serverApplicationConfigured =>
      (_serverManagement?['packageSelection'] as Map?)?['application'] != null;
  (int, int)? _pendingRegistrations;
  int get pendingRegistrationCount =>
      administrator && _pendingRegistrations?.$1 == session
      ? _pendingRegistrations!.$2
      : 0;
  (int, Set<String>)? _avatarQueue;
  Set<String> get pendingAvatarSubmissions =>
      administrator && _avatarQueue?.$1 == session
      ? _avatarQueue!.$2
      : const {};
  int get pendingServerManagementCount => administrator
      ? pendingRegistrationCount +
            pendingAvatarSubmissions.length +
            (_serverManagement?['maintenancePending'] == true ? 1 : 0)
      : 0;
  bool get administrator => id != null && _serverManagement != null;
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
        _active = null;
        id = null;
        _serverManagement = null;
        _clearProfile();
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
      _serverManagement = null;
      id = value;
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
      _serverManagement = _managementStatus(status);
      _clearProfile();
      _mailboxAddress = _serverManagement!['accountMailbox'] as String?;
      id = user;
    } else {
      throw const FormatException('account_response_invalid');
    }
  }

  static Map<String, Object?> _managementStatus(Map value) {
    const capabilities = {
      'announcements',
      'registrationApprovals',
      'userDirectory',
      'nativeUpdate',
    };
    final advertised = value.keys.where(capabilities.contains);
    final running = value['state'] == 'ready';
    final publication = value['packagePublication'];
    final publishing = value.containsKey('packagePublication');
    final resources = value['resources'];
    final validResources = switch (resources) {
      null => true,
      {'residentBytes': int bytes, 'cpuBasisPoints': int cpu} =>
        running &&
            resources.length == 2 &&
            bytes >= 0 &&
            bytes <= 9007199254740991 &&
            cpu >= 0 &&
            cpu <= 0xffffffff,
      _ => false,
    };
    final maintenance = value.containsKey('maintenancePending');
    final mailbox = value['accountMailbox'];
    final hasMailbox = value.containsKey('accountMailbox');
    if ((hasMailbox && (mailbox is! String || !validAccountMailbox(mailbox))) ||
        value.length !=
            6 +
                advertised.length +
                (publishing ? 2 : 0) +
                (maintenance ? 1 : 0) +
                (hasMailbox ? 1 : 0) ||
        (maintenance && value['maintenancePending'] is! bool) ||
        (publishing && (publication is! String || !isSha256Hex(publication))) ||
        value.containsKey('packageTarget') != publishing ||
        advertised.any((key) => value[key] != true) ||
        !value.keys.toSet().containsAll(const {
          'state',
          'generation',
          'plugins',
          'packageSelection',
          'resources',
          'history',
        }) ||
        !const {'ready', 'stopped'}.contains(value['state']) ||
        value['generation'] is! int ||
        (value['generation'] as int) < 0 ||
        (running ? value['plugins'] is! Map : value['plugins'] != null) ||
        !validResources ||
        value['history'] is! List ||
        (value['history'] as List).length > 8 ||
        !(value['history'] as List).every(
          (item) => switch (item) {
            {
              'code': final code,
              'at': final at,
              'action': final String action,
              'generation': final int generation,
              'result': final String result,
            } =>
              item.length == 5 &&
                  (code == null ||
                      code is String &&
                          RegExp(r'^[a-z][a-z0-9_]{0,79}$').hasMatch(code)) &&
                  (at == null || at is int && at > 0 && at <= 4102444800000) &&
                  generation >= 0 &&
                  RegExp(r'^[a-z][a-z-]{0,47}$').hasMatch(action) &&
                  const {
                    'completed',
                    'partial',
                    'rejected',
                    'failed',
                  }.contains(result),
            _ => false,
          },
        )) {
      throw const FormatException('account_response_invalid');
    }
    if (value['packageSelection'] != null) {
      ServerPluginSelection.parse(value['packageSelection']);
    }
    if (publishing) ServerPluginSelection.parse(value['packageTarget']);
    return Map<String, Object?>.from(value);
  }

  Future<Map?> _administratorRequest(
    Map<String, Object?> fields, {
    required bool mayCommit,
  }) async {
    try {
      return await _platform
          .invokeMethod<Map>('manageAdministrator', fields)
          .timeout(_nativeReplyTimeout);
    } on TimeoutException {
      throw PlatformException(
        code: mayCommit
            ? 'account_management_unknown'
            : 'account_management_timeout',
      );
    }
  }

  Future<Map?> serverNativeUpdate({
    ({String current, String candidate})? selection,
  }) async {
    final owner = session;
    final connection = _selection;
    if (!administrator ||
        busy ||
        owner == null ||
        connection == null ||
        _serverManagement?['nativeUpdate'] != true) {
      return null;
    }
    if (selection != null &&
        (_serverManagement?['state'] != 'stopped' ||
            !isSha256Hex(selection.current) ||
            !isSha256Hex(selection.candidate) ||
            selection.current == selection.candidate)) {
      return null;
    }
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      final result = await _administratorRequest({
        'connectionSha256': connection.reference.digest,
        'publicProfile': connection.profile,
        'action': selection == null
            ? 'check-native-update'
            : {
                'apply-native-update': {
                  'current': selection.current,
                  'candidate': selection.candidate,
                },
              },
      }, mayCommit: selection != null);
      if (session != owner || !administrator) return null;
      if (result case {'state': 'rejected', 'code': final String code}
          when result.length == 2) {
        throw PlatformException(code: cliErrorCode(code));
      }
      if (selection != null &&
          (result?['state'] != 'native-update-applied' ||
              result?['current'] != selection.candidate ||
              result?['restartRequired'] != true)) {
        throw PlatformException(code: 'account_management_unknown');
      }
      return result;
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<Map?> _pluginManagementRequest(
    ServerPluginRole role,
    ServerPluginPackage package,
    int generation,
    String operation,
    Map<String, Object?> fields,
  ) async {
    final owner = session;
    final connection = _selection;
    final status = _serverManagement;
    if (!administrator ||
        busy ||
        owner == null ||
        connection == null ||
        status == null ||
        (operation != 'plugin-logo' && status['state'] != 'ready') ||
        status['generation'] != generation ||
        ((status['packageSelection'] as Map?)?[role.name]?['sha256'] !=
                package.sha256 &&
            (operation != 'plugin-logo' ||
                (status['packageTarget'] as Map?)?[role.name]?['sha256'] !=
                    package.sha256))) {
      throw PlatformException(code: 'management_plugin_changed');
    }
    final target = {
      'role': role.name,
      'sha256': package.sha256,
      'generation': generation,
    };
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      final result = await _administratorRequest(
        {
          'connectionSha256': connection.reference.digest,
          'publicProfile': connection.profile,
          'action': {
            operation: fields.isEmpty ? target : {'target': target, ...fields},
          },
        },
        mayCommit:
            operation != 'review-plugin' &&
            operation != 'plugin-logo' &&
            (operation != 'plugin-storage' || fields['operation'] != 'inspect'),
      );
      if (session != owner || !administrator) return null;
      if (result == null) {
        throw const FormatException('account_response_invalid');
      }
      if (result['state'] == 'rejected' || result['state'] == 'partial') {
        final code = result['code'];
        if (code is! String || !RegExp(r'^[a-z_]{1,80}$').hasMatch(code)) {
          throw const FormatException('account_response_invalid');
        }
        throw PlatformException(code: code, details: result['completed']);
      }
      return result;
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<Uint8List?> serverPluginLogo(
    ServerPluginRole role,
    ServerPluginPackage package,
    int generation,
  ) async {
    final result = await _pluginManagementRequest(
      role,
      package,
      generation,
      'plugin-logo',
      {},
    );
    if (result == null) return null;
    if (result.length != 3 ||
        result['state'] != 'plugin_logo' ||
        result['sha256'] != package.sha256) {
      throw const FormatException('account_response_invalid');
    }
    return decodePluginLogo(result['png']);
  }

  Future<ServerPluginReview?> reviewServerPlugin(
    ServerPluginRole role,
    ServerPluginPackage package,
  ) async {
    final generation = _serverManagement?['generation'] as int?;
    if (generation == null) return null;
    final result = await _pluginManagementRequest(
      role,
      package,
      generation,
      'review-plugin',
      {},
    );
    return result == null
        ? null
        : parseServerPluginReview(result, package, generation);
  }

  Future<PluginStorageUsage> serverPluginStorage(
    ServerPluginRole role,
    ServerPluginPackage package, {
    required int generation,
    PluginStorageKind? clear,
    String? dataRevision,
  }) async {
    final result = await _pluginManagementRequest(
      role,
      package,
      generation,
      'plugin-storage',
      {
        'operation': switch (clear) {
          null => 'inspect',
          PluginStorageKind.cache => 'clear-cache',
          PluginStorageKind.data => 'delete-data',
        },
        if (clear == PluginStorageKind.data) 'revision': dataRevision,
      },
    );
    if (result == null) {
      throw PlatformException(code: 'management_plugin_changed');
    }
    if (result
        case {
          'state': 'storage',
          'dataBytes': final data,
          'dataRevision': final revision,
          'cacheBytes': final int cache,
          'canClearCache': final bool canClearCache,
        }
        when result.length == 5 &&
            cache >= 0 &&
            cache <= maxPluginStorageBytes - package.packageBytes &&
            (data == null ||
                data is int &&
                    data >= 0 &&
                    data <=
                        maxPluginStorageBytes - package.packageBytes - cache) &&
            (revision == null ||
                data != null &&
                    revision is String &&
                    _storageRevision.hasMatch(revision) &&
                    int.tryParse(revision) != null) &&
            (clear != PluginStorageKind.data ||
                data == 0 && revision == null)) {
      return PluginStorageUsage(
        packageBytes: package.packageBytes,
        dataBytes: data as int?,
        cacheBytes: cache,
        canDeleteData: revision != null,
        canClearCache: canClearCache,
        dataRevision: revision as String?,
      );
    }
    throw const FormatException('account_response_invalid');
  }

  static final _storageRevision = RegExp(r'^[1-9][0-9]{0,18}$');

  Future<void> configureServerPlugin(
    ServerPluginRole role,
    ServerPluginPackage package,
    ServerPluginReview review,
    List<String>? permissions,
  ) async {
    final result = await _pluginManagementRequest(
      role,
      package,
      review.generation,
      'configure-plugin',
      {'review': review.digest, 'permissions': permissions},
    );
    if (result == null) return;
    try {
      final status = _managementStatus(result);
      if (status['generation'] != review.generation ||
          status['state'] != 'ready') {
        throw const FormatException('account_response_invalid');
      }
      _serverManagement = status;
      _changed();
    } on FormatException {
      throw PlatformException(code: 'account_management_unknown');
    }
  }

  Future<RegistrationMailTemplateState?> registrationMailTemplate({
    ({int revision, RegistrationMailTemplate? template})? update,
  }) async {
    final receipt = await manageAdministrator(
      registration: update == null
          ? {'operation': 'get-mail-template'}
          : {
              'operation': 'set-mail-template',
              'revision': update.revision,
              'template': switch (update.template) {
                final template? => {
                  'subject': template.subject,
                  'body': template.body,
                },
                null => null,
              },
            },
    );
    if (receipt == null) return null;
    final state = parseRegistrationMailTemplate(receipt);
    if (update != null &&
        (state.revision < update.revision ||
            state.revision > update.revision + 1 ||
            state.custom != (update.template != null) ||
            state.active != (update.template ?? state.defaults))) {
      throw PlatformException(code: 'account_management_unknown');
    }
    return state;
  }

  Future<({int revision, String mailbox, bool oauth, bool configured})>
  registrationMailSender({
    ({int revision, String mailbox, String authorization})? update,
  }) async {
    final receipt = await manageAdministrator(
      registration: update == null
          ? {'operation': 'get-mail-sender'}
          : {
              'operation': 'set-mail-sender',
              'revision': update.revision,
              'sender': {
                'mailbox': update.mailbox,
                'authorization': update.authorization,
              },
            },
    );
    if (receipt == null) {
      throw PlatformException(
        code: busy ? 'registration_approval_busy' : 'account_connection_failed',
      );
    }
    final revision = receipt['revision'] as int;
    final mailbox = receipt['mailbox'] as String;
    if (update != null &&
        (mailbox != update.mailbox ||
            receipt['configured'] != true ||
            revision < update.revision ||
            revision > update.revision + 1)) {
      throw PlatformException(code: 'account_management_unknown');
    }
    return (
      revision: revision,
      mailbox: mailbox,
      oauth: receipt['mode'] == 'startTlsOAuth2',
      configured: receipt['configured'] as bool,
    );
  }

  Future<({List<AvatarReviewEntry> rows, String? next})?> avatarReviewPage({
    String? after,
  }) async {
    final owner = session;
    if (owner == null || !administrator) return null;
    final page = await manageAdministrator(
      moderation: {'operation': 'queue', 'after': after},
    );
    if (owner != session || page == null) return null;
    if (page case {'items': final List items, 'next': final String? next}
        when items.length <= 8) {
      final rows = <AvatarReviewEntry>[];
      final ids = <String>{};
      for (final item in items) {
        if (item
            case {
              'user': final String user,
              'name': final String name,
              'submission': final String id,
              'bytes': final int bytes,
            }
            when _accountId.hasMatch(user) &&
                RegExp(r'^[0-9a-f]{32}$').hasMatch(id) &&
                ids.add(id) &&
                AccountAvatarImage.validLength(bytes)) {
          rows.add((user: user, name: name, id: id, bytes: bytes));
        } else {
          throw const FormatException('profile_queue');
        }
      }
      if (next != null && (rows.isEmpty || next != rows.last.user)) {
        throw const FormatException('profile_cursor');
      }
      if (after == null &&
          next == null &&
          !setEquals(ids, pendingAvatarSubmissions)) {
        _avatarQueue = (owner, Set.unmodifiable(ids));
        _changed();
      }
      return (rows: rows, next: next);
    }
    throw const FormatException('profile_queue');
  }

  Future<Map<String, Object?>?> manageAdministrator({
    ServerManagementAction action = ServerManagementAction.status,
    ({String? after, String? query})? users,
    String? plugin,
    Map<String, String>? command,
    Map<String, Object?>? announcement,
    Map<String, Object?>? registration,
    Map<String, Object?>? maintenance,
    Map<String, Object?>? moderation,
    Map<String, Object?>? fileTransferPolicy,
    Map<String, Object?>? networkPolicy,
    String? userDetails,
    String? publication,
  }) async {
    final owner = session;
    final selection = _selection;
    final state = _serverManagement?['state'];
    final lifecycle = action != ServerManagementAction.status;
    final directoryActions = [
      moderation,
      fileTransferPolicy,
      networkPolicy,
      userDetails,
    ].nonNulls.length;
    final publish = action == ServerManagementAction.publishPackages;
    final requiredState = switch (action) {
      ServerManagementAction.status ||
      ServerManagementAction.publishPackages => null,
      ServerManagementAction.restart || ServerManagementAction.stop => 'ready',
      ServerManagementAction.start => 'stopped',
    };
    if (!administrator ||
        busy ||
        owner == null ||
        selection == null ||
        ((action == ServerManagementAction.start ||
                action == ServerManagementAction.restart) &&
            !serverApplicationConfigured) ||
        (maintenance != null &&
            (lifecycle ||
                plugin != null ||
                registration != null ||
                announcement != null ||
                users != null ||
                _serverManagement?['maintenancePending'] is! bool)) ||
        directoryActions > 1 ||
        (userDetails != null && !_accountId.hasMatch(userDetails)) ||
        (directoryActions == 1 &&
            (lifecycle ||
                maintenance != null ||
                users != null ||
                plugin != null ||
                registration != null ||
                announcement != null ||
                _serverManagement?['userDirectory'] != true)) ||
        (plugin == null) != (command == null) ||
        (lifecycle &&
            (plugin != null ||
                announcement != null ||
                registration != null ||
                users != null ||
                (requiredState != null && state != requiredState))) ||
        (publish != (publication != null)) ||
        (publication != null &&
            (!isSha256Hex(publication) ||
                publication != _serverManagement?['packagePublication'])) ||
        (users != null &&
            (plugin != null ||
                announcement != null ||
                registration != null ||
                _serverManagement?['userDirectory'] != true ||
                (users.after != null && !_accountId.hasMatch(users.after!)) ||
                (users.query != null &&
                    !validServerUserQuery(users.query!)))) ||
        (announcement != null &&
            (plugin != null || _serverManagement?['announcements'] != true)) ||
        (registration != null &&
            (announcement != null ||
                plugin != null ||
                _serverManagement?['registrationApprovals'] != true))) {
      return null;
    }
    final value = command == null ? null : jsonEncode(command);
    if (value != null && utf8.encode(value).length > 176) {
      throw const FormatException('management_plugin_command_invalid');
    }
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      final response = await _administratorRequest(
        {
          'connectionSha256': selection.reference.digest,
          'publicProfile': selection.profile,
          'action': publication != null
              ? {'publish-packages': packagePublicationBytes(publication)}
              : userDetails != null
              ? {
                  'user-details': {'user': userDetails},
                }
              : networkPolicy != null
              ? {'network-policy': networkPolicy}
              : fileTransferPolicy != null
              ? {'file-transfer-policy': fileTransferPolicy}
              : moderation != null
              ? {'profile-moderation': moderation}
              : users != null
              ? {
                  'users': {'after': users.after, 'query': ?users.query},
                }
              : maintenance != null
              ? {'maintenance': maintenance}
              : registration != null
              ? {'registration': registration}
              : announcement != null
              ? {'announcement': announcement}
              : value == null
              ? action.name
              : {
                  'plugin': {'plugin': plugin, 'value': value},
                },
        },
        mayCommit:
            lifecycle ||
            command != null ||
            fileTransferPolicy?['operation'] == 'set' ||
            networkPolicy?['operation'] == 'set' ||
            (moderation != null &&
                {'configure', 'decide'}.contains(moderation['operation'])) ||
            (announcement != null && announcement['operation'] != 'list') ||
            (registration != null &&
                !const {
                  'list',
                  'get-policy',
                  'get-pending-count',
                  'get-mail-template',
                  'get-mail-sender',
                  'get-mail-domains',
                }.contains(registration['operation'])) ||
            (maintenance != null && maintenance['operation'] != 'list'),
      );
      if (session != owner || response == null) return null;
      if (maintenance != null) {
        if (response case {'state': 'rejected', 'code': final String code}) {
          throw PlatformException(code: cliErrorCode(code));
        }
        if (!validMaintenanceReport(response)) {
          throw const FormatException('maintenance_receipt_invalid');
        }
        _serverManagement = Map.of(_serverManagement!)
          ..['maintenancePending'] = response['plan'] != null;
        return Map<String, Object?>.from(response);
      }
      if (networkPolicy != null || userDetails != null) {
        if (response case {'state': 'rejected', 'code': final String code}) {
          throw PlatformException(code: cliErrorCode(code));
        }
        final result = Map<String, Object?>.from(response);
        if (networkPolicy != null) {
          if (!validServerNetworkPolicy(result)) {
            if (networkPolicy['operation'] == 'set') {
              throw PlatformException(code: 'account_management_unknown');
            }
            throw const FormatException('network_policy_invalid');
          }
        } else if (!validUserDetails(result, userDetails!)) {
          throw const FormatException('user_details_invalid');
        }
        return result;
      }
      if (fileTransferPolicy != null) {
        if (response case {'state': 'rejected', 'code': final String code}) {
          throw PlatformException(code: cliErrorCode(code));
        }
        final bytes = response['maxBytes'];
        final revision = response['revision'];
        if (response.length != 3 ||
            response['enabled'] is! bool ||
            revision is! int ||
            revision < 0 ||
            revision > 0xffffffff ||
            bytes is! String ||
            !RegExp(r'^[1-9][0-9]{0,19}$').hasMatch(bytes) ||
            BigInt.parse(bytes).bitLength > 64) {
          throw const FormatException('file_transfer_policy_invalid');
        }
        return Map<String, Object?>.from(response);
      }
      if (moderation != null) {
        if (response case {'state': 'rejected', 'code': final String code}) {
          throw PlatformException(code: cliErrorCode(code));
        }
        if (moderation['operation'] == 'pending') {
          final ids = response['submissions'];
          if (response.length != 1 ||
              ids is! List ||
              ids.length > 64 ||
              ids.any(
                (id) =>
                    id is! String || !RegExp(r'^[0-9a-f]{32}$').hasMatch(id),
              ) ||
              ids.toSet().length != ids.length) {
            throw const FormatException('profile_queue');
          }
          _avatarQueue = (owner, Set<String>.unmodifiable(ids.cast<String>()));
        } else if (moderation['operation'] == 'decide' &&
            response['submission'] == moderation['submission'] &&
            response['approved'] == moderation['approve']) {
          _avatarQueue = (
            owner,
            Set<String>.unmodifiable(
              pendingAvatarSubmissions.where(
                (id) => id != response['submission'],
              ),
            ),
          );
        }
        return Map<String, Object?>.from(response);
      }
      if (users != null) {
        if (response
            case {'state': 'rejected', 'code': 'user_directory_unavailable'}
            when response.length == 2) {
          throw PlatformException(code: 'user_directory_unavailable');
        }
        return Map<String, Object?>.from(response);
      }
      if (registration != null) {
        if (response case {'state': 'rejected', 'code': final String code}
            when response.length == 2) {
          throw PlatformException(code: cliErrorCode(code));
        }
        final valid = switch ((registration['operation'], response)) {
          (
            'get-pending-count',
            {'state': 'pending-count', 'pending': final int count},
          ) =>
            response.length == 2 && count >= 0 && count <= 64,
          (
            'list',
            {
              'state': 'listed',
              'required': bool _,
              'applications': List _,
              'next': Object? _,
            },
          ) =>
            response.length == 4,
          (
            'decide',
            {
              'state': 'decided',
              'id': final String id,
              'approved': final bool approved,
            },
          ) =>
            id == registration['id'] &&
                approved == registration['approved'] &&
                response.length == 3,
          (
            'get-mail-domains' || 'set-mail-domains',
            {'state': 'mail-domains', 'domains': final List domains},
          ) =>
            response.length == 2 &&
                domains.length <= 16 &&
                domains.every(
                  (domain) =>
                      domain is String &&
                      domain.length <= 253 &&
                      domain.isNotEmpty &&
                      !_mailDomainCharacters.hasMatch(domain),
                ),
          ('get-policy', {'state': 'configured', 'required': bool _}) =>
            response.length == 2,
          (
            'require',
            {'state': 'configured', 'required': final bool required},
          ) =>
            required == registration['required'] && response.length == 2,
          (
            'get-mail-template' || 'set-mail-template',
            {'state': 'mail-template'},
          ) =>
            true,
          (
            'get-mail-sender' || 'set-mail-sender',
            {
              'state': 'mail-sender',
              'revision': final int revision,
              'mailbox': final String mailbox,
              'mode': 'implicitTlsLogin' || 'startTlsOAuth2',
              'configured': bool _,
            },
          ) =>
            response.length == 5 &&
                revision > 0 &&
                revision <= 0xffffffff &&
                mailbox.length <= 254 &&
                _mailbox.hasMatch(mailbox),
          _ => false,
        };
        if (!valid) throw const FormatException('registration_receipt_invalid');
        switch (response['state']) {
          case 'pending-count':
            _pendingRegistrations = (owner, response['pending'] as int);
          case 'decided' when pendingRegistrationCount > 0:
            _pendingRegistrations = (owner, pendingRegistrationCount - 1);
        }
        return Map<String, Object?>.from(response);
      }
      if (announcement != null) {
        switch ((announcement['operation'], response)) {
          case ('create', {'state': 'created', 'id': final String id})
              when response.length == 2 && announcementId(id):
          case ('remove', {'state': 'removed', 'id': final String id})
              when response.length == 2 && id == announcement['id']:
          case ('list', {'state': 'listed', 'rules': final List _})
              when response.length == 2:
            return Map<String, Object?>.from(response);
          case (_, {'state': 'rejected', 'code': final String code})
              when const {
                'announcement_capacity',
                'announcement_busy',
                'announcement_schedule_elapsed',
                'announcement_missing',
                'announcement_recipient_unavailable',
                'maintenance_rule_in_use',
              }.contains(code):
            throw PlatformException(code: code);
          default:
            throw const FormatException('announcement_receipt_invalid');
        }
      }
      if (plugin == null) {
        if (response case {'state': 'rejected', 'code': final String code}
            when lifecycle && response.length == 2) {
          throw PlatformException(code: code);
        }
        if (publish) {
          if (response
              case {
                'state': 'published',
                'configurationHash': final String hash,
              }
              when response.length == 2 && isSha256Hex(hash)) {
            _serverManagement = Map.of(_serverManagement!)
              ..['state'] = 'stopped'
              ..['plugins'] = null
              ..['resources'] = null
              ..['packageSelection'] = _serverManagement!['packageTarget']
              ..remove('packagePublication')
              ..remove('packageTarget');
            return Map<String, Object?>.from(response);
          }
          throw PlatformException(code: 'account_management_unknown');
        }
        try {
          final status = _managementStatus(response);
          if (lifecycle &&
              (status['state'] !=
                      (action == ServerManagementAction.stop
                          ? 'stopped'
                          : 'ready') ||
                  (action != ServerManagementAction.stop &&
                      (status['generation'] as int) <=
                          (_serverManagement!['generation'] as int)))) {
            throw const FormatException('account_response_invalid');
          }
          return _serverManagement = status;
        } on FormatException {
          if (lifecycle) {
            throw PlatformException(code: 'account_management_unknown');
          }
          rethrow;
        }
      }
      if (response case {'state': 'rejected', 'code': final String code}
          when response.length == 2) {
        throw PlatformException(code: cliErrorCode(code));
      }
      if (response['status'] == 'read' || response['status'] == 'committed') {
        final body = response['value'];
        if (body is String && utf8.encode(body).length <= 3072) {
          return Map<String, Object?>.from(jsonDecode(body) as Map);
        }
      }
      throw const FormatException('management_plugin_response_invalid');
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<ServerUserPage?> listServerUsers({
    String? after,
    String? query,
  }) async {
    final result = await manageAdministrator(
      users: (after: after, query: query),
    );
    if (result == null) return null;
    if (result
        case {
          'state': 'listed',
          'users': final List rows,
          'next': final String? next,
        }
        when result.length == 3 && rows.length <= 16) {
      final users = <ServerUser>[];
      var previous = after;
      for (final row in rows) {
        if (row case {'id': final String id, 'enabled': final bool enabled}
            when row.length == 2 &&
                _accountId.hasMatch(id) &&
                (previous == null || id.compareTo(previous) > 0)) {
          users.add((id: id, enabled: enabled, deletionStatus: null));
          previous = id;
        } else if (row
            case {'id': final String id, 'status': final String status}
            when row.length == 2 &&
                _accountId.hasMatch(id) &&
                const {'deleted', 'deletion_pending'}.contains(status) &&
                (previous == null || id.compareTo(previous) > 0)) {
          users.add((id: id, enabled: false, deletionStatus: status));
          previous = id;
        } else {
          throw const FormatException('user_directory_receipt_invalid');
        }
      }
      if (next == null || (users.length == 16 && next == users.last.id)) {
        return (users: List<ServerUser>.unmodifiable(users), next: next);
      }
    }
    throw const FormatException('user_directory_receipt_invalid');
  }

  Future<void> signOut() async {
    final selection = _selection;
    if (administrator && selection != null) {
      if (busy) return;
      _nativeBusy = true;
      _changed();
      try {
        await _platform.invokeMethod<void>('signOut', {
          'connectionSha256': selection.reference.digest,
          'publicProfile': selection.profile,
        });
        await close();
      } finally {
        _nativeBusy = false;
        _changed();
      }
      return;
    }
    await _accountCommand('signOut');
  }

  Future<bool> changePassword(Map<String, String> labels) async {
    final owner = session;
    if (owner == null || administrator || busy) return false;
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      final changed = await _platform.invokeMethod<bool>('changePassword', {
        ...labels,
        'attempt': owner,
      });
      // A confirmed rotation can end its own session before the method returns.
      return _attempt == attempt && changed == true;
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<bool> checkSession() => _accountCommand('checkSession');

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
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      final value = await _platform.invokeMethod<Map>('announcement', request);
      return session == current ? value : null;
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<bool> refreshProfile() => _accountCommand('profile');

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
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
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
        _ when request['operation'] == 'action' => 'account_workspace_unknown',
        _ => 'account_workspace_transport',
      });
    } finally {
      if (_attempt == attempt) {
        _nativeBusy = false;
        _changed();
      }
    }
  }

  Future<AvatarSubmission?> setAvatar(Uint8List pixels) async {
    if (administrator) return null;
    AccountAvatarImage.validate(pixels);
    AvatarSubmission? submission;
    final owner = session;
    final ok = await _accountCommand(
      'setAvatar',
      argument: pixels,
      onAvatar: (value) => submission = value,
    );
    return ok && owner == session && await refreshProfile() ? submission : null;
  }

  Future<bool> setNickname(String value) async {
    if (administrator || !validNickname(value)) return false;
    final owner = session;
    final accepted = await _accountCommand('setNickname', argument: value);
    return owner != null &&
        owner == session &&
        await refreshProfile() &&
        accepted;
  }

  Future<bool> withdrawAvatar(String submission) async {
    if (administrator || moderation?.submission != submission) return false;
    final owner = session;
    final accepted = await _accountCommand(
      'withdrawAvatar',
      argument: submission,
    );
    return owner != null &&
        owner == session &&
        await refreshProfile() &&
        accepted;
  }

  Future<bool> _accountCommand(
    String method, {
    Object? argument,
    void Function(AvatarSubmission)? onAvatar,
  }) async {
    final logout = method == 'signOut';
    final active = _active;
    if (busy || id == null || active == null) return false;
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      final response = await _platform.invokeMethod<Object>(method, argument);
      if (_attempt != attempt || (!logout && _active != active)) return false;
      switch (method) {
        case 'profile':
          if (response
              case {
                'nickname': final String saved,
                'mailbox': final String mailbox,
                'pixels': final pixels,
                'moderation': final moderation,
                'traffic': final traffic,
              }
              when response.length == 5 &&
                  validAccountMailbox(mailbox) &&
                  validNickname(saved) &&
                  (pixels == null || pixels is Uint8List)) {
            _validateTraffic(traffic);
            final status = ProfileModeration.parse(moderation);
            if (!await _cacheAvatar(pixels as Uint8List?, active)) return false;
            // Decoding pixels yields to the event loop. Recheck the owner.
            if (_active != active || _disposed) return false;
            _moderation = status;
            _mailboxAddress = mailbox;
            _nickname = saved.isEmpty ? null : saved;
          } else {
            throw const FormatException('account_profile_invalid');
          }
        case 'withdrawAvatar':
        case 'setNickname':
          if (response
              case {'accepted': final bool accepted, 'traffic': final traffic}
              when response.length == 2 && argument is String) {
            _validateTraffic(traffic);
            return accepted;
          } else {
            throw const FormatException('account_profile_invalid');
          }
        case 'setAvatar':
          if (response
              case {'published': final published, 'traffic': final traffic}
              when response.length == 2 &&
                  argument is Uint8List &&
                  (published is bool || published == null)) {
            _validateTraffic(traffic);
            onAvatar?.call(switch (published) {
              true => AvatarSubmission.published,
              false => AvatarSubmission.pending,
              _ => AvatarSubmission.declined,
            });
          } else {
            throw const FormatException('account_profile_invalid');
          }
        default:
          _validateTraffic(response);
      }
      return true;
    } on Object {
      if (_active == active) await close();
      rethrow;
    } finally {
      if (_attempt == attempt) {
        if (logout) {
          _active = null;
          id = null;
          _clearProfile();
        }
        _nativeBusy = false;
        _changed();
      }
    }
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

  Future<bool> _cacheAvatar(Uint8List? bytes, int active) async {
    final image = bytes == null ? null : await AccountAvatarImage.decode(bytes);
    if (_active != active || _disposed) {
      image?.dispose();
      return false;
    }
    _replaceAvatar(image);
    return true;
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
    _active = null;
    id = null;
    _serverManagement = null;
    _signInSelection = null;
    _signInEnded = false;
    _clearProfile();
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
    _clearProfile();
    if (supported) _platform.setMethodCallHandler(null);
    super.dispose();
  }
}
