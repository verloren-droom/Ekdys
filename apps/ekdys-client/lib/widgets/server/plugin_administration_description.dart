part of 'server_plugin_administration.dart';

typedef _Operation = ({
  String id,
  String label,
  String? field,
  bool confirm,
  ({int items, int bytes})? wordList,
  String? setting,
  bool detail,
  ({String label, String? keyPrefix})? search,
  ({String read, String label})? rowStatus,
  ({String id, String label, IconData icon})? toggleOff,
  IconData icon,
});
typedef _Section = ({
  String title,
  IconData icon,
  List<_Operation> actions,
  List<_Operation> rows,
});

class _Description {
  const _Description(this.title, this.sections, this.labels);
  final String title;
  final List<_Section> sections;
  final Map<String, String> labels;

  // A locale change may reorder sections and translate text. Existing
  // results and confirmations are only valid for the original operations.
  int translatedSection(_Section previous) {
    final index = sections.indexWhere(
      (section) => section.actions.first.id == previous.actions.first.id,
    );
    if (index >= 0 &&
        _sameOperations(previous.actions, sections[index].actions) &&
        _sameOperations(previous.rows, sections[index].rows)) {
      return index;
    }
    throw const FormatException('management_plugin_response_invalid');
  }

  static bool _sameOperations(List<_Operation> before, List<_Operation> after) {
    if (before.length != after.length) return false;
    final byId = {for (final op in before) op.id: op};
    for (final op in after) {
      final original = byId[op.id];
      if (original == null ||
          (original.field == null) != (op.field == null) ||
          original.confirm != op.confirm ||
          original.wordList != op.wordList ||
          original.setting != op.setting ||
          original.detail != op.detail ||
          (original.search == null) != (op.search == null) ||
          original.search?.keyPrefix != op.search?.keyPrefix ||
          original.rowStatus?.read != op.rowStatus?.read ||
          original.toggleOff?.id != op.toggleOff?.id) {
        return false;
      }
    }
    return true;
  }

