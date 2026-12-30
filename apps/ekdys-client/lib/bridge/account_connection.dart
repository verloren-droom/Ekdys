import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';

import '../account/account_avatar.dart';
import '../account/account_capability.dart';
import '../account/account_failure.dart';
import '../bounded_json.dart';
import '../display_text.dart';
import '../platform/account_platform.dart';
import '../polling.dart';
import '../preferences.dart';
import '../sha256.dart';
import 'cli_connection.dart';
import 'network_policy.dart';
import 'plugin_logo.dart';
import 'plugin_metadata.dart';
import 'registration_mail_template.dart';
import 'server_announcement.dart';
import 'server_limits.dart';
import 'server_plugin_selection.dart';

export '../account/account_failure.dart';

part 'account_devices.dart';
part 'account_history.dart';
part 'account_upgrade.dart';
part 'server_logs.dart';
part 'server_management.dart';
part 'server_moderation.dart';
part 'server_network.dart';
part 'server_plugin_management.dart';
part 'server_profiles.dart';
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
  static final _states = ProfileReviewState.values.asNameMap();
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
            _states.containsKey(avatar) &&
            const {'none', 'published', 'rejected'}.contains(nickname) &&
            (avatar == 'pending'
                ? submission is String &&
                      RegExp(r'^[0-9a-f]{32}$').hasMatch(submission)
                : submission == null)) {
      return ProfileModeration._(
        _states[avatar]!,
        _states[nickname]!,
        aw,
        nw,
        submission as String?,
      );
    }
    throw const FormatException('account_profile_invalid');
  }
}

final class AccountSwitchTarget {
  AccountSwitchTarget._(
    this._connection,
    this._owner,
    this._configuration, {
    this._login,
    this._prefill,
  });
  final AccountConnection _connection;
  final int _owner;
  _ServerConfiguration _configuration;
  final RecentLogin? _login;
  final String? _prefill;

  bool _current(AccountConnection connection) =>
      identical(_connection, connection) && connection.session == _owner;
}

/// The native owner holds the authenticated CLI channel; this holds only its identity.
final class AccountConnection extends ChangeNotifier {
  AccountConnection({
    required this.runtime,
    required this.capabilities,
    required AccountPreferences storage,
    this._managementClock = Stopwatch.new,
  }) : _preferences = storage {
    if (supported) {
      _platform = AccountChannel(
        capabilities,
        () => session,
        onSubmitted: _submitted,
        onEnded: _ended,
        onStorageIssue: _storageIssue,
        retire: _retire,
      );
    }
  }

  late final AccountChannel _platform;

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
  // An issued preference write outlives its window. Only users of that store wait.
  static final _profileWrites = Expando<Future<void>>();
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
  final AccountPreferences _preferences;
  final Stopwatch Function() _managementClock;
  bool get serverAvailable => runtime.serverProfileAvailable;
  bool get canCheck => !_disposed && serverAvailable && !runtime.busy && !busy;
  bool get canConnect => canCheck && id == null;
  // Native events can outlive a connection. Never reuse its first attempt
  // when a new window starts signing in on the same engine.
  static int _nextAttempt = 0;
  int _attempt = 0;
  int? _active;
  _ServerSelection? _signInSelection;
  bool _signInEnded = false;
  bool _disposed = false;
  Future<void>? _closing;
  ({Future<bool> done, ServerProfileCheck check, bool probing})? _profileTask;
  late final _history = _LoginHistory(_preferences);
  String? _submittedLoginName;
  bool _nativeBusy = false;
  Completer<void>? _backgroundOperation;
  Completer<void>? _channelChange;
  SessionStorageIssue? _sessionStorageIssue;
  SessionStorageIssue? get sessionStorageIssue => _sessionStorageIssue;
  bool get busy => _nativeBusy || _profileTask != null || _closing != null;
  int _profileGeneration = 0;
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

  void _replaceManagement(ServerManagement? next) {
    final previous = _management;
    _management = next;
    previous?._logos.clear();
  }

