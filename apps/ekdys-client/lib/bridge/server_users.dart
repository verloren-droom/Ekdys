part of 'account_connection.dart';

typedef ServerUser = ({String id, bool enabled, String? deletionStatus});
bool validServerUserQuery(String value) =>
    value.isNotEmpty &&
    value.length <= 254 &&
    value.codeUnits.every((unit) => unit >= 33 && unit <= 126);

typedef ServerUserPage = ({List<ServerUser> users, String? next});

bool validUserDetails(Map<String, Object?> value, String user) {
  if (value.length == 2 && value['id'] == user) {
    return const {'deleted', 'deletion_pending'}.contains(value['status']);
  }
  if (value
      case {
        'id': final String id,
        'enabled': bool(),
        'email': final String email,
        'registeredDevices': final int devices,
        'connections': final addresses,
      }
      when value.length == 5 &&
          id == user &&
          AccountConnection.validAccountMailbox(email) &&
          devices >= 0 &&
          devices <= 8) {
    if (addresses == null) return true;
    if (addresses case {'count': final int count, 'addresses': final List ips}
        when addresses.length == 2 &&
            count >= 0 &&
            ips.length == count.clamp(0, 8)) {
      return ips.every(
        (v) =>
            v is String && !v.contains('/') && canonicalServerNetwork(v) == v,
      );
    }
  }
  return false;
}

typedef AvatarReviewEntry = ({String user, String name, String id, int bytes});

extension ServerUsers on ServerManagement {
  Future<Map<String, Object?>?> manageModeration(
    Map<String, Object?> moderation,
  ) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {'profile-moderation': moderation},
      mayCommit: const {
        'configure',
        'decide',
      }.contains(moderation['operation']),
      accept: (response) {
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
          _avatarQueue = Set<String>.unmodifiable(ids.cast<String>());
        } else if (moderation['operation'] == 'decide') {
          if (response['submission'] != moderation['submission'] ||
              response['approved'] != moderation['approve']) {
            throw const FormatException('profile_decision');
          }
          _avatarQueue = Set.unmodifiable(
            _avatarQueue.where((id) => id != response['submission']),
          );
        }
        return response;
      },
    );
  }

  Future<({List<AvatarReviewEntry> rows, String? next})?> avatarReviewPage({
    String? after,
  }) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {
        'profile-moderation': {'operation': 'queue', 'after': after},
      },
      mayCommit: false,
      accept: (page) {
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
                when AccountConnection._accountId.hasMatch(user) &&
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
          if (after == null && next == null) {
            _avatarQueue = Set.unmodifiable(ids);
          }
          return (rows: rows, next: next);
        }
        throw const FormatException('profile_queue');
      },
    );
  }

  Future<ServerUserPage?> listUsers({String? after, String? query}) async {
    if (_status['userDirectory'] != true ||
        (after != null && !AccountConnection._accountId.hasMatch(after)) ||
        (query != null && !validServerUserQuery(query))) {
      return null;
    }
    return _request(
      {
        'users': {'after': after, 'query': ?query},
      },
      mayCommit: false,
      rejectionCodes: const {'user_directory_unavailable'},
      accept: (result) {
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
                    AccountConnection._accountId.hasMatch(id) &&
                    (previous == null || id.compareTo(previous) > 0)) {
              users.add((id: id, enabled: enabled, deletionStatus: null));
              previous = id;
            } else if (row
                case {'id': final String id, 'status': final String status}
                when row.length == 2 &&
                    AccountConnection._accountId.hasMatch(id) &&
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
      },
    );
  }

  Future<Map<String, Object?>?> userDetails(String user) async {
    if (_status['userDirectory'] != true ||
        !AccountConnection._accountId.hasMatch(user)) {
      return null;
    }
    return _request(
      {
        'user-details': {'user': user},
      },
      mayCommit: false,
      accept: (response) {
        if (!validUserDetails(response, user)) {
          throw const FormatException('user_details_invalid');
        }
        return response;
      },
    );
  }
}
