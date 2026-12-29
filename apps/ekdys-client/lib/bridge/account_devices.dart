part of 'account_connection.dart';

typedef AccountDevice = ({String id, String platform});
typedef AccountDeviceConnection = ({
  String id,
  AccountDevice device,
  bool incoming,
  bool confirmed,
});

/// Online display metadata is scoped to the current authenticated deployment and account.
/// The privacy preference belongs to this installation and also applies before the next login.
class AccountDevices extends ChangeNotifier {
  AccountDevices(this.account);
  final AccountConnection account;
  static const _preference = 'device.discovery.hidden';
  static const _platforms = {'macos', 'android', 'ios', 'linux', 'windows'};
  static final _id = RegExp(r'^[0-9a-f]{32}$');
  static const _presenceInterval = Duration(seconds: 40);
  List<AccountDevice> devices = const [];
  AccountDeviceConnection? _connection;
  AccountDeviceConnection? get connection => _connection;
  bool _connectionFailed = false;
  bool get connectionFailed => _connectionFailed;
  bool _connectionReceived = false;
  bool hidden = true,
      loaded = false,
      saving = false,
      preferenceFailed = false,
      failed = false,
      received = false,
      unavailable = false;
  bool _disposed = false, _request = false;
  bool get syncing => _request;
  Future<void>? _loading;
  Timer? _timer;
  int? _owner;
  bool _dirty = false;
  int _viewers = 0, _viewGeneration = 0;

  bool get _canShowConnection => _viewers > 0 && !hidden && !preferenceFailed;
  bool get connectionAvailable => _canShowConnection && _connectionReceived;
  bool get canActOnConnection =>
      connectionAvailable && !_request && !account.busy;

  Future<void> load() =>
      _loading ??= _read().whenComplete(() => _loading = null);
  Future<void> _read() async {
    if (loaded || _disposed) return;
    try {
      hidden = await account._preferences.getBool(_preference) ?? false;
      if (_disposed) return;
      loaded = true;
      preferenceFailed = false;
    } catch (_) {
      preferenceFailed = true;
    }
    if (!_disposed) notifyListeners();
  }

  void observe() {
    final session = account.hasDeviceSession ? account.session : null;
    if (_disposed) return;
    if (_owner == session) {
      if (_dirty &&
          !saving &&
          !_request &&
          !account.busy &&
          _timer?.isActive != true) {
        _schedule(Duration.zero);
      }
      return;
    }
    _owner = session;
    _timer?.cancel();
    _clearConnection();
    devices = const [];
    received = false;
    unavailable = false;
    failed = false;
    _dirty = session != null;
    if (_dirty) _schedule(Duration.zero);
  }

  void _schedule(Duration delay) {
    _timer?.cancel();
    if (_owner != null && !_disposed) _timer = Timer(delay, refresh);
  }

  void _scheduleNext() {
    if (_dirty) {
      if (!saving && !account.busy) _schedule(Duration.zero);
    } else if (!unavailable && (!hidden || failed || _viewers > 0)) {
      _schedule(_presenceInterval);
    } else {
      _timer?.cancel();
    }
  }

  Future<void> setHidden(bool value) async {
    if (saving ||
        _disposed ||
        !loaded ||
        (hidden == value && !preferenceFailed)) {
      return;
    }
    saving = true;
    if (value) {
      hidden = true;
      _clearConnection();
    }
    notifyListeners();
    try {
      await account._preferences.setBool(_preference, value);
      hidden = value;
      preferenceFailed = false;
    } catch (_) {
      preferenceFailed = true;
      _clearConnection();
      rethrow;
    } finally {
      saving = false;
      if (!_disposed) {
        _dirty = true;
        notifyListeners();
        await refresh();
      }
    }
  }

  Future<void> retryPreference() async {
    if (loaded) {
      await setHidden(hidden);
    } else {
      await load();
      if (loaded) await refresh();
    }
  }

  Future<void> refresh() async {
    final owner = _owner;
    if (_disposed || owner == null || unavailable) return;
    if (_request) {
      _dirty = true;
      return;
    }
    if (!loaded) await load();
    if (_disposed || _owner != owner || !loaded || _request) return;
    _timer?.cancel();
    if (saving || account.busy) {
      // The writer, request owner or account listener wakes this single pending read.
      _dirty = true;
      return;
    }
    _request = true;
    try {
      // Share one queued refresh. Read the current privacy setting only
      // after any other automatic operation has released the channel.
      while (account.pendingAutomation != null) {
        await account.pendingAutomation;
        if (_disposed || owner != _owner) return;
        if (saving || account.busy) {
          _dirty = true;
          return;
        }
      }
      _dirty = false;
      await _readPresence(owner);
    } finally {
      _request = false;
      if (!_disposed) {
        notifyListeners();
        _scheduleNext();
      }
    }
  }

