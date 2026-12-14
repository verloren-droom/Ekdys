import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/server_plugin_selection.dart';
import '../../display_text.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../page_layout.dart';
import '../search_input.dart';
import 'word_list_import.dart';

typedef AdministrationTarget = ({ServerPluginPackage package, int generation});

AdministrationTarget? administrationTarget(AccountConnection connection) {
  if (!connection.administrator) return null;
  final status = connection.management?.status;
  if (status case {
    'state': 'ready',
    'generation': final int generation,
    'plugins': {
      'application': {
        'id': final String id,
        'state': 'enabled',
        'administration': true,
      },
    },
    'packageSelection': final Object selection,
  }) {
    final package = ServerPluginSelection.parse(selection).application;
    if (package != null && package.id == id) {
      return (package: package, generation: generation);
    }
  }
  return null;
}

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

class ServerPluginAdministration extends StatefulWidget {
  const ServerPluginAdministration({
    super.key,
    required this.target,
    required this.connection,
    required this.strings,
    required this.showDetails,
    required this.onOpenDetails,
  });
  final AdministrationTarget target;
  final AccountConnection connection;
  final ClientStrings strings;
  final bool showDetails;
  final VoidCallback onOpenDetails;
  @override
  State<ServerPluginAdministration> createState() =>
      _ServerPluginAdministrationState();
}

