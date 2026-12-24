part of 'account_connection.dart';

enum ServerLogLevel { info, warn, error }

typedef ServerLogEntry = ({
  String id,
  ServerLogLevel level,
  String source,
  String action,
  int generation,
  DateTime? time,
  String result,
  String? code,
});

typedef ServerLogPage = ({
  int page,
  int revision,
  Duration? pollAfter,
  bool more,
  bool writeFailed,
  List<ServerLogEntry> entries,
});

class ServerLogFilter {
  const ServerLogFilter({this.level, this.query = '', this.from, this.until});

  final ServerLogLevel? level;
  final String query;
  final DateTime? from;
  final DateTime? until;

  Map<String, Object?> _encode() => {
    'level': level?.name,
    'query': query,
    'from': from?.millisecondsSinceEpoch,
    'until': until?.millisecondsSinceEpoch,
  };
}

typedef LogCleanupReview = ({int count, String review});

extension ServerLogQueries on ServerManagement {
  Future<LogCleanupReview?> reviewLogCleanup(ServerLogFilter filter) =>
      _request(
        {'review-log-cleanup': filter._encode()},
        mayCommit: false,
        accept: (reply) {
          if (reply
              case {
                'state': 'log-cleanup-review',
                'count': final int count,
                'review': final String review,
              }
              when reply.length == 3 && count >= 0 && isSha256Hex(review)) {
            return (count: count, review: review);
          }
          throw const FormatException('account_response_invalid');
        },
      );

  Future<bool?> clearLogs(ServerLogFilter filter, LogCleanupReview review) =>
      _request(
        {
          'clear-logs': {'filter': filter._encode(), 'review': review.review},
        },
        mayCommit: true,
        accept: (reply) {
          if (reply
              case {
                'state': 'partial',
                'code': 'management_log_cleanup_unknown',
                'removed': final int removed,
              }
              when reply.length == 3 &&
                  removed >= 0 &&
                  removed < review.count) {
            throw const AccountFailure(code: 'management_log_cleanup_unknown');
          }
          if (reply['state'] != 'logs-cleared' ||
              reply['removed'] != review.count ||
              reply.length != 2) {
            throw const FormatException('account_response_invalid');
          }
          return true;
        },
      );

  Future<ServerLogPage?> logs({
    int? before,
    ServerLogPage? current,
    bool background = false,
    ServerLogFilter filter = const ServerLogFilter(),
  }) => _request(
    {
      'logs': {
        'before': before,
        'revision': current?.revision,
        'filter': filter._encode(),
      },
    },
    mayCommit: false,
    background: background,
    accept: (reply) {
      const invalid = FormatException('account_response_invalid');
      if (reply
          case {
            'state': 'rejected',
            'code': 'management_rate_limited',
            'retryAfterMs': final int wait,
          }
          when reply.length == 3 && wait > 0) {
        throw AccountFailure(
          code: 'management_rate_limited',
          retryAfter: Duration(milliseconds: wait),
        );
      }
      if (current != null &&
          before == null &&
          reply.length == 1 &&
          reply['state'] == 'logs-current') {
        return current;
      }
      if (reply
          case {
            'state': 'logs',
            'page': final int page,
            'revision': final int revision,
            'pollAfterMs': final int? pollAfter,
            'more': final bool more,
            'writeFailed': final bool failed,
            'entries': final List entries,
          }
          when reply.length == 7 &&
              revision >= 0 &&
              (pollAfter == null || pollAfter > 0) &&
              page >= 0 &&
              (before == null || page < before) &&
              (page == 0) == entries.isEmpty &&
              (!more || page > 1)) {
        final rows = <ServerLogEntry>[];
        int? previous;
        for (final entry in entries) {
          if (entry
              case {
                'id': final String id,
                'source': final String source,
                'level': final String severity,
                'action': final String action,
                'generation': final int generation,
                'at': final int? at,
                'code': final String? code,
                'result': final String result,
              }
              when entry.length == 8 &&
                  generation >= 0 &&
                  (at == null || at > 0 && at <= 8640000000000000) &&
                  id.startsWith('$page.') &&
                  RegExp(r'^[a-z][a-z-]*$').hasMatch(source) &&
                  RegExp(r'^[a-z][a-z0-9.-]*$').hasMatch(action) &&
                  (code == null ||
                      RegExp(r'^[a-z][a-z0-9_]*$').hasMatch(code))) {
            final index = int.tryParse(id.substring(id.indexOf('.') + 1));
            final actual = switch (result) {
              'completed' => ServerLogLevel.info,
              'partial' || 'rejected' => ServerLogLevel.warn,
              'failed' => ServerLogLevel.error,
              _ => throw invalid,
            };
            if (index == null ||
                index <= 0 ||
                id != '$page.$index' ||
                previous != null && index >= previous ||
                actual.name != severity ||
                filter.level != null && filter.level != actual) {
              throw invalid;
            }
            previous = index;
            rows.add((
              id: id,
              source: source,
              level: actual,
              action: action,
              generation: generation,
              time: at == null ? null : DateTime.fromMillisecondsSinceEpoch(at),
              result: result,
              code: code,
            ));
          } else {
            throw invalid;
          }
        }
        return (
          page: page,
          revision: revision,
          pollAfter: pollAfter == null
              ? null
              : Duration(milliseconds: pollAfter),
          more: more,
          writeFailed: failed,
          entries: rows,
        );
      }
      throw invalid;
    },
  );
}
