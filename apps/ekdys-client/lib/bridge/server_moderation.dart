part of 'account_connection.dart';

typedef AvatarReviewEntry = ({String user, String name, String id, int bytes});
typedef ProfileModerationPolicy = ({
  String scope,
  int revision,
  bool avatarReview,
  bool nicknameFilter,
  List<String> words,
});

extension ServerModeration on ServerManagement {
  static const maxWords = 32;
  static const maxWordBytes = 48;
  static final _submission = RegExp(r'^[0-9a-f]{32}$');

  static bool validWords(List<String> words) {
    if (words.length > maxWords) return false;
    final seen = <String>{};
    for (final word in words) {
      if (word.isEmpty ||
          word.startsWith(' ') ||
          utf8.encode(word).length > maxWordBytes ||
          !validNickname('x$word')) {
        return false;
      }
      final folded = foldNickname(word);
      if (folded.isEmpty || !seen.add(folded)) return false;
    }
    return true;
  }

  Future<T?> _moderation<T>(
    Map<String, Object?> moderation, {
    required bool mayCommit,
    required T Function(Map<String, Object?>) accept,
    bool background = false,
  }) async {
    if (_status['userDirectory'] != true) return null;
    return _request(
      {'profile-moderation': moderation},
      mayCommit: mayCommit,
      background: background,
      accept: accept,
    );
  }

  Future<ProfileModerationPolicy?> profileModerationPolicy({
    ProfileModerationPolicy? update,
  }) {
    // Retain the submitted words across the asynchronous channel dispatch.
    final words = update == null
        ? null
        : List<String>.unmodifiable(update.words);
    if (words != null && !validWords(words)) {
      throw const FormatException('words');
    }
    return _moderation(
      update == null
          ? {'operation': 'policy'}
          : {
              'operation': 'configure',
              'scope': update.scope,
              'revision': update.revision,
              'avatar_review': update.avatarReview,
              'nickname_filter': update.nicknameFilter,
              'words': words,
            },
      mayCommit: update != null,
      accept: (result) {
        if (result
            case {
              'scope': final String scope,
              'revision': final int revision,
              'avatar_review': final bool avatar,
              'nickname_filter': final bool filter,
              'words': final List values,
            }
            when result.length == 5 &&
                isSha256Hex(scope) &&
                revision >= 0 &&
                revision <= maxServerUint32 &&
                values.length <= maxWords &&
                values.every((word) => word is String)) {
          final received = List<String>.unmodifiable(values);
          if (validWords(received) &&
              (update == null ||
                  (scope == update.scope &&
                      revision == update.revision + 1 &&
                      avatar == update.avatarReview &&
                      filter == update.nicknameFilter &&
                      listEquals(received, words)))) {
            return (
              scope: scope,
              revision: revision,
              avatarReview: avatar,
              nicknameFilter: filter,
              words: received,
            );
          }
        }
        throw const FormatException('profile_policy');
      },
    );
  }

  Future<void> refreshAvatarSubmissions() async {
    await _moderation(
      {'operation': 'pending'},
      mayCommit: false,
      background: true,
      accept: (response) {
        final ids = response['submissions'];
        if (response.length != 1 ||
            ids is! List ||
            ids.length > 64 ||
            ids.any((id) => id is! String || !_submission.hasMatch(id))) {
          throw const FormatException('profile_queue');
        }
        final submissions = Set<String>.unmodifiable(ids.cast<String>());
        if (submissions.length != ids.length) {
          throw const FormatException('profile_queue');
        }
        if (!setEquals(_avatarQueue, submissions)) {
          _avatarQueue = submissions;
          _connection._changed();
        }
      },
    );
  }

  Future<bool> decideAvatar(
    AvatarReviewEntry row, {
    required bool approve,
  }) async {
    return await _moderation(
          {
            'operation': 'decide',
            'user': row.user,
            'submission': row.id,
            'approve': approve,
          },
          mayCommit: true,
          accept: (response) {
            if (response.length != 2 ||
                response['submission'] != row.id ||
                response['approved'] != approve) {
              throw const FormatException('profile_decision');
            }
            _avatarQueue = Set.unmodifiable(
              _avatarQueue.where((id) => id != row.id),
            );
            return true;
          },
        ) ??
        false;
  }

  Future<({List<AvatarReviewEntry> rows, String? next})?> avatarReviewPage({
    String? after,
  }) async {
    const pageSize = 8;
    if (after != null && !AccountConnection._accountId.hasMatch(after)) {
      return null;
    }
    return _moderation(
      {'operation': 'queue', 'after': after},
      mayCommit: false,
      accept: (page) {
        if (page case {'items': final List items, 'next': final String? next}
            when page.length == 2 && items.length <= pageSize) {
          final rows = <AvatarReviewEntry>[];
          final ids = <String>{};
          var previous = after;
          for (final item in items) {
            if (item
                case {
                  'user': final String user,
                  'name': final String name,
                  'submission': final String id,
                  'bytes': final int bytes,
                }
                when item.length == 4 &&
                    AccountConnection._accountId.hasMatch(user) &&
                    (previous == null || user.compareTo(previous) > 0) &&
                    name.isNotEmpty &&
                    validNickname(name) &&
                    _submission.hasMatch(id) &&
                    ids.add(id) &&
                    AccountAvatarImage.validLength(bytes)) {
              rows.add((user: user, name: name, id: id, bytes: bytes));
              previous = user;
            } else {
              throw const FormatException('profile_queue');
            }
          }
          if (next != null && (rows.length != pageSize || next != previous)) {
            throw const FormatException('profile_cursor');
          }
          if (after == null && next == null) {
            _avatarQueue = Set.unmodifiable(ids);
          }
          return (rows: List<AvatarReviewEntry>.unmodifiable(rows), next: next);
        }
        throw const FormatException('profile_queue');
      },
    );
  }

  /// The caller owns the decoded frames. Returning false ends the transfer
  /// before another private chunk is requested or decoded.
  Future<AccountAvatarImage?> avatarReviewPreview(
    AvatarReviewEntry row, {
    required bool Function(int received) onProgress,
  }) async {
    const chunkSize = 2688;
    if (!AccountAvatarImage.validLength(row.bytes)) {
      throw const FormatException('profile_preview');
    }
    final bytes = Uint8List(row.bytes);
    try {
      for (var offset = 0; offset < bytes.length;) {
        final expected = (bytes.length - offset).clamp(0, chunkSize);
        final part = await _moderation(
          {
            'operation': 'preview',
            'user': row.user,
            'submission': row.id,
            'offset': offset,
          },
          mayCommit: false,
          accept: (result) {
            final pixels = result['pixels'];
            if (result.length != 3 ||
                result['submission'] != row.id ||
                result['offset'] != offset ||
                pixels is! String ||
                pixels.length != ((expected + 2) ~/ 3) * 4) {
              throw const FormatException('profile_preview');
            }
            return base64Decode(pixels);
          },
        );
        if (part == null) return null;
        try {
          if (part.length != expected) {
            throw const FormatException('profile_chunk');
          }
          bytes.setAll(offset, part);
        } finally {
          part.fillRange(0, part.length, 0);
        }
        offset += expected;
        if (!onProgress(offset)) return null;
      }
      return await AccountAvatarImage.decode(bytes);
    } finally {
      bytes.fillRange(0, bytes.length, 0);
    }
  }
}