  bool get administrator => id != null && management != null;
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
    if (_profileStatus == ServerStatus.checking && _profileTask == null) {
      _profileStatus = ServerStatus.saved;
    }
    _active = null;
    _id = null;
    _replaceManagement(null);
    _clearProfile();
  }

  void _clearProfile() {
    _moderation = null;
    _mailboxAddress = null;
    _nickname = null;
    _replaceAvatar(null);
  }

  Future<void> _submitted(int attempt, String account) async {
    final selection = _signInSelection;
    if (_disposed ||
        !_nativeBusy ||
        _attempt != attempt ||
        selection == null ||
        !_validLoginName(account)) {
      return;
    }
    _submittedLoginName = account;
    await _history.submit(selection.reference.digest, account);
  }

  void _ended(int attempt) {
    if (_signInSelection != null && _attempt == attempt) _signInEnded = true;
    if (_active != attempt) return;
    _clearSession();
    _changed();
  }

  void _storageIssue(int attempt, SessionStorageIssue issue) {
    if (_active == attempt ||
        (_signInSelection != null && _attempt == attempt)) {
      _sessionStorageIssue = issue;
      _changed();
    }
  }

  Future<List<RecentLogin>> recentLogins() async {
    final logins = await _history.read();
    if (!_administratorSignIn) {
      logins.removeWhere((login) => login.administrator);
    }
    return logins;
  }

  Future<void> _forgetNativeLogin(RecentLogin login) async {
    if (supported) {
      await _platform.request(AccountOperation.forgetRecentLogin, {
        'id': login.account,
        'digest': login.digest,
      });
    }
  }

  Future<bool> removeRecentLogin(RecentLogin login) async {
    if (session == null || isCurrentLogin(login)) return false;
    var removed = false;
    await _runProfile((_) async {
      removed = await _history.remove(
        digests: {login.digest},
        account: login.account,
        forgetNative: _forgetNativeLogin,
      );
    }, allowActive: true);
    return removed;
  }

  Future<AccountSwitchTarget?> prepareSwitch({RecentLogin? login}) =>
      _prepareSwitch(
        (profiles) async {
          if (login != null) {
            return profiles.fromHistory(
              login,
              _configuration!,
              administratorAllowed: _administratorSignIn,
            );
          }
          final current = _configuration!;
          if (current.selectedEntry == ServerEntry.administrator &&
              current.entries.containsKey(ServerEntry.account)) {
            return current.choose(ServerEntry.account);
          }
          return current;
        },
        login: login,
        prefill: login?.loginName ?? login?.account ?? '',
      );

  Future<AccountSwitchTarget?> prepareServerSwitch(
    Uint8List profile, {
    required Future<bool> Function(ServerImportPreview) confirm,
  }) {
    if (!_validProfileSize(profile)) {
      throw const FormatException('server_profile_size');
    }
    final bytes = Uint8List.fromList(profile);
    return _prepareSwitch(
      (profiles) => profiles.read(bytes, requireAccount: true),
      confirm: confirm,
    );
  }

  Future<AccountSwitchTarget?> _prepareSwitch(
    Future<_ServerConfiguration> Function(_ServerProfiles) resolve, {
    RecentLogin? login,
    String? prefill,
    Future<bool> Function(ServerImportPreview)? confirm,
  }) async {
    final owner = session;
    if (owner == null || !canCheck) return null;
    AccountSwitchTarget? result;
    await _runProfile(
      (profiles) async {
        final target = await resolve(profiles);
        profiles.check.ensureActive();
        final reference = target.selection.reference;
        if (!reference.passwordOnly ||
            (reference.administrator && !_administratorSignIn) ||
            session != owner) {
          return;
        }
        if (confirm != null && !await confirm(target.preview())) return;
        if (!profiles.check.cancelled && session == owner) {
          result = AccountSwitchTarget._(
            this,
            owner,
            target,
            login: login,
            prefill: prefill,
          );
        }
      },
      allowActive: true,
      probe: ServerProfileCheck(),
    );
    return result;
  }

  Future<bool> checkSwitchTarget(
    AccountSwitchTarget target, {
    ServerProfileCheck? probe,
  }) async {
    if (!canCheck || !target._current(this)) return false;
    final configuration = target._configuration;
    final selection = configuration.selection;
    final checked = await _runProfile(
      (profiles) async {
        // A historical login already resolved its shared routes against its saved digest.
        if (configuration.selectedEntry == ServerEntry.account &&
            target._login == null) {
          final verified = await profiles.discover(configuration);
          profiles.check.ensureActive();
          if (target._current(this)) target._configuration = verified;
          return;
        }
        await profiles.verify(selection);
      },
      allowActive: true,
      probe: probe ?? ServerProfileCheck(),
    );
    return checked && target._current(this);
  }

  Future<void> _storeConfiguration(_ServerConfiguration configuration) =>
      _writeProfile(
        () => _preferences.setString(_publicProfileKey, configuration.stored),
      );

  /// A system picker can stay open across a sign-in or profile replacement.
  bool Function() watchServerProfile() {
    final generation = _profileGeneration;
    final profile = _configuration;
    final owner = session;
    return () =>
        !_disposed &&
        generation == _profileGeneration &&
        identical(profile, _configuration) &&
        session == owner;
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
    await _runProfile((profiles) async {
      final configuration = await profiles.read(
        bytes,
        requireAccount: requireAccount,
      );
      if (_disposed || session != owner) return;
      final selection = configuration.selection;
      if (origin != null && selection.reference.origin != origin) {
        throw const AccountFailure(code: 'server_origin_mismatch');
      }
      final same = owner != null && _configuration!.sameServer(configuration);
      if (confirm != null) {
        final approved = await confirm(
          configuration.preview(disconnectsAccount: owner != null && !same),
        );
        if (!approved) return;
      }
      if (_disposed || session != owner) return;
      if (!same) {
        // Only retire the current login once its replacement is durable.
        await _storeConfiguration(configuration);
        if (_disposed) return;
        try {
          if (owner != null && session == owner) await _close();
        } on Exception {
          throw const AccountFailure(
            code: 'server_profile_replaced_close_failed',
          );
        } finally {
          if (!_disposed) _applyConfiguration(configuration);
        }
      }
      saved = !_disposed;
    }, allowActive: true);
    return saved;
  }

  Future<bool> restoreServer() {
    if (!canConnect) return Future.value(false);
    return _runProfile((profiles) async {
      late final _ServerConfiguration? configuration;
      try {
        final profile = await _preferences.getString(_publicProfileKey);
        if (_disposed) return;
        if (profile != null && profile.length > maxProfileBytes + 64) {
          throw const FormatException('server_profile_size');
        }
        configuration = profile == null
            ? null
            : await profiles.read(utf8.encode(profile), restoring: true);
      } on Object {
        if (!_disposed) _profileStatus = ServerStatus.restoreFailed;
        return;
      }
      if (!_disposed) _applyConfiguration(configuration);
    });
  }

  Future<bool> recheckConnection({ServerProfileCheck? probe}) async {
    if (!canCheck || _selection == null) {
      return false;
    }
    if (id != null && !administrator) {
      return _recheckActiveAccount();
    }
    return _runProfile(
      (profiles) async {
        final original = _configuration!;
        if (original.selectedEntry != null && id == null) {
          final discovered = await profiles.discover(original);
          profiles.check.ensureActive();
          _configuration = discovered;
        } else {
          await profiles.verify(original.selection);
        }
      },
      probe: probe ?? ServerProfileCheck(),
      checking: true,
      allowActive: true,
    );
  }

  Future<bool> _recheckActiveAccount() async {
    final owner = session;
    _profileStatus = ServerStatus.checking;
    try {
      final verified = await checkSession();
      if (session != owner) return false;
      _profileStatus = verified
          ? ServerStatus.checked
          : ServerStatus.checkFailed;
      return verified;
    } catch (_) {
      if (session == owner) _profileStatus = ServerStatus.checkFailed;
      rethrow;
    } finally {
      if (session == owner) _changed();
    }
  }

  Future<void> forget() async {
    if (!canForget) return;
    await _runProfile((_) async {
      if (supported &&
          (hasAccountProfile || _profileStatus == ServerStatus.restoreFailed)) {
        await _platform.request(AccountOperation.forgetLogin);
      }
      if (_disposed) return;
      if (_selection case final selection?) {
        final digests = {
          selection.reference.digest,
          for (final entry in _configuration!.entries.values)
            entry.reference.digest,
        };
        await _writeProfile(() async {
          await _history.remove(
            digests: digests,
            forgetNative: _forgetNativeLogin,
          );
        });
      }
      if (_disposed) return;
      await _writeProfile(() => _preferences.remove(_publicProfileKey));
      if (!_disposed) _applyConfiguration(null);
    });
  }

  void _applyConfiguration(_ServerConfiguration? configuration) {
    ++_profileGeneration;
    _configuration = configuration;
    _profileStatus = configuration == null
        ? ServerStatus.unconfigured
        : ServerStatus.saved;
  }

  Future<void> _writeProfile(Future<void> Function() write) async {
    final previous = _profileWrites[_preferences];
    final done = Completer<void>();
    _profileWrites[_preferences] = done.future;
    try {
      if (previous != null) await previous;
      if (_disposed) return;
      await write();
    } on Object {
      throw const AccountFailure(code: 'server_profile_store_failed');
    } finally {
      if (identical(_profileWrites[_preferences], done.future)) {
        _profileWrites[_preferences] = null;
      }
      done.complete();
    }
  }

  Future<bool> _runProfile(
    Future<void> Function(_ServerProfiles) operation, {
    ServerProfileCheck? probe,
    bool checking = false,
    bool allowActive = false,
  }) {
    if (_disposed || busy || (id != null && !allowActive)) {
      return Future.value(false);
    }
    final check = probe ?? ServerProfileCheck();
    final previous = _profileStatus;
    final task = Future<bool>.microtask(() async {
      try {
        if (_backgroundOperation case final read?) await read.future;
        if (_profileWrites[_preferences] case final write?) await write;
        if (check.cancelled) return false;
        await operation(_ServerProfiles(runtime, check));
        if (check.cancelled) return false;
        if (checking) _profileStatus = ServerStatus.checked;
        return true;
      } on CliOperationError catch (error) {
        if (error.code == 'gui_request_cancelled') check.cancel();
        if (check.cancelled) return false;
        throw AccountFailure(code: error.code);
      } finally {
        if (checking && _profileStatus == ServerStatus.checking) {
          _profileStatus = check.cancelled
              ? previous
              : ServerStatus.checkFailed;
        }
        _profileTask = null;
        _changed();
      }
    });
    _profileTask = (done: task, check: check, probing: probe != null);
    if (checking) _profileStatus = ServerStatus.checking;
    _changed();
    return task;
  }

  Future<bool> signIn(
    Map<String, Object> labels, {
    Map<String, String>? emailLabels,
    bool? darkAppearance,
    AccountSwitchTarget? switchTarget,
  }) async {
    if (switchTarget != null && !switchTarget._current(this)) return false;
    final configuration = switchTarget?._configuration ?? _configuration;
    if (configuration == null) return false;
    final fresh = switchTarget?._login == null;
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
      administrator
          ? AccountOperation.signInAdministrator
          : AccountOperation.signIn,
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
      emailLabels: _accountEmail && !administrator ? emailLabels : null,
      switchTarget: switchTarget,
      administratorSelection: alternate,
    );
  }

  Future<bool> restoreAccount(Map<String, String> labels) async {
    if (sharedServerProfile && id == null) {
      try {
        if (!await recheckConnection()) return false;
      } on AccountFailure {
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
        administratorProfile
            ? AccountOperation.resumeAdministrator
            : AccountOperation.resume,
        selection,
        labels,
        administratorProfile ? _acceptAdministrator : _acceptOrdinaryAccount,
      );
    } on AccountFailure {
      return false;
    }
  }

  void _acceptOrdinaryAccount(Object response) {
    if (response case {'id': final String value, 'traffic': final sample}
        when response.length == 2 && _accountId.hasMatch(value)) {
      _validateTraffic(sample);
      _clearProfile();
      _replaceManagement(null);
      _id = value;
    } else {
      throw const FormatException('account_response_invalid');
    }
  }

  Future<bool> _begin(
    AccountOperation operation,
    _ServerSelection selection,
    Map<String, Object> fields,
    void Function(Object) accept, {
    Map<String, String>? emailLabels,
    AccountSwitchTarget? switchTarget,
    _ServerSelection? administratorSelection,
  }) async {
    final previous = session;
    final switching = switchTarget != null;
    if (!supported || _disposed || busy || switching != (previous != null)) {
      return false;
    }
    final attempt = _attempt = ++_nextAttempt;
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
          switchTarget?._prefill ??
          await _history.prefill(selection.reference.digest);
      if (_backgroundOperation case final read?) await read.future;
      if (_platform.cancelling case final cancellation?) await cancellation;
      if (_disposed || _attempt != attempt || session != previous) return false;
      final response = await _platform.request(operation, {
        ...fields,
        'connectionSha256': selection.reference.digest,
        'publicProfile': selection.profile,
        'origin': selection.reference.origin,
        'initialAccount': initialAccount,
        'attempt': attempt,
        if (switching) 'switchFrom': previous,
        if (switchTarget?._login case final login?)
          'restoreUser': login.account,
        'emailLabels': ?emailLabels,
        'pluginLibrary': ?_accountPluginLibrary,
      });
      if (_disposed || _attempt != attempt || response == null) return false;
      if (_signInEnded || session != previous) {
        await close();
        return false;
      }
      final promoted =
          administratorSelection != null && response['role'] == 'administrator';
      final accepted = promoted ? administratorSelection : selection;
      if (promoted) {
        _acceptAdministrator(response);
      } else {
        accept(response);
      }
      _active = attempt;
      final configuration = switchTarget?._configuration ?? _configuration!;
      return await _commitLogin(attempt, configuration, accepted);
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

  Future<bool> _commitLogin(
    int attempt,
    _ServerConfiguration target,
    _ServerSelection accepted,
  ) async {
    final configuration = target.selection == accepted
        ? target
        : target.choose(
            accepted.reference.administrator
                ? ServerEntry.administrator
                : ServerEntry.account,
          );
    final previous = _configuration;
    if (configuration != previous) {
      _configuration = configuration;
      _profileStatus = ServerStatus.checked;
      if (configuration.stored != previous?.stored) {
        try {
          await _storeConfiguration(configuration);
        } on AccountFailure {
          if (session == attempt) {
            _sessionStorageIssue ??= SessionStorageIssue.unavailable;
          }
        }
      }
    }
    if (session != attempt) return false;
    await _history.remember(
      configuration,
      id!,
      _submittedLoginName,
      current: () => session == attempt,
    );
    return session == attempt;
  }

  void _acceptAdministrator(Object response) {
    if (response
        case {
          'id': final String user,
          'role': 'administrator',
          'status': final Map status,
        }
        when response.length == 3 && _accountId.hasMatch(user)) {
      _replaceManagement(ServerManagement._(this, status));
      _clearProfile();
      _mailboxAddress = management!.status['accountMailbox'] as String?;
      _id = user;
    } else {
      throw const FormatException('account_response_invalid');
    }
  }

  // A foreground operation claims priority before waiting for the current
  // automatic request. Ordinary background work skips an occupied channel.
  Future<void>? get pendingAutomation => _backgroundOperation?.future;

  Future<T> _withNativeChannel<T>(
    Future<T> Function() work, {
    bool background = false,
  }) async {
    if (background) {
      assert(_backgroundOperation == null && !busy);
      final pending = _backgroundOperation = Completer<void>();
      try {
        return await work();
      } finally {
        _backgroundOperation = null;
        pending.complete();
      }
    }
    final attempt = _attempt;
    _nativeBusy = true;
    _changed();
    try {
      if (_backgroundOperation case final read?) await read.future;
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
        if (session != owner) return;
        await _platform.request(AccountOperation.signOut, {
          'connectionSha256': selection.reference.digest,
          'publicProfile': selection.profile,
        });
        if (session == owner) await close();
      });
    }
    await _ordinaryRequest(AccountOperation.signOut, (response) {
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
      if (session != owner) return false;
      try {
        final changed = await _platform.changePassword(owner, labels);
        // A confirmed rotation can end its own session before the method returns.
        return _attempt == attempt && changed;
      } on AccountFailure catch (error) {
        if (_attempt != attempt) return false;
        if (session == owner &&
            error.code == 'account_password_change_unknown') {
          await close();
        }
        rethrow;
      }
    });
  }

  Future<bool> checkSession() async {
    return await _ordinaryRequest(AccountOperation.checkSession, (response) {
          _validateTraffic(response);
          return true;
        }) ??
        false;
  }

  Future<AnnouncementDelivery?> readAnnouncement({
    required String? showing,
    required String? ack,
  }) async {
    final value = await _announcement({
      'ack': ack,
      'showing': showing,
    }, automatic: true);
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

  Future<Map?> _announcement(
    Map<String, Object?> request, {
    bool automatic = false,
  }) async {
    final current = session;
    if (current == null ||
        administrator ||
        busy ||
        (automatic && _backgroundOperation != null)) {
      return null;
    }
    return _withNativeChannel(() async {
      if (session != current) return null;
      final value = await _platform
          .request(AccountOperation.announcement, request)
          .timeout(_nativeReplyTimeout);
      return session == current ? value : null;
    }, background: automatic);
  }

  bool get hasWorkspaceSession =>
      session != null && _accountPluginLibrary != null;

  bool get hasDeviceSession => supported && session != null;

  Future<Map<String, dynamic>> workspace(
    int owner,
    Map<String, Object?> request, {
    bool automatic = false,
    VoidCallback? beforeSend,
  }) {
    final operation = request['operation'];
    final deviceOperation =
        operation == 'presence' || operation == 'connection';
    return _workspaceChannel(
      owner,
      automatic: automatic,
      waitForChannel:
          operation == 'close' ||
          operation == 'media_read' ||
          request.containsKey('device') ||
          (!deviceOperation && devices.syncing),
      work: () => _sendWorkspace(
        owner,
        request,
        deviceOperation: deviceOperation,
        beforeSend: beforeSend,
      ),
    );
  }

  Future<void> releaseForeground(
    int owner, {
    required bool Function() needed,
    required VoidCallback released,
  }) async {
    try {
      await _workspaceChannel(
        owner,
        automatic: true,
        waitForChannel: true,
        work: () async {
          if (!needed()) return;
          // Settle the release before handing the channel back to a resumed
          // action, even if the window is already visible again.
          try {
            final reply = await _sendWorkspace(owner, const {
              'operation': 'release_foreground',
            });
            if (exactFields(reply, {'sequence', 'status'}) &&
                reply['status'] == 'foreground_released') {
              released();
              return;
            }
          } on CliOperationError {
            // The original account must retire an unconfirmed release.
          }
          await closeSession(owner);
        },
      );
    } on Exception {
      // Waiting for another operation failed before dispatch.
      if (needed()) await closeSession(owner);
    }
  }

  Future<T> _workspaceChannel<T>(
    int owner, {
    required bool automatic,
    required bool waitForChannel,
    required Future<T> Function() work,
  }) async {
    bool occupied() => busy || (automatic && _backgroundOperation != null);
    if (waitForChannel && occupied() && session == owner) {
      final elapsed = Stopwatch()..start();
      const budget = Duration(seconds: 16);
      while (!_disposed && occupied() && session == owner) {
        final remaining = budget - elapsed.elapsed;
        if (remaining <= Duration.zero) {
          throw TimeoutException('account_workspace_unavailable');
        }
        // Other workspaces wake together. Only the first can claim the native
        // channel; its siblings keep the original deadline for their next turn.
        final idle = busy
            ? (_channelChange ??= Completer<void>()).future
            : pendingAutomation!;
        await idle.timeout(remaining);
      }
    }
    if (_disposed || session != owner || occupied()) {
      throw const CliOperationError('account_workspace_unavailable');
    }
    return _withNativeChannel(work, background: automatic);
  }

  Future<Map<String, dynamic>> _sendWorkspace(
    int owner,
    Map<String, Object?> request, {
    bool deviceOperation = false,
    VoidCallback? beforeSend,
  }) async {
    if (session != owner ||
        !(deviceOperation ? hasDeviceSession : hasWorkspaceSession)) {
      throw const CliOperationError('account_workspace_unavailable');
    }
    final action = request['operation'] == 'action';
    beforeSend?.call();
    try {
      final raw = await _platform
          .workspace(owner, request)
          .timeout(_nativeReplyTimeout);
      if (_disposed || session != owner || raw == null) {
        throw AccountFailure(
          code: action
              ? 'account_workspace_unknown'
              : 'account_workspace_unavailable',
        );
      }
      return decodeBoundedObject(raw, maxBytes: 16384, maxDepth: 12);
    } on Exception catch (error) {
      throw CliOperationError(switch (error) {
        AccountFailure(
          code: 'account_workspace_unavailable' ||
              'account_workspace_unknown' ||
              'gui_permission_state_unavailable',
        ) =>
          error.code,
        _ when action => 'account_workspace_unknown',
        _ => 'account_workspace_transport',
      });
    }
  }

  Future<T?> _ordinaryRequest<T>(
    AccountOperation operation,
    T Function(Map? response) accept, {
    Object? argument,
  }) => _ordinary((owner) async {
    final response = await _platform.request(operation, argument);
    return session == owner ? accept(response) : null;
  });

  Future<T?> _ordinary<T>(Future<T?> Function(int owner) run) async {
    final owner = session;
    if (owner == null || administrator || busy) return null;
    final attempt = _attempt;
    return _withNativeChannel(() async {
      if (session != owner) return null;
      try {
        return await run(owner);
      } catch (_) {
        if (_attempt != attempt) return null;
        if (session == owner) await close();
        rethrow;
      }
    });
  }

  Future<bool> refreshProfile() async {
    return await _ordinary((_) => _platform.withProfile(_acceptProfile)) ??
        false;
  }

  Future<bool> _acceptProfile(Map response) async {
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
    final submission = await _ordinaryRequest(AccountOperation.setAvatar, (
      response,
    ) {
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
    return _editProfile(AccountOperation.setNickname, value);
  }

  Future<bool> withdrawAvatar(String submission) async {
    if (moderation?.submission != submission) return false;
    return _editProfile(AccountOperation.withdrawAvatar, submission);
  }

  Future<bool> _editProfile(AccountOperation method, String value) async {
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

  Future<void> closeSession(int owner) async {
    if (session == owner) await close();
  }

  Future<void> close() {
    if (_closing case final pending?) return pending;
    final task = _profileTask;
    if (task == null && _active == null && !_nativeBusy) {
      return _history.settled;
    }
    // Reserve the channel before cancellation can synchronously notify listeners.
    final closing = Completer<void>();
    _closing = closing.future;
    if (task != null && task.probing) task.check.cancel();
    closing.complete(_finishClose(task?.done));
    return closing.future;
  }

  Future<void> _finishClose(Future<bool>? profile) async {
    try {
      if (profile != null) {
        try {
          await profile;
        } catch (_) {
          // The initiating view receives the profile error. Still close its session.
        }
      }
      if (_active != null || _nativeBusy) await _close();
      await _history.settled;
    } finally {
      _closing = null;
      _changed();
    }
  }

  Future<void> _close() async {
    final attempt = _attempt = ++_nextAttempt;
    _clearSession();
    _signInSelection = null;
    _signInEnded = false;
    _nativeBusy = true;
    _changed();
    try {
      if (supported) await _platform.cancel();
    } finally {
      if (_attempt == attempt) _nativeBusy = false;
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

  bool _retire() {
    if (_disposed) return false;
    final cancel = _active != null || _nativeBusy;
    _disposed = true;
    _attempt = 0;
    _nativeBusy = false;
    _signInSelection = null;
    _wakeChannelWaiters();
    _profileTask?.check.cancel();
    _clearSession();
    devices.observe();
    return cancel;
  }

  @override
  void dispose() {
    if (supported) {
      _platform.dispose();
    } else {
      _retire();
    }
    devices.dispose();
    super.dispose();
  }
}
