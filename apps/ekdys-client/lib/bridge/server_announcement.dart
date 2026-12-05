import 'dart:convert';

import '../display_text.dart';

enum AnnouncementStyle {
  dialog(1024),
  toast(240);

  const AnnouncementStyle(this.maxBytes);
  final int maxBytes;

  bool accepts(String text) =>
      text.isNotEmpty &&
      text.length <= maxBytes &&
      utf8.encode(text).length <= maxBytes;
}

const maxAnnouncementRecipients = 12;
const maxAnnouncementAudience = 64;
const maxAnnouncementTitleBytes = 64;
const _lastAnnouncementTime = 4102444800000;

bool validAnnouncementTitle(String title) {
  if (utf8.encode(title).length > maxAnnouncementTitleBytes) return false;
  try {
    return displayTitle(title) == title;
  } on FormatException {
    return false;
  }
}

enum AnnouncementTrigger {
  immediate('immediate'),
  scheduled('scheduled'),
  daily('daily'),
  firstConnection('first_connection');

  const AnnouncementTrigger(this.wire);
  final String wire;

  bool get timed => this == scheduled || this == daily;
}

bool announcementId(String value) =>
    value.length == 32 &&
    value != '0' * 32 &&
    RegExp(r'^[0-9a-f]{32}$').hasMatch(value);

final class ServerAnnouncement {
  const ServerAnnouncement(
    this.id,
    this.style,
    this.title,
    this.publishedAt,
    this.text,
  );

  final String id;
  final AnnouncementStyle style;
  final String title;
  final DateTime publishedAt;
  final String text;

  static ServerAnnouncement parse(Map value) {
    if (value
        case {
          'id': final String id,
          'style': final String mode,
          'text': final String text,
          'title': final String title,
          'publishedAt': final int publishedAt,
        }
        when value.length == 5 &&
            announcementId(id) &&
            validAnnouncementTitle(title) &&
            publishedAt > 0 &&
            publishedAt <= _lastAnnouncementTime) {
      for (final style in AnnouncementStyle.values) {
        if (style.name == mode && style.accepts(text)) {
          return ServerAnnouncement(
            id,
            style,
            title,
            DateTime.fromMillisecondsSinceEpoch(publishedAt),
            text,
          );
        }
      }
    }
    throw const FormatException('announcement_invalid');
  }
}

final class AnnouncementDelivery {
  const AnnouncementDelivery(this.active, this.notice);

  final bool active;
  final ServerAnnouncement? notice;

  static AnnouncementDelivery parse(Map value) {
    if (value case {'active': final bool active, 'notice': final notice}
        when value.length == 2) {
      if (notice == null) return AnnouncementDelivery(active, null);
      if (!active && notice is Map) {
        return AnnouncementDelivery(false, ServerAnnouncement.parse(notice));
      }
    }
    throw const FormatException('announcement_invalid');
  }
}

typedef AnnouncementSummary = ({String id, String title, DateTime publishedAt});

final class AnnouncementHistory {
  const AnnouncementHistory(this.entries, this.notice);

  final List<AnnouncementSummary> entries;
  final ServerAnnouncement? notice;

  static AnnouncementHistory parse(Map value, String? rule) {
    if (value
        case {'active': false, 'notice': null, 'history': final Map history}
        when value.length == 3 && history.length == 2) {
      final visible = history['notice'];
      final rows = history['entries'];
      if (rows is List && rows.length <= 12) {
        if (rule == null && history.containsKey('notice') && visible == null) {
          final entries = <AnnouncementSummary>[];
          final ids = <String>{};
          for (final row in rows) {
            if (row
                case {
                  'id': final String id,
                  'title': final String title,
                  'publishedAt': final int at,
                }
                when row.length == 3 &&
                    announcementId(id) &&
                    ids.add(id) &&
                    validAnnouncementTitle(title) &&
                    at > 0 &&
                    at <= _lastAnnouncementTime) {
              entries.add((
                id: id,
                title: title,
                publishedAt: DateTime.fromMillisecondsSinceEpoch(at),
              ));
            } else {
              throw const FormatException('announcement_history_invalid');
            }
          }
          return AnnouncementHistory(List.unmodifiable(entries), null);
        }
        if (rule != null && rows.isEmpty && history.containsKey('notice')) {
          final notice = visible is Map
              ? ServerAnnouncement.parse(visible)
              : null;
          if (visible == null || notice?.id == rule) {
            return AnnouncementHistory(const [], notice);
          }
        }
      }
    }
    throw const FormatException('announcement_history_invalid');
  }
}

