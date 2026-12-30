part of 'account_connection.dart';

enum ServerManagementAction { status, restart, stop, start }

Map<String, List<int>> packagePublication(String digest) => {
  'publish-packages': [
    for (var i = 0; i < digest.length; i += 2)
      int.parse(digest.substring(i, i + 2), radix: 16),
  ],
};

Map<String, Object?> _parseManagementStatus(Map value) {
  const capabilities = {
    'announcements',
    'registrationApprovals',
    'userDirectory',
    'nativeUpdate',
  };
  final advertised = value.keys.where(capabilities.contains);
  final running = value['state'] == 'ready';
  final failed = value.containsKey('serviceFailure');
  if (failed) {
    if (running) throw const FormatException('account_response_invalid');
    cliErrorCode(value['serviceFailure']);
  }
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
          cpu <= maxServerUint32,
    _ => false,
  };
  final maintenance = value.containsKey('maintenancePending');
  final mailbox = value['accountMailbox'];
  final hasMailbox = value.containsKey('accountMailbox');
  if ((hasMailbox &&
          (mailbox is! String ||
              !AccountConnection.validAccountMailbox(mailbox))) ||
      value.length !=
          5 +
              advertised.length +
              (failed ? 1 : 0) +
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
      }) ||
      !const {'ready', 'stopped'}.contains(value['state']) ||
      value['generation'] is! int ||
      (value['generation'] as int) < 0 ||
      (running ? value['plugins'] is! Map : value['plugins'] != null) ||
      !validResources) {
    throw const FormatException('account_response_invalid');
  }
  if (value['packageSelection'] != null) {
    ServerPluginSelection.parse(value['packageSelection']);
  }
  if (publishing) ServerPluginSelection.parse(value['packageTarget']);
  return Map<String, Object?>.unmodifiable(value);
}

/// One authenticated administrator owns the status and the pending work.
final class ServerManagement {
  ServerManagement._(this._connection, Map status)
    : _status = _parseManagementStatus(status);

  final AccountConnection _connection;

  // One server budget covers all actions on this login. Keep a monotonic
  // deadline without a timer or a listener for every management page.
  late final _clock = _connection._managementClock()..start();
  Duration? _retryAt;
  Duration get retryAfter {
    final deadline = _retryAt;
    if (deadline == null) return Duration.zero;
    final remaining = deadline - _clock.elapsed;
    return remaining.isNegative ? Duration.zero : remaining;
  }

  final _logos = PluginLogos<(ServerPluginRole, String)>();
  Map<String, Object?> _status;
  Map<String, Object?> get status => _status;

  Map<String, Object?> _replaceStatus(Map<String, Object?> next) {
    final changed = next['generation'] != _status['generation'];
    _status = next;
    _logos.retainWhere(
      (key) => !changed && _hasPackage(key.$1, key.$2, includeTarget: true),
    );
    return next;
  }

  bool get applicationConfigured =>
      (_status['packageSelection'] as Map?)?['application'] != null;
  int _pendingRegistrations = 0;
  int get pendingRegistrationCount => _pendingRegistrations;
  Set<String> _avatarQueue = const {};
  Set<String> get pendingAvatarSubmissions => _avatarQueue;
  int get pendingCount =>
      _pendingRegistrations +
      _avatarQueue.length +
      (_status['maintenancePending'] == true ? 1 : 0);

  Future<T?> _request<T>(
    Object action, {
    required bool mayCommit,
    required T Function(Map<String, Object?> receipt) accept,
    Set<String>? rejectionCodes,
    bool background = false,
  }) async {
    final selection = _connection._selection;
    bool current() =>
        !_connection._disposed &&
        identical(_connection.management, this) &&
        _connection.session != null &&
        _connection._selection == selection;
    if (selection == null || !current() || _connection.busy) return null;
    if (background) {
      if (_connection._backgroundOperation != null) return null;
      final wait = retryAfter;
      if (wait > Duration.zero) {
        throw AccountFailure(code: 'management_rate_limited', retryAfter: wait);
      }
    }
    return _connection._withNativeChannel(() async {
      if (!current()) return null;
      try {
        final reply = await _connection._platform
            .request(AccountOperation.manageAdministrator, {
              'connectionSha256': selection.reference.digest,
              'publicProfile': selection.profile,
              'action': action,
            })
            .timeout(AccountConnection._nativeReplyTimeout);
        if (!current()) return null;
        if (reply == null || reply.keys.any((key) => key is! String)) {
          throw const FormatException('account_response_invalid');
        }
        if (reply['state'] == 'rejected' &&
            reply['code'] == 'management_rate_limited') {
          final wait = reply['retryAfterMs'];
          if (reply.length != 3 ||
              wait is! int ||
              wait <= 0 ||
              wait > maxTimerMilliseconds) {
            throw const FormatException('account_response_invalid');
          }
          final delay = Duration(milliseconds: wait);
          _retryAt = _clock.elapsed + delay;
          throw AccountFailure(
            code: 'management_rate_limited',
            retryAfter: delay,
          );
        }
        if (reply['state'] == 'rejected' && reply.length == 2) {
          final code = cliErrorCode(reply['code']);
          if (rejectionCodes != null && !rejectionCodes.contains(code)) {
            throw const FormatException('account_response_invalid');
          }
          throw AccountFailure(code: code);
        }
        return accept(Map<String, Object?>.from(reply));
      } on TimeoutException {
        if (!current()) return null;
        throw AccountFailure(
          code: mayCommit
              ? 'account_management_unknown'
              : 'account_management_timeout',
        );
      } on FormatException {
        if (!current()) return null;
        if (mayCommit) {
          throw const AccountFailure(code: 'account_management_unknown');
        }
        rethrow;
      } on AccountFailure {
        if (!current()) return null;
        rethrow;
      }
    }, background: background);
  }
}