class _ServerPluginAdministrationState
    extends State<ServerPluginAdministration> {
  _Description? _description;
  int _section = 0;
  _Operation? _list;
  Map<String, Object?>? _page;
  Set<String> _activeRows = const {};
  ({String title, String subject, Map<String, Object?> data})? _details;
  double _listOffset = 0;
  bool _retry = false;
  bool _loading = false;
  final _search = TextEditingController();
  String _query = '';

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  @override
  void didUpdateWidget(ServerPluginAdministration oldWidget) {
    super.didUpdateWidget(oldWidget);
    final showDetails = widget.showDetails;
    if (oldWidget.showDetails == showDetails) return;
    if (!showDetails) _details = null;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!mounted || widget.showDetails != showDetails) return;
      final position = Scrollable.maybeOf(
        context,
        axis: Axis.vertical,
      )?.position;
      if (position == null) return;
      final offset = showDetails ? position.minScrollExtent : _listOffset;
      position.jumpTo(
        offset
            .clamp(position.minScrollExtent, position.maxScrollExtent)
            .toDouble(),
      );
    });
  }

  bool get _current =>
      mounted && administrationTarget(widget.connection) == widget.target;
  Future<Map<String, Object?>> _request(
    String id, {
    String? value,
    String? locale,
    String? query,
  }) async {
    if (!_current) throw StateError('management_plugin_changed');
    final result = await widget.connection.management?.pluginCommand(
      plugin: widget.target.package.id,
      command: {
        'operation': id,
        'value': ?value,
        'locale': ?locale,
        'query': ?query,
      },
    );
    if (result == null || !_current) {
      throw StateError('management_plugin_changed');
    }
    return result;
  }

  Future<void> _run(Future<void> Function() task) async {
    if (_loading || !_current) return;
    setState(() {
      _loading = true;
      _retry = false;
    });
    try {
      await task();
    } catch (error) {
      if (mounted && _current) {
        final code = error is PlatformException ? error.code : null;
        final s = widget.strings;
        final message = switch (code) {
          'user_directory_busy' => widget.strings.serverUsersBusy,
          'user_directory_unavailable' => widget.strings.serverUsersUnavailable,
          _ => widget.strings.accountManagementFailed,
        };
        setState(() {
          _retry = true;
          if (code == 'user_directory_busy' ||
              code == 'user_directory_unavailable') {
            _page = null;
            _activeRows = const {};
          }
        });
        await showClientError(
          context,
          s,
          message,
          title: s.pluginSettings,
          presentation: ErrorPresentation.timedToast,
        );
      }
    } finally {
      if (mounted) {
        setState(() {
          _loading = false;
        });
      }
    }
  }

  Future<void> _load() => _run(() async {
    final view = _Description.parse(
      await _request(
        'describe',
        locale: widget.strings.selectedLanguage.locale.languageCode,
      ),
    );
    _description = view;
    await _select(0);
  });

  Future<void> _select(int index) async {
    _section = index;
    _page = null;
    _activeRows = const {};
    await _read(_description!.sections[index].actions.first);
  }

  Future<void> _read(_Operation op, {String? after}) async {
    if (_list != op) {
      _search.clear();
      _query = '';
      _page = null;
      _activeRows = const {};
    }
    _list = op;
    final result = await _request(
      op.id,
      value: after,
      query: op.search?.keyPrefix != null && _query.isNotEmpty ? _query : null,
    );
    if (result.containsKey('entries')) {
      final entries = result['entries'], next = result['nextAfter'];
      if (entries is! List ||
          entries.length > 65 ||
          entries.any((v) => v is! String || v.isEmpty || v.length > 128) ||
          (next != null &&
              (next is! String || next.isEmpty || next.length > 64))) {
        throw const FormatException('management_plugin_response_invalid');
      }
    }
    var active = const <String>{};
    if (op.rowStatus case final status?) {
      if (result['entries'] is! List || result['nextAfter'] != null) {
        throw const FormatException('management_plugin_response_invalid');
      }
      final receipt = await _request(status.read);
      final values = receipt['active'];
      if (receipt.length != 1 ||
          values is! List ||
          values.length > 32 ||
          values.any((v) => v is! String || v.isEmpty || v.length > 128) ||
          values.toSet().length != values.length) {
        throw const FormatException('management_plugin_response_invalid');
      }
      active = values.cast<String>().toSet();
    }
    _page = result;
    _activeRows = active;
  }

  Future<void> _searchKeys(_Operation op, String prefix) async {
    if (_loading || !_current || _list != op) return;
    final value = _search.text.trim().toLowerCase();
    final query = value.startsWith(prefix)
        ? value.substring(prefix.length)
        : value;
    if (value == prefix || !RegExp(r'^[0-9a-f]{0,32}$').hasMatch(query)) {
      final s = widget.strings;
      await showClientError(
        context,
        s,
        s.managementInvalidKeySearch,
        title: op.search?.label ?? s.pluginSettings,
        presentation: ErrorPresentation.timedToast,
      );
      return;
    }
    await _run(() async {
      _query = query;
      _page = null;
      await _read(op);
    });
  }

  Future<void> _toggle(_Operation op, String item, bool enable) async {
    final list = _list;
    if (list == null || _activeRows.contains(item) == enable) return;
    await _run(() async {
      final receipt = await _request(
        enable ? op.id : op.toggleOff!.id,
        value: item,
      );
      if (!const {'updated', 'unchanged'}.contains(receipt['status'])) {
        throw StateError('management_plugin_operation_declined');
      }
      await _read(list);
    });
  }

  Future<void> _importWords(_Operation op) async {
    final limits = op.wordList!;
    final session = widget.connection.session;
    final list = _list;
    bool current() =>
        _current && session == widget.connection.session && _list == list;
    final s = widget.strings;
    if (list == null || _loading) return;
    await _run(() async {
      List<String>? words;
      try {
        words = await pickWordList(
          items: limits.items,
          wordBytes: limits.bytes,
        );
      } on Exception {
        if (mounted && current()) {
          await showClientError(context, s, s.wordImportInvalid);
        }
        return;
      }
      if (!mounted || !current() || words == null || words.isEmpty) return;
      final confirmed = await showClientNotice(
        context,
        kind: NoticeKind.warning,
        title: s.importWordList,
        message: words.join('、'),
        dismissLabel: s.cancel,
        confirmLabel: s.importWordList,
      );
      if (!current() || confirmed != true) return;
      var confirmedCount = 0;
      try {
        for (final word in words) {
          if (!current()) return;
          final reply = await _request(op.id, value: word);
          if (!const {'updated', 'unchanged'}.contains(reply['status'])) break;
          confirmedCount++;
        }
      } on Exception {
        // The last write may have reached the server. Reconcile without replaying it.
      } on StateError {
        // The selected plugin or its session changed during import.
      }
      if (!mounted || !current()) return;
      if (confirmedCount < words.length) {
        await showClientError(
          context,
          s,
          s.wordImportPartial(confirmedCount, words.length),
        );
      }
      if (current()) await _read(list);
    });
  }

  Future<void> _perform(_Operation op, {String? item}) async {
    if (_loading || !_current) return;
    if (op.field == null && item == null) {
      await _run(() => _read(op));
      return;
    }
    final s = widget.strings;
    final session = widget.connection.session;
    String? value = item;
    if (value == null) {
      value = await showDialog<String>(
        context: context,
        builder: (_) => _ManagementValue(
          title: op.label,
          field: op.field!,
          strings: s,
          initial: op.setting == null
              ? ''
              : _page?[op.setting]?.toString() ?? '',
        ),
      );
      if (value == null || !_current) return;
    }
    if (!mounted) return;
    if (op.confirm) {
      final confirmed = await showClientNotice(
        context,
        kind: NoticeKind.warning,
        title: op.label,
        message: value,
        dismissLabel: s.cancel,
        confirmLabel: op.label,
      );
      if (confirmed != true) return;
    }
    if (!_current || widget.connection.session != session) return;
    await _run(() async {
      final result = await _request(op.id, value: value);
      if (result['status'] == 'full') {
        throw StateError('management_plugin_operation_declined');
      }
      if (op.detail) {
        if (!mounted || !_current || widget.connection.session != session) {
          return;
        }
        _listOffset =
            Scrollable.maybeOf(context, axis: Axis.vertical)?.position.pixels ??
            0;
        _details = (title: op.label, subject: value!, data: result);
        widget.onOpenDetails();
      } else {
        await _read(_list!);
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final view = _description;
    final busy = _loading || widget.connection.busy;
    final theme = Theme.of(context);
    if (widget.showDetails) {
      if (_details case final details? when view != null) {
        return PageSection(
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 16,
            children: [
              ListTile(
                contentPadding: EdgeInsets.zero,
                title: Text(details.title, style: theme.textTheme.titleLarge),
                subtitle: SelectableText(visibleManifestText(details.subject)),
              ),
              _Report(value: details.data, labels: view.labels),
            ],
          ),
        );
      }
      return PageSection(child: Text(s.pluginSettingsUnavailable));
    }
    final section = view?.sections[_section];
    final rawEntries = _page?['entries'];
    final list = _list;
    final search = list?.search;
    final keyPrefix = search?.keyPrefix;
    final toggle = section?.rows
        .where((op) => op.toggleOff != null)
        .firstOrNull;
    final rowActions =
        section?.rows.where((op) => op.toggleOff == null) ??
        const <_Operation>[];
    final matches = rawEntries is List
        ? rawEntries.cast<String>().where(
            (entry) =>
                keyPrefix != null || entry.toLowerCase().contains(_query),
          )
        : const <String>[];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        if (view != null) ...[
          Text(view.title, style: theme.textTheme.headlineSmall),
          Wrap(
            spacing: 8,
            runSpacing: 6,
            children: [
              for (final (i, entry) in view.sections.indexed)
                ChoiceChip(
                  avatar: Icon(entry.icon, size: 18),
                  label: Text(entry.title),
                  selected: i == _section,
                  showCheckmark: false,
                  onSelected: busy ? null : (_) => _run(() => _select(i)),
                ),
            ],
          ),
        ],
        if (_retry)
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: TextButton.icon(
              onPressed: busy
                  ? null
                  : () => view == null ? _load() : _run(() => _read(_list!)),
              icon: const Icon(Icons.refresh),
              label: Text(s.retryManagement),
            ),
          ),
        if (section != null && view != null)
          if (_page case final page?
              when section.actions.any((op) => op.setting != null))
            PageSection(
              child: Column(
                children: [
                  for (final op in section.actions)
                    if (op.setting != null &&
                        (page[op.setting] is num || page[op.setting] is String))
                      ListTile(
                        contentPadding: EdgeInsets.zero,
                        title: Text(op.label),
                        subtitle: Text(page[op.setting].toString()),
                        trailing: IconButton(
                          tooltip: op.label,
                          onPressed: busy ? null : () => _perform(op),
                          icon: const Icon(Icons.edit_outlined),
                        ),
                      ),
                ],
              ),
            )
          else
            PageSection(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 10,
                children: [
                  Row(
                    spacing: 8,
                    children: [
                      Expanded(
                        child: search != null
                            ? SearchInput(
                                key: ValueKey('search-plugin-${list!.id}'),
                                label: search.label,
                                controller: _search,
                                enabled: !busy,
                                onChanged: keyPrefix == null
                                    ? (value) => setState(
                                        () =>
                                            _query = value.trim().toLowerCase(),
                                      )
                                    : (value) {
                                        if (value.trim().isEmpty &&
                                            _query.isNotEmpty) {
                                          _searchKeys(list, keyPrefix);
                                        }
                                      },
                                onSearch: keyPrefix == null
                                    ? null
                                    : () => _searchKeys(list, keyPrefix),
                              )
                            : Text(
                                _list?.label ?? section.title,
                                style: theme.textTheme.titleMedium,
                              ),
                      ),
                      IconButton(
                        tooltip: s.refreshServerStatus,
                        icon: const Icon(Icons.refresh),
                        onPressed: busy
                            ? null
                            : () => _run(() => _read(_list!)),
                      ),
                    ],
                  ),
                  if (section.actions.length > 1)
                    Wrap(
                      spacing: 8,
                      runSpacing: 6,
                      children: [
                        for (final op in section.actions.where(
                          (op) => op != _list && op.setting == null,
                        ))
                          OutlinedButton(
                            onPressed: busy ? null : () => _perform(op),
                            child: Text(op.label),
                          ),
                        for (final op in section.actions.where(
                          (op) => op.wordList != null,
                        ))
                          OutlinedButton.icon(
                            onPressed: busy ? null : () => _importWords(op),
                            icon: const Icon(Icons.file_upload_outlined),
                            label: Text(s.importWordList),
                          ),
                      ],
                    ),
                  if (_page case final page?) ...[
                    if (rawEntries is List) ...[
                      if (matches.isEmpty)
                        Padding(
                          padding: const EdgeInsets.symmetric(vertical: 12),
                          child: Text(
                            search != null && _query.isNotEmpty
                                ? s.emptyManagementSearch
                                : s.emptyManagementList,
                            style: theme.textTheme.bodyMedium,
                          ),
                        ),
                      for (final item in matches)
                        ListTile(
                          contentPadding: EdgeInsets.zero,
                          leading: Icon(section.icon),
                          title: SelectableText(visibleManifestText(item)),
                          subtitle: _activeRows.contains(item)
                              ? Text(
                                  _list!.rowStatus!.label,
                                  style: theme.textTheme.labelMedium?.copyWith(
                                    color: theme.colorScheme.error,
                                  ),
                                )
                              : null,
                          trailing: toggle == null && rowActions.isEmpty
                              ? null
                              : PopupMenuButton<_Operation>(
                                  key: ValueKey('plugin-row-actions-$item'),
                                  tooltip: s.pluginActions,
                                  enabled: !busy,
                                  onSelected: (op) {
                                    if (op.toggleOff != null) {
                                      _toggle(
                                        op,
                                        item,
                                        !_activeRows.contains(item),
                                      );
                                    } else {
                                      _perform(op, item: item);
                                    }
                                  },
                                  itemBuilder: (_) => [
                                    if (toggle != null)
                                      PopupMenuItem(
                                        value: toggle,
                                        child: Semantics(
                                          checked: _activeRows.contains(item),
                                          child: Row(
                                            spacing: 10,
                                            children: [
                                              Icon(
                                                _activeRows.contains(item)
                                                    ? toggle.toggleOff!.icon
                                                    : toggle.icon,
                                                size: 20,
                                              ),
                                              Expanded(
                                                child: Text(
                                                  _activeRows.contains(item)
                                                      ? toggle.toggleOff!.label
                                                      : toggle.label,
                                                ),
                                              ),
                                              SizedBox(
                                                width: 18,
                                                child:
                                                    _activeRows.contains(item)
                                                    ? const Icon(
                                                        Icons.check_rounded,
                                                        size: 18,
                                                      )
                                                    : null,
                                              ),
                                            ],
                                          ),
                                        ),
                                      ),
                                    for (final op in rowActions)
                                      PopupMenuItem(
                                        value: op,
                                        child: Text(op.label),
                                      ),
                                  ],
                                ),
                        ),
                      if (page['nextAfter'] case final String next)
                        Align(
                          alignment: Alignment.centerRight,
                          child: TextButton.icon(
                            onPressed: busy
                                ? null
                                : () => _run(() => _read(_list!, after: next)),
                            icon: const Icon(Icons.navigate_next),
                            label: Text(s.nextManagementPage),
                          ),
                        ),
                    ] else
                      _Report(value: page, labels: view.labels),
                  ],
                ],
              ),
            ),
      ],
    );
  }
}