  Future<void> _readPresence(int owner) async {
    final visible = !hidden;
    final generation = _viewGeneration;
    try {
      final result = await account.workspace(owner, {
        'operation': 'presence',
        'platform': visible ? AccountPlatform.devicePlatform : null,
      }, automatic: true);
      if (_disposed || owner != _owner || visible == hidden) return;
      if (result['status'] == 'rejected' &&
          result['code'] == 'account_presence_unavailable') {
        unavailable = true;
        _clearConnection();
        devices = const [];
        return;
      }
      if (result['status'] != 'presence' || result['listing'] is! Map) {
        throw const FormatException('account_presence_invalid');
      }
      final listing = result['listing'] as Map, items = listing['devices'];
      final hasConnectionStatus = listing.containsKey('connectionStatus');
      if (listing.length != (hasConnectionStatus ? 3 : 2) ||
          listing['visible'] is! bool ||
          items is! List ||
          items.length > 8) {
        throw const FormatException('account_presence_invalid');
      }
      final ids = <String>{};
      devices = List.unmodifiable(
        items.map((entry) {
          final device = _parseDevice(entry);
          if (!ids.add(device.id)) {
            throw const FormatException('account_presence_invalid');
          }
          return device;
        }),
      );
      received = true;
      failed = listing['visible'] != visible;
      if (generation == _viewGeneration && _canShowConnection) {
        if (failed || !hasConnectionStatus) {
          _clearConnection();
        } else {
          _readConnectionStatus(listing['connectionStatus']);
        }
      }
    } catch (_) {
      if (owner == _owner && !_disposed && visible != hidden) {
        failed = true;
        _clearConnection();
        devices = const [];
      }
    }
  }

  static AccountDevice _parseDevice(Object? value) {
    if (value is! Map ||
        value.length != 2 ||
        value['id'] is! String ||
        !_id.hasMatch(value['id'] as String) ||
        !_platforms.contains(value['platform'])) {
      throw const FormatException('account_presence_invalid');
    }
    return (id: value['id'] as String, platform: value['platform'] as String);
  }

  static AccountDeviceConnection? _parseConnection(Object? value) {
    if (value == null) return null;
    if (value is! Map ||
        value.length != 4 ||
        value['id'] is! String ||
        !_id.hasMatch(value['id'] as String) ||
        !{'incoming', 'outgoing'}.contains(value['direction']) ||
        !{'pending', 'confirmed'}.contains(value['state'])) {
      throw const FormatException('account_device_connection_invalid');
    }
    return (
      id: value['id'] as String,
      device: _parseDevice(value['device']),
      incoming: value['direction'] == 'incoming',
      confirmed: value['state'] == 'confirmed',
    );
  }

  void _clearConnection() {
    _viewGeneration++;
    _connection = null;
    _connectionFailed = false;
    _connectionReceived = false;
  }

  void _readConnectionStatus(Object? status) {
    try {
      if (status is! Map ||
          status.length != 1 ||
          !status.containsKey('connection')) {
        throw const FormatException('account_device_connection_invalid');
      }
      final next = _parseConnection(status['connection']);
      if (next != null && !devices.contains(next.device)) {
        throw const FormatException('account_device_connection_invalid');
      }
      _connection = next;
      _connectionReceived = true;
      _connectionFailed = false;
    } on FormatException {
      _clearConnection();
      _connectionFailed = true;
    }
  }

  Future<void> _changeConnection(int owner, Map<String, String> request) async {
    final generation = _viewGeneration;
    bool current() =>
        !_disposed &&
        owner == _owner &&
        generation == _viewGeneration &&
        _canShowConnection;
    _request = true;
    notifyListeners();
    try {
      if (!current() || account.busy) return;
      final result = await account.workspace(owner, {
        'operation': 'connection',
        'request': request,
      });
      if (!current()) return;
      if (result['status'] == 'rejected' &&
          result['code'] == 'account_device_connection_unavailable') {
        _clearConnection();
        return;
      }
      if (result['status'] != 'device_connection' ||
          !result.containsKey('connection')) {
        throw const FormatException('account_device_connection_invalid');
      }
      final next = _parseConnection(result['connection']);
      final action = request['action'];
      if (next != null &&
          (action == 'close' ||
              (action == 'invite' &&
                  (next.device.id != request['device'] ||
                      next.incoming ||
                      next.confirmed)) ||
              (action == 'accept' &&
                  (next.id != request['id'] ||
                      next.device.id != connection?.device.id ||
                      !next.incoming ||
                      !next.confirmed)))) {
        throw const FormatException('account_device_connection_invalid');
      }
      _connection = next;
      _connectionReceived = true;
      _connectionFailed =
          next == null && (action == 'accept' || action == 'invite');
    } catch (_) {
      if (!current()) return;
      _connection = null;
      _connectionReceived = false;
      _connectionFailed = true;
    } finally {
      _request = false;
      if (!_disposed) {
        notifyListeners();
        if (_dirty) _schedule(Duration.zero);
      }
    }
  }

  Future<void> invite(AccountDevice device) async {
    final owner = _owner;
    if (owner == null ||
        !canActOnConnection ||
        connection != null ||
        !devices.contains(device)) {
      return;
    }
    await _changeConnection(owner, {'action': 'invite', 'device': device.id});
  }

  Future<void> respond(
    AccountDeviceConnection observed, {
    required bool accept,
  }) async {
    final owner = _owner;
    if (owner == null ||
        !canActOnConnection ||
        observed != connection ||
        (accept && (!observed.incoming || observed.confirmed))) {
      return;
    }
    await _changeConnection(owner, {
      'action': accept ? 'accept' : 'close',
      'id': observed.id,
    });
  }

  void enter() {
    if (_viewers++ == 0) {
      _dirty = _owner != null;
      if (_dirty) _schedule(Duration.zero);
    }
  }

  void leave() {
    if (--_viewers == 0) {
      _clearConnection();
      if (hidden && received && !failed && !_dirty) {
        _timer?.cancel();
      }
    }
  }

  @override
  void dispose() {
    _disposed = true;
    _timer?.cancel();
    super.dispose();
  }
}