extension ServerService on ServerManagement {
  Future<Map<String, Object?>?> nativeUpdate({
    ({String current, String candidate})? selection,
  }) async {
    if (_status['nativeUpdate'] != true) return null;
    if (selection != null &&
        (_status['state'] != 'stopped' ||
            !isSha256Hex(selection.current) ||
            !isSha256Hex(selection.candidate) ||
            selection.current == selection.candidate)) {
      return null;
    }
    return _request(
      selection == null
          ? 'check-native-update'
          : {
              'apply-native-update': {
                'current': selection.current,
                'candidate': selection.candidate,
              },
            },
      mayCommit: selection != null,
      accept: (result) {
        if (selection != null &&
            (result['state'] != 'native-update-applied' ||
                result['current'] != selection.candidate ||
                result['restartRequired'] != true)) {
          throw const AccountFailure(code: 'account_management_unknown');
        }
        return result;
      },
    );
  }

  Future<Map<String, Object?>?> service(ServerManagementAction action) async {
    final state = _status['state'];
    final allowed = switch (action) {
      ServerManagementAction.status => true,
      ServerManagementAction.stop => state == 'ready',
      ServerManagementAction.restart =>
        state == 'ready' && applicationConfigured,
      ServerManagementAction.start =>
        state == 'stopped' && applicationConfigured,
    };
    if (!allowed) return null;
    return _request(
      action.name,
      mayCommit: action != ServerManagementAction.status,
      accept: (response) {
        final next = _parseManagementStatus(response);
        final valid = switch (action) {
          ServerManagementAction.status => true,
          ServerManagementAction.stop => next['state'] == 'stopped',
          ServerManagementAction.start || ServerManagementAction.restart =>
            next['state'] == 'ready' &&
                (next['generation'] as int) > (_status['generation'] as int),
        };
        if (!valid) throw const FormatException('account_response_invalid');
        return _replaceStatus(next);
      },
    );
  }

  Future<Map<String, Object?>?> publishPackages(String digest) async {
    if (digest != _status['packagePublication']) return null;
    return _request(
      packagePublication(digest),
      mayCommit: true,
      accept: (response) {
        if (response
            case {'state': 'published', 'configurationHash': final String hash}
            when response.length == 2 && isSha256Hex(hash)) {
          final next = Map.of(_status)
            ..['state'] = 'stopped'
            ..['plugins'] = null
            ..['resources'] = null
            ..['packageSelection'] = _status['packageTarget']
            ..remove('packagePublication')
            ..remove('packageTarget');
          return _replaceStatus(Map.unmodifiable(next));
        }
        throw const FormatException('account_response_invalid');
      },
    );
  }

  Future<Map<String, Object?>?> manageMaintenance(
    Map<String, Object?> maintenance,
  ) async {
    if (_status['maintenancePending'] is! bool) return null;
    return _request(
      {'maintenance': maintenance},
      mayCommit: maintenance['operation'] != 'list',
      accept: (response) {
        if (!validMaintenanceReport(response)) {
          throw const FormatException('maintenance_receipt_invalid');
        }
        _status = Map.unmodifiable({
          ..._status,
          'maintenancePending': response['plan'] != null,
        });
        return response;
      },
    );
  }

  Future<Map<String, Object?>?> manageAnnouncements(
    Map<String, Object?> announcement,
  ) async {
    if (_status['announcements'] != true) return null;
    return _request(
      {'announcement': announcement},
      mayCommit: announcement['operation'] != 'list',
      rejectionCodes: const {
        'announcement_capacity',
        'announcement_busy',
        'announcement_schedule_elapsed',
        'announcement_missing',
        'announcement_recipient_unavailable',
        'maintenance_rule_in_use',
      },
      accept: (response) {
        switch ((announcement['operation'], response)) {
          case ('create', {'state': 'created', 'id': final String id})
              when response.length == 2 && announcementId(id):
          case ('remove', {'state': 'removed', 'id': final String id})
              when response.length == 2 && id == announcement['id']:
          case ('list', {'state': 'listed', 'rules': final List _})
              when response.length == 2:
            return response;
          default:
            throw const FormatException('announcement_receipt_invalid');
        }
      },
    );
  }
}