  static _Description parse(Map<String, Object?> data) {
    Never invalid() =>
        throw const FormatException('management_plugin_response_invalid');
    String label(Object? value) =>
        value is String ? displayTitle(value, maxCharacters: 80) : invalid();
    IconData actionIcon(Object? icon, IconData fallback) => switch (icon) {
      null => fallback,
      'volumeOn' => Icons.volume_up_outlined,
      'volumeOff' => Icons.volume_off_outlined,
      _ => invalid(),
    };
    final identifier = RegExp(r'^[a-zA-Z][a-zA-Z_]{0,31}$');
    final byId = <String, _Operation>{};
    if (data['operations'] case final List entries
        when entries.isNotEmpty && entries.length <= 16) {
      for (final entry in entries) {
        if (entry case {'id': final String id, 'label': final String name}
            when identifier.hasMatch(id) &&
                !byId.containsKey(id) &&
                entry.keys.every(
                  (key) => const {
                    'id',
                    'label',
                    'field',
                    'confirm',
                    'wordList',
                    'setting',
                    'detail',
                    'search',
                    'rowStatus',
                    'toggleOff',
                    'icon',
                  }.contains(key),
                ) &&
                (!entry.containsKey('confirm') || entry['confirm'] is bool)) {
          final limits = entry['wordList'];
          final wordList = switch (limits) {
            {'items': final int items, 'bytes': final int bytes}
                when limits.length == 2 &&
                    items > 0 &&
                    items <= 32 &&
                    bytes > 0 &&
                    bytes <= 64 &&
                    entry.containsKey('field') &&
                    entry['confirm'] != true =>
              (items: items, bytes: bytes),
            null when !entry.containsKey('wordList') => null,
            _ => invalid(),
          };
          final setting = entry['setting'];
          if (setting != null &&
              (setting is! String || !identifier.hasMatch(setting))) {
            invalid();
          }
          final rawSearch = entry['search'];
          final search = switch (rawSearch) {
            {'label': final String name} when rawSearch.length == 1 => (
              label: label(name),
              keyPrefix: null,
            ),
            {'label': final String name, 'keyPrefix': final String prefix}
                when rawSearch.length == 2 &&
                    RegExp(r'^[a-z][a-z0-9_-]{0,15}:$').hasMatch(prefix) =>
              (label: label(name), keyPrefix: prefix),
            null when !entry.containsKey('search') => null,
            _ => invalid(),
          };
          if ((entry.containsKey('detail') && entry['detail'] != true) ||
              (search != null &&
                  (entry.containsKey('field') || entry['confirm'] == true))) {
            invalid();
          }
          final rawStatus = entry['rowStatus'];
          final rowStatus = switch (rawStatus) {
            null => null,
            {'read': final String read, 'label': final String name}
                when rawStatus.length == 2 &&
                    identifier.hasMatch(read) &&
                    read != id &&
                    !entry.containsKey('field') =>
              (read: read, label: label(name)),
            _ => invalid(),
          };
          final toggleOff = switch (entry['toggleOff']) {
            null when !entry.containsKey('toggleOff') => null,
            {'id': final String off, 'label': final String title}
                when (entry['toggleOff'] as Map).keys.every(
                      (key) => const {'id', 'label', 'icon'}.contains(key),
                    ) &&
                    identifier.hasMatch(off) &&
                    off != id =>
              (
                id: off,
                label: label(title),
                icon: actionIcon(
                  entry['toggleOff']['icon'],
                  Icons.toggle_off_outlined,
                ),
              ),
            _ => invalid(),
          };
          if ((!entry.containsKey('field') &&
                  (setting != null || toggleOff != null)) ||
              (toggleOff != null &&
                  (setting != null ||
                      entry['detail'] == true ||
                      entry['confirm'] == true))) {
            invalid();
          }
          byId[id] = (
            id: id,
            label: label(name),
            field: entry.containsKey('field') ? label(entry['field']) : null,
            wordList: wordList,
            confirm: entry['confirm'] == true,
            setting: setting as String?,
            detail: entry['detail'] == true,
            search: search,
            rowStatus: rowStatus,
            toggleOff: toggleOff,
            icon: actionIcon(entry['icon'], Icons.toggle_on_outlined),
          );
        } else {
          invalid();
        }
      }
    } else {
      invalid();
    }
    final sections = <_Section>[];
    final used = <String>{};
    List<_Operation> resolve(Object? items) {
      if (items is! List || items.length > byId.length) invalid();
      return [
        for (final id in items)
          if (id is String && byId.containsKey(id) && used.add(id))
            byId[id]!
          else
            invalid(),
      ];
    }

    if (data['sections'] case final List items
        when items.isNotEmpty && items.length <= 8) {
      for (final item in items) {
        if (item
            case {
              'label': final String name,
              'icon': final String icon,
              'actions': final List actions,
              'rows': final List rows,
            }
            when item.length == 4 && actions.isNotEmpty) {
          final commands = resolve(actions);
          final rowCommands = resolve(rows);
          final toggles = rowCommands.where((op) => op.toggleOff != null);
          if (commands.first.field != null ||
              commands.first.confirm ||
              commands.any((op) => op.toggleOff != null || op.detail) ||
              commands
                      .where((op) => op.setting != null)
                      .map((op) => op.setting)
                      .toSet()
                      .length !=
                  commands.where((op) => op.setting != null).length ||
              rowCommands.any((op) => op.field == null || op.setting != null) ||
              toggles.length > 1 ||
              (toggles.isNotEmpty && commands.first.rowStatus == null)) {
            invalid();
          }
          sections.add((
            title: label(name),
            icon: switch (icon) {
              'people' => Icons.people_outline,
              'groups' => Icons.forum_outlined,
              'filter' => Icons.filter_alt_outlined,
              'timer' => Icons.timer_outlined,
              'attachments' => Icons.attach_file,
              _ => Icons.tune,
            },
            actions: commands,
            rows: rowCommands,
          ));
        } else {
          invalid();
        }
      }
    } else {
      invalid();
    }
    if (used.length != byId.length) invalid();
    final labels = <String, String>{};
    if (data['labels'] case final Map items when items.length <= 40) {
      for (final entry in items.entries) {
        if (entry.key is! String || !identifier.hasMatch(entry.key as String)) {
          invalid();
        }
        labels[entry.key as String] = label(entry.value);
      }
    } else {
      invalid();
    }
    return _Description(label(data['title']), sections, labels);
  }
}