class _Report extends StatelessWidget {
  const _Report({required this.value, required this.labels});

  final Object? value;
  final Map<String, String> labels;

  String _display(Object? item) =>
      item == null ? '—' : labels[item] ?? visibleManifestText(item.toString());

  bool _isRow(Object? item) =>
      item is Map &&
      item.isNotEmpty &&
      item.values.every(
        (cell) => cell is String || cell is num || cell is bool,
      );

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final items = value;
    final caption = theme.textTheme.labelMedium?.copyWith(
      color: theme.colorScheme.onSurfaceVariant,
    );
    if (items is Map) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          for (final entry in items.entries)
            if (entry.value is List || entry.value is Map)
              Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 6,
                children: [
                  Text(_display(entry.key), style: caption),
                  _Report(value: entry.value, labels: labels),
                ],
              )
            else
              Wrap(
                spacing: 12,
                runSpacing: 2,
                crossAxisAlignment: WrapCrossAlignment.center,
                children: [
                  Text(_display(entry.key), style: caption),
                  SelectableText(_display(entry.value)),
                ],
              ),
        ],
      );
    }
    if (items is List && items.isNotEmpty && items.every(_isRow)) {
      return SelectionArea(
        child: DecoratedBox(
          decoration: BoxDecoration(
            border: Border.all(color: theme.colorScheme.outlineVariant),
            borderRadius: BorderRadius.circular(12),
          ),
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            children: [
              for (final (index, item) in items.indexed) ...[
                if (index != 0) const Divider(height: 1),
                Padding(
                  padding: const EdgeInsets.symmetric(
                    horizontal: 12,
                    vertical: 8,
                  ),
                  child: Wrap(
                    spacing: 12,
                    runSpacing: 4,
                    alignment: WrapAlignment.spaceBetween,
                    crossAxisAlignment: WrapCrossAlignment.center,
                    children: [
                      Text(_display((item as Map).values.first)),
                      for (final entry in item.entries.skip(1))
                        Semantics(
                          label: _display(entry.key),
                          child: Text(_display(entry.value), style: caption),
                        ),
                    ],
                  ),
                ),
              ],
            ],
          ),
        ),
      );
    }
    if (items is List && items.isNotEmpty) {
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 8,
        children: [
          for (final item in items) _Report(value: item, labels: labels),
        ],
      );
    }
    return SelectableText(_display(items is List ? null : items));
  }
}

class _ManagementValue extends StatefulWidget {
  const _ManagementValue({
    required this.title,
    required this.field,
    required this.strings,
    required this.initial,
  });

  final String title;
  final String field;
  final String initial;
  final ClientStrings strings;

  @override
  State<_ManagementValue> createState() => _ManagementValueState();
}

class _ManagementValueState extends State<_ManagementValue> {
  late String _value = widget.initial;

  @override
  Widget build(BuildContext context) => AlertDialog(
    title: Text(widget.title),
    content: TextFormField(
      initialValue: widget.initial,
      autofocus: true,
      maxLength: 64,
      decoration: InputDecoration(labelText: widget.field),
      onChanged: (value) => setState(() => _value = value.trim()),
    ),
    actions: [
      TextButton(
        onPressed: () => Navigator.pop(context),
        child: Text(widget.strings.cancel),
      ),
      FilledButton(
        onPressed: _value.isEmpty ? null : () => Navigator.pop(context, _value),
        child: Text(widget.strings.save),
      ),
    ],
  );
}