typedef AnnouncementRule = ({
  String id,
  AnnouncementStyle style,
  AnnouncementTrigger trigger,
  DateTime? at,
  String preview,
  String title,
  int? recipientCount,
});

List<AnnouncementRule> parseAnnouncementRules(Object? value) {
  if (value is! List || value.length > 12) {
    throw const FormatException('announcement_rules_invalid');
  }
  return value
      .map((entry) {
        if (entry
            case {
              'id': final String id,
              'style': final String style,
              'trigger': final String trigger,
              'at': final at,
              'preview': final String preview,
              'title': final String title,
              'recipientCount': final int? recipientCount,
            }
            when entry.length == 7 &&
                announcementId(id) &&
                validAnnouncementTitle(title) &&
                preview.length <= 24 &&
                (recipientCount == null ||
                    (recipientCount >= 1 &&
                        recipientCount <= maxAnnouncementAudience))) {
          final selectedStyle = AnnouncementStyle.values
              .where((item) => item.name == style)
              .firstOrNull;
          final selectedTrigger = AnnouncementTrigger.values
              .where((item) => item.wire == trigger)
              .firstOrNull;
          if (selectedStyle != null &&
              selectedTrigger != null &&
              (selectedTrigger.timed
                  ? at is int && at > 0 && at <= 4102444800000
                  : at == null)) {
            return (
              id: id,
              style: selectedStyle,
              trigger: selectedTrigger,
              at: at == null
                  ? null
                  : DateTime.fromMillisecondsSinceEpoch(at as int),
              preview: preview,
              title: title,
              recipientCount: recipientCount,
            );
          }
        }
        throw const FormatException('announcement_rules_invalid');
      })
      .toList(growable: false);
}

bool validMaintenanceReport(Map response) {
  if (response case {'state': 'listed', 'plan': final plan, 'last': final last}
      when response.length == 3) {
    if (last != null && !_validOutcome(last)) return false;
    if (plan == null) return true;
    if (plan
        case {
          'id': final String id,
          'generation': final int generation,
          'action': final action,
          'due': final int due,
          'confirmed': final int seen,
          'recipients': final int total,
          'notice': final Map notice,
        }
        when plan.length == 7 &&
            announcementId(id) &&
            generation >= 0 &&
            due > 0 &&
            due <= _lastAnnouncementTime &&
            total >= 1 &&
            total <= maxAnnouncementAudience &&
            seen >= 0 &&
            seen <= total) {
      if (action is Map) {
        final digest = action['publish-packages'];
        if (action.length != 1 ||
            digest is! List ||
            digest.length != 32 ||
            !digest.every((n) => n is int && n >= 0 && n <= 255)) {
          return false;
        }
      } else if (!const {'start', 'stop', 'restart'}.contains(action)) {
        return false;
      }
      if (notice
          case {
            'operation': 'create',
            'title': final String title,
            'text': final String body,
            'style': final String style,
            'trigger': final String trigger,
            'at': final at,
            'recipients': final audience,
          }
          when notice.length == 7) {
        final selected = AnnouncementStyle.values
            .where((s) => s.name == style)
            .firstOrNull;
        final timed =
            trigger == 'scheduled' && at == due ||
            trigger == 'immediate' && at == null;
        final recipients =
            audience == null ||
            (audience is List &&
                audience.length == total &&
                audience.length <= maxAnnouncementRecipients &&
                audience.toSet().length == audience.length &&
                audience.every(
                  (id) =>
                      id is String &&
                      id.startsWith('user:') &&
                      announcementId(id.substring(5)),
                ));
        return timed &&
            recipients &&
            validAnnouncementTitle(title) &&
            selected?.accepts(body) == true;
      }
    }
  }
  return false;
}

bool _validOutcome(Object last) {
  if (last case {'id': final String id, 'state': final String state}
      when announcementId(id)) {
    if (state == 'unknown') {
      return last.length == 3 &&
          last['code'] is String &&
          RegExp(r'^[a-z_]{1,80}$').hasMatch(last['code'] as String);
    }
    return last.length == 2 &&
        const {'completed', 'rejected', 'cancelled', 'changed'}.contains(state);
  }
  return false;
}
