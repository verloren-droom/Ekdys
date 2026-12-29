import 'dart:convert';

import '../attachment_metadata.dart';
import '../bounded_json.dart';
import '../display_text.dart';
import '../l10n/locale.dart';
import '../local_media.dart';
import '../navigation/navigation_badge.dart';
import '../sha256.dart';
import 'device_access.dart';
import 'plugin_metadata.dart';
import 'plugin_attachments.dart';

typedef PluginTraffic = ({int uploaded, int downloaded, int elapsedMicros});
const _maxHttpsArgumentBytes = 2048;

typedef PluginMedia = ({String resource, int bytes, LocalMediaFormat format});

final _resourceName = RegExp(r'^[a-z][a-z0-9_.-]{0,63}$');

PluginMedia _parseMedia(Object? value) {
  if (value case {'resource': final String resource, 'bytes': final int bytes}
      when value.length == 2 &&
          bytes > 0 &&
          bytes <= 9007199254740991 &&
          _resourceName.hasMatch(resource) &&
          !resource.contains('..') &&
          resource.contains('.')) {
    if (localMediaFormat(resource) case final format?) {
      return (resource: resource, bytes: bytes, format: format);
    }
  }
  throw const FormatException('gui_view_invalid');
}

typedef PluginLocalization = ({
  String? text,
  String? trayLabel,
  String? navigationLabel,
  String? navigationEmptyText,
  Map<String, String> labels,
});

/// Presentation data only. State and authorization tickets stay in the CLI.
final class PluginView {
  const PluginView(
    this.revision,
    this.text,
    this.actions, {
    this.input,
    this.attachments,
    this.media,
    this.items = const [],
    this.navigation,
    this.trayLabel,
    this.statusItems = const [],
    this.badge,
    this.settings = const [],
    this.localizations = const {},
    this.conversation = false,
    this.dialog,
    this.page,
    this.syncAction,
    this.notificationAction,
    this.shortcutActions = const [],
  });
  final int revision;
  final String text;
  final List<PluginAction> actions;
  final PluginTextInput? input;
  final PluginAttachments? attachments;
  final PluginMedia? media;
  final List<PluginListItem> items;
  final PluginWorkspaceNavigation? navigation;
  final String? trayLabel;
  final List<PluginStatusItem> statusItems;
  Map<String, int> get toolbarActivityCounts {
    final toolbar = navigation?.toolbarActions;
    if (toolbar == null || toolbar.isEmpty || statusItems.isEmpty) {
      return const {};
    }
    final counts = <String, int>{};
    for (final item in statusItems) {
      final count = item.count;
      if (item.action case final action?
          when count != null && count > 0 && toolbar.contains(action)) {
        counts.update(
          action,
          (previous) => previous > count ? previous : count,
          ifAbsent: () => count,
        );
      }
    }
    return counts;
  }

  final NavigationBadge? badge;
  final List<PluginSetting> settings;
  final Map<String, PluginLocalization> localizations;
  final bool conversation;
  final PluginDialog? dialog;
  final PluginPage? page;
  final String? syncAction;
  final String? notificationAction;
  final List<PluginAction> shortcutActions;

  PluginLocalization? localized(String tag) => matchLocale(tag, localizations);

  String? senderCaption(PluginListItem item, Map<String, String>? labels) {
    final field = 'item.${item.id}.sender';
    final caption = labels?[field];
    if (caption != null || item.text != null || item.sender == null) {
      return caption;
    }
    // The SDK also emits the default caption for a withdrawn item. Its
    // presence distinguishes that caption from an ordinary sender name.
    return localizations.values.any(
          (language) => language.labels[field] == item.sender,
        )
        ? item.sender
        : null;
  }

  String? localizedTrayLabel(String tag) =>
      trayLabel == null ? null : localized(tag)?.trayLabel ?? trayLabel;

  factory PluginView.parse(Map<String, dynamic> response) {
    final revision = response['revision'];
    final view = response['view'];
    if (revision is! int ||
        revision < 1 ||
        revision > 9007199254740991 ||
        view is! Map<String, dynamic> ||
        !exactFields(view, {
          'text',
          'actions',
          if (view.containsKey('input')) 'input',
          if (view.containsKey('items')) 'items',
          if (view.containsKey('attachments')) 'attachments',
          if (view.containsKey('media')) 'media',
          if (view.containsKey('navigation')) 'navigation',
          if (view.containsKey('trayLabel')) 'trayLabel',
          if (view.containsKey('statusItems')) 'statusItems',
          if (view.containsKey('badge')) 'badge',
          if (view.containsKey('settings')) 'settings',
          if (view.containsKey('localizations')) 'localizations',
          if (view.containsKey('layout')) 'layout',
          if (view.containsKey('page')) 'page',
          if (view.containsKey('dialog')) 'dialog',
          if (view.containsKey('syncAction')) 'syncAction',
          if (view.containsKey('notificationAction')) 'notificationAction',
          if (view.containsKey('shortcutActions')) 'shortcutActions',
        })) {
      throw const FormatException('gui_view_invalid');
    }
    final conversation = view['layout'] == 'conversation';
    final media = view.containsKey('media') ? _parseMedia(view['media']) : null;
    if ((view.containsKey('layout') && !conversation) ||
        (media != null &&
            (conversation ||
                view.containsKey('dialog') ||
                view.containsKey('page')))) {
      throw const FormatException('gui_view_invalid');
    }
    final actions = view['actions'];
    if (actions is! List || actions.length > 10) {
      throw const FormatException('gui_view_invalid');
    }
    final ids = <String>{};
    final parsed = <PluginAction>[];
    for (final action in actions) {
      if (action is! Map<String, dynamic> ||
          !exactFields(action, {
            'id',
            'label',
            if (action.containsKey('device')) 'device',
            if (action.containsKey('https')) 'https',
            if (action.containsKey('icon')) 'icon',
            if (action.containsKey('destructive')) 'destructive',
          }) ||
          (action.containsKey('destructive') &&
              action['destructive'] != true) ||
          (action.containsKey('https') &&
              (action.containsKey('device') ||
                  boundedText(
                    action['https'],
                    _maxHttpsArgumentBytes,
                  ).trim().isEmpty)) ||
          (action.containsKey('device') &&
              !deviceOperations.contains(action['device']))) {
        throw const FormatException('gui_view_invalid');
      }
      final id = _viewId(action['id']);
      final label = displayTitle(boundedText(action['label'], 128));
      if (!ids.add(id) || label.trim().isEmpty) {
        throw const FormatException('gui_view_invalid');
      }
      final icon = action.containsKey('icon')
          ? PluginActionIcon.byName[action['icon']] ??
                (throw const FormatException('gui_view_invalid'))
          : null;
      parsed.add(
        PluginAction(
          id,
          label,
          https: action['https'] as String?,
          device: action['device'] as String?,
          icon: icon,
          destructive: action['destructive'] == true,
        ),
      );
    }
    final page = view.containsKey('page') ? PluginPage.parse(view, ids) : null;
    final text = boundedText(
      view['text'],
      4096,
      preformatted: page?.compose == true,
    );
    final input = view.containsKey('input')
        ? _parseInput(view['input'], ids)
        : null;
    final attachments = view.containsKey('attachments')
        ? parsePluginAttachments(view['attachments'], _viewId)
        : null;
    final listItems = view.containsKey('items')
        ? _parseItems(
            view['items'],
            conversation,
            hasInput: input != null,
            hasAttachments: attachments != null,
          )
        : const <PluginListItem>[];
    final navigation = view.containsKey('navigation')
        ? PluginWorkspaceNavigation.parse(
            view['navigation'],
            ids,
            input?.id,
            conversation: conversation,
            dialogList:
                view['dialog'] is Map<String, dynamic> &&
                !(view['dialog'] as Map<String, dynamic>).containsKey('picker'),
          )
        : null;
    if (conversation &&
        (navigation == null ||
            (navigation.selected == null && listItems.isNotEmpty))) {
      throw const FormatException('gui_view_invalid');
    }
    final dialog = view.containsKey('dialog')
        ? PluginDialog.parse(
            view['dialog'],
            ids,
            input,
            navigation,
            conversation,
          )
        : null;
    if (dialog?.picker != null && listItems.isNotEmpty) {
      throw const FormatException('gui_dialog_invalid');
    }
    if ((navigation != null || listItems.isNotEmpty) &&
        utf8.encode(jsonEncode(view)).length > 15 * 1024) {
      throw const FormatException('gui_view_invalid');
    }
    final trayLabel = view.containsKey('trayLabel')
        ? displayTitle(boundedText(view['trayLabel'], 128))
        : null;
    final rawItems = view.containsKey('statusItems')
        ? view['statusItems']
        : const [];
    if (rawItems is! List || rawItems.length > 4) {
      throw const FormatException('gui_status_invalid');
    }
    final itemIds = <String>{};
    final items = <PluginStatusItem>[];
    for (final item in rawItems) {
      if (item is! Map<String, dynamic> ||
          !exactFields(item, {
            'id',
            'label',
            if (item.containsKey('action')) 'action',
            if (item.containsKey('icon')) 'icon',
            if (item.containsKey('count')) 'count',
          })) {
        throw const FormatException('gui_status_invalid');
      }
      final id = _viewId(item['id']);
      final label = displayTitle(boundedText(item['label'], 128));
      final action = item.containsKey('action')
          ? _viewId(item['action'])
          : null;
      final icon = item.containsKey('icon')
          ? PluginStatusIcon.values
                .where((icon) => icon.name == item['icon'])
                .firstOrNull
          : null;
      if (!itemIds.add(id) ||
          (action != null && !ids.contains(action)) ||
          (icon == null &&
              (item.containsKey('icon') || item.containsKey('count')))) {
        throw const FormatException('gui_status_invalid');
      }
      final count = item.containsKey('count')
          ? _parseCount(item['count'], 'gui_status_invalid')
          : null;
      items.add(
        PluginStatusItem(id, label, action: action, icon: icon, count: count),
      );
    }
    NavigationBadge? badge;
    if (view.containsKey('badge')) {
      final raw = view['badge'];
      if (raw is! Map<String, dynamic> ||
          !exactFields(raw, {if (raw.containsKey('count')) 'count'})) {
        throw const FormatException('gui_badge_invalid');
      }
      badge = NavigationBadge(
        count: raw.containsKey('count')
            ? _parseCount(raw['count'], 'gui_badge_invalid')
            : null,
      );
    }
    final rawSettings = view.containsKey('settings')
        ? view['settings']
        : const [];
    if (rawSettings is! List || rawSettings.length > 8) {
      throw const FormatException('gui_settings_invalid');
    }
    final settingIds = <String>{};
    final settings = <PluginSetting>[];
    for (final raw in rawSettings) {
      if (raw is! Map<String, dynamic> ||
          !exactFields(raw, {'id', 'label', 'enabled'}) ||
          raw['enabled'] is! bool) {
        throw const FormatException('gui_settings_invalid');
      }
      final id = _viewId(raw['id']);
      if (!settingIds.add(id) ||
          ids.contains(id) ||
          input?.id == id ||
          navigation?.id == id ||
          navigation?.entryActions.any((action) => action.id == id) == true) {
        throw const FormatException('gui_settings_invalid');
      }
      settings.add(
        PluginSetting(
          id,
          displayTitle(boundedText(raw['label'], 128)),
          raw['enabled'] as bool,
        ),
      );
    }
    final menuIds = {for (final item in listItems) ?item.menuAction?.id};
    for (final item in listItems) {
      if (item.quoteAction case final action?
          when item.quote == null || menuIds.contains(action)) {
        throw const FormatException('gui_items_invalid');
      }
      for (final id in [?item.menuAction?.id, ?item.quoteAction]) {
        if (ids.contains(id) ||
            input?.id == id ||
            navigation?.id == id ||
            settingIds.contains(id) ||
            navigation?.entryActions.any((other) => other.id == id) == true) {
          throw const FormatException('gui_items_invalid');
        }
      }
    }
    final sync = view.containsKey('syncAction')
        ? _viewId(view['syncAction'])
        : null;
    if (sync != null &&
        (ids.contains(sync) ||
            input?.id == sync ||
            navigation?.id == sync ||
            navigation?.entryActions.any((action) => action.id == sync) ==
                true ||
            listItems.any(
              (item) => item.menuAction?.id == sync || item.quoteAction == sync,
            ) ||
            settings.any((setting) => setting.id == sync))) {
      throw const FormatException('gui_view_invalid');
    }
    final notification = view.containsKey('notificationAction')
        ? _viewId(view['notificationAction'])
        : null;
    if (notification != null &&
        (!conversation ||
            sync == null ||
            !parsed.any(
              (action) =>
                  action.id == notification &&
                  action.device == notificationOperation,
            ) ||
            navigation?.headerActions.contains(notification) == true ||
            navigation?.toolbarActions.contains(notification) == true ||
            items.any((item) => item.action == notification))) {
      throw const FormatException('gui_view_invalid');
    }
    if (attachments != null &&
        (!conversation ||
            input == null ||
            navigation?.selected == null ||
            attachments.send == attachments.read ||
            [attachments.send, attachments.read].any(
              (id) =>
                  ids.contains(id) ||
                  input.id == id ||
                  sync == id ||
                  navigation?.id == id ||
                  navigation?.entryActions.any((action) => action.id == id) ==
                      true ||
                  settings.any((setting) => setting.id == id) ||
                  listItems.any(
                    (item) =>
                        item.menuAction?.id == id || item.quoteAction == id,
                  ),
            ))) {
      throw const FormatException('gui_view_invalid');
    }
    final shortcutActions = <PluginAction>[];
    if (view.containsKey('shortcutActions')) {
      final references = view['shortcutActions'];
      if (references is! List || references.isEmpty || references.length > 4) {
        throw const FormatException('gui_view_invalid');
      }
      final declared = <String>{};
      for (final id in references) {
        if (id is! String ||
            id == notification ||
            !ids.contains(id) ||
            !declared.add(id)) {
          throw const FormatException('gui_view_invalid');
        }
        shortcutActions.add(parsed.firstWhere((action) => action.id == id));
      }
    }
    return PluginView(
      revision,
      text,
      List.unmodifiable(parsed),
      input: input,
      attachments: attachments,
      media: media,
      items: listItems,
      navigation: navigation,
      conversation: conversation,
      page: page,
      dialog: dialog,
      syncAction: sync,
      notificationAction: notification,
      shortcutActions: List.unmodifiable(shortcutActions),
      trayLabel: trayLabel,
      statusItems: List.unmodifiable(items),
      badge: badge,
      settings: List.unmodifiable(settings),
      localizations: !view.containsKey('localizations')
          ? const {}
          : parsePresentationLanguages(view['localizations'], (raw) {
              if (raw is! Map<String, dynamic> ||
                  !exactFields(raw, {
                    for (final field in [
                      'text',
                      'trayLabel',
                      'navigationLabel',
                      'navigationEmptyText',
                      'labels',
                    ])
                      if (raw.containsKey(field)) field,
                  })) {
                throw const FormatException('gui_language_invalid');
              }
              String? label(String key) =>
                  raw.containsKey(key) ? _label(raw[key]) : null;
              return (
                text: raw['text'] == '' ? '' : label('text'),
                trayLabel: label('trayLabel'),
                navigationLabel: label('navigationLabel'),
                navigationEmptyText: label('navigationEmptyText'),
                labels: raw.containsKey('labels')
                    ? _parseLabelOverrides(raw['labels'])
                    : const <String, String>{},
              );
            }),
    );
  }
}

String _label(Object? value) => displayTitle(boundedText(value, 128));

Map<String, String> _parseLabelOverrides(Object? raw) {
  if (raw is! Map<String, dynamic>) {
    throw const FormatException('gui_language_invalid');
  }
  final labels = <String, String>{};
  for (final entry in raw.entries) {
    if (!_isLabelKey(entry.key)) {
      throw const FormatException('gui_language_invalid');
    }
    labels[entry.key] = _label(entry.value);
  }
  return Map.unmodifiable(labels);
}

bool _isLabelKey(String key) {
  switch (key) {
    case 'input' ||
        'attachments.label' ||
        'dialog.title' ||
        'dialog.submit' ||
        'dialog.filter' ||
        'dialog.selection' ||
        'page.title' ||
        'page.detail' ||
        'page.notice' ||
        'page.composer-status':
      return true;
  }
  return switch (key.split('.')) {
    [
      'action' || 'indicator' || 'setting' || 'status' || 'entry' || 'item',
      final id,
    ] ||
    ['entry', final id, 'detail'] ||
    [
      'item',
      final id,
      'sender' || 'quote-author',
    ] => _viewIdentifier.firstMatch(id)?.end == id.length,
    _ => false,
  };
}

final class PluginDialog {
  const PluginDialog(
    this.title,
    this.closeAction,
    this.submitLabel,
    this.blocked,
    this.picker,
    this.tabs, {
    this.menu = false,
  });
  final String title;
  final String closeAction;
  final String? submitLabel;
  final bool blocked;
  final ({
    String filterLabel,
    String selectionLabel,
    Map<String, PluginPageEntry> selected,
  })?
  picker;
  final ({List<String> actions, String selected})? tabs;
  final bool menu;

  factory PluginDialog.parse(
    Object? raw,
    Set<String> actions,
    PluginTextInput? input,
    PluginWorkspaceNavigation? navigation,
    bool conversation,
  ) {
    if (raw is! Map<String, dynamic> ||
        !exactFields(raw, {
          'title',
          'closeAction',
          if (input != null) 'submitLabel',
          if (input != null) 'blocked',
          if (raw.containsKey('picker')) 'picker',
          if (raw.containsKey('tabs')) 'tabs',
          if (raw.containsKey('menu')) 'menu',
        }) ||
        (raw.containsKey('menu') &&
            (raw['menu'] != true ||
                input != null ||
                navigation != null ||
                raw.containsKey('tabs'))) ||
        conversation ||
        !actions.contains(raw['closeAction'])) {
      throw const FormatException('gui_dialog_invalid');
    }
    final title = _label(raw['title']);
    final close = raw['closeAction'] as String;
    if (input == null) {
      if (raw.containsKey('picker')) {
        throw const FormatException('gui_dialog_invalid');
      }
      final tabs = raw['tabs'];
      if (!raw.containsKey('tabs')) {
        return PluginDialog(
          title,
          close,
          null,
          false,
          null,
          null,
          menu: raw['menu'] == true,
        );
      }
      if (tabs is! Map<String, dynamic> ||
          !exactFields(tabs, {'actions', 'selected'}) ||
          tabs['actions'] is! List) {
        throw const FormatException('gui_dialog_invalid');
      }
      final ids = (tabs['actions'] as List).map(_viewId).toList();
      final selected = _viewId(tabs['selected']);
      if (ids.length < 2 ||
          ids.length > 4 ||
          ids.toSet().length != ids.length ||
          !ids.contains(selected) ||
          ids.any((id) => id == close || !actions.contains(id))) {
        throw const FormatException('gui_dialog_invalid');
      }
      return PluginDialog(title, close, null, false, null, (
        actions: List.unmodifiable(ids),
        selected: selected,
      ));
    }
    if (navigation == null ||
        raw['blocked'] is! bool ||
        raw.containsKey('tabs')) {
      throw const FormatException('gui_dialog_invalid');
    }
    final picker = raw['picker'];
    if (raw.containsKey('picker')) {
      if (picker is! Map<String, dynamic> ||
          !exactFields(picker, {'filterLabel', 'selectionLabel', 'selected'}) ||
          navigation.selected != null ||
          picker['selected'] is! List) {
        throw const FormatException('gui_dialog_invalid');
      }
      final candidates = {
        for (final entry in navigation.items) entry.id: entry,
      };
      final selected = <String, PluginPageEntry>{};
      for (final id in picker['selected'] as List) {
        final entry = candidates.remove(id);
        if (entry == null) throw const FormatException('gui_dialog_invalid');
        selected[entry.id] = entry;
      }
      return PluginDialog(
        title,
        close,
        _label(raw['submitLabel']),
        raw['blocked'] as bool,
        (
          filterLabel: _label(picker['filterLabel']),
          selectionLabel: _label(picker['selectionLabel']),
          selected: Map.unmodifiable(selected),
        ),
        null,
      );
    }
    if (navigation.items.length > 8) {
      throw const FormatException('gui_dialog_invalid');
    }
    return PluginDialog(
      title,
      close,
      _label(raw['submitLabel']),
      raw['blocked'] as bool,
      null,
      null,
    );
  }
}

typedef PluginPageEntry = ({
  String id,
  String label,
  String? detail,
  DateTime? lastMessageAt,
  int? unreadCount,
  ({PluginActionIcon icon, String label})? indicator,
  bool group,
});

typedef PluginNavigationEntryAction = ({
  String id,
  String label,
  Set<String> items,
  bool destructive,
});

final class PluginWorkspaceNavigation {
  PluginWorkspaceNavigation(
    this.id,
    this.label,
    this.emptyText,
    this.selected,
    List<PluginPageEntry> items, {
    this.toolbarDeclared = false,
    this.toolbarActions = const [],
    this.headerActions = const [],
    this.entryActions = const [],
    this.accountIds = const {},
    bool recentFirst = false,
    this.pinned = const {},
  }) : items = List.unmodifiable(
         recentFirst && items.length > 1 ? _sortItems(items, pinned) : items,
       );
  final String id;
  final String label;
  final String emptyText;
  final String? selected;
  final List<PluginPageEntry> items;
  final List<String> toolbarActions;
  final List<String> headerActions;
  final bool toolbarDeclared;
  final List<PluginNavigationEntryAction> entryActions;
  final Map<String, String> accountIds;
  final Set<String> pinned;

  static Iterable<PluginPageEntry> _sortItems(
    List<PluginPageEntry> items,
    Set<String> pinned,
  ) {
    final ordered = items.indexed.toList();
    int pinRank(String id) => pinned.contains(id) ? 0 : 1;
    int timeRank(PluginPageEntry item) =>
        item.lastMessageAt?.millisecondsSinceEpoch ?? 0;
    ordered.sort((first, second) {
      final pin = pinRank(first.$2.id).compareTo(pinRank(second.$2.id));
      if (pin != 0) return pin;
      final recent = timeRank(second.$2).compareTo(timeRank(first.$2));
      return recent == 0 ? first.$1.compareTo(second.$1) : recent;
    });
    return ordered.map((entry) => entry.$2);
  }

  factory PluginWorkspaceNavigation.parse(
    Object? raw,
    Set<String> actions,
    String? input, {
    required bool conversation,
    required bool dialogList,
  }) {
    if (raw is! Map<String, dynamic> ||
        !exactFields(raw, {
          'id',
          'label',
          'emptyText',
          'selected',
          'items',
          if (raw.containsKey('toolbarActions')) 'toolbarActions',
          if (raw.containsKey('headerActions')) 'headerActions',
          if (raw.containsKey('entryActions')) 'entryActions',
          if (raw.containsKey('recentFirst')) 'recentFirst',
          if (raw.containsKey('pinned')) 'pinned',
        })) {
      throw const FormatException('gui_navigation_invalid');
    }
    final id = _viewId(raw['id']);
    final toolbarActions = <String>[];
    if (raw.containsKey('toolbarActions')) {
      final references = raw['toolbarActions'];
      if (!conversation ||
          references is! List ||
          references.length > actions.length) {
        throw const FormatException('gui_navigation_invalid');
      }
      for (final reference in references) {
        final id = _viewId(reference);
        if (!actions.contains(id) || toolbarActions.contains(id)) {
          throw const FormatException('gui_navigation_invalid');
        }
        toolbarActions.add(id);
      }
    }
    final headerActions = <String>[];
    if (raw.containsKey('headerActions')) {
      final references = raw['headerActions'];
      if (!conversation ||
          references is! List ||
          references.isEmpty ||
          references.length > 3) {
        throw const FormatException('gui_navigation_invalid');
      }
      for (final reference in references) {
        final id = _viewId(reference);
        if (!actions.contains(id) ||
            toolbarActions.contains(id) ||
            headerActions.contains(id)) {
          throw const FormatException('gui_navigation_invalid');
        }
        headerActions.add(id);
      }
    }
    final entries = raw['items'];
    if (id == input ||
        actions.contains(id) ||
        entries is! List ||
        entries.length > 32) {
      throw const FormatException('gui_navigation_invalid');
    }
    final ids = <String>{};
    final accountIds = <String, String>{};
    final items = <PluginPageEntry>[];
    for (final entry in entries) {
      if (entry is! Map<String, dynamic> ||
          !exactFields(entry, {
            'id',
            'label',
            if (entry.containsKey('detail')) 'detail',
            if (entry.containsKey('accountId')) 'accountId',
            if (conversation && entry.containsKey('lastMessageAt'))
              'lastMessageAt',
            if (conversation && entry.containsKey('unreadCount')) 'unreadCount',
            if (conversation && entry.containsKey('indicator')) 'indicator',
            if ((conversation || dialogList) && entry['group'] == true) 'group',
          })) {
        throw const FormatException('gui_navigation_invalid');
      }
      final itemId = _viewId(entry['id']);
      if (entry.containsKey('accountId')) {
        final account = entry['accountId'];
        if (account is! String ||
            entry['group'] == true ||
            !RegExp(r'^user:(?!0{32}$)[a-f0-9]{32}$').hasMatch(account)) {
          throw const FormatException('gui_navigation_invalid');
        }
        accountIds[itemId] = account;
      }
      final detail = entry.containsKey('detail')
          ? pluginInputLine(entry['detail'], 128)
          : null;
      if (!ids.add(itemId) || detail?.trim().isEmpty == true) {
        throw const FormatException('gui_navigation_invalid');
      }
      items.add((
        id: itemId,
        label: displayTitle(boundedText(entry['label'], 128)),
        detail: detail,
        lastMessageAt: entry.containsKey('lastMessageAt')
            ? DateTime.fromMillisecondsSinceEpoch(
                _boundedInteger(
                  entry['lastMessageAt'],
                  'gui_navigation_invalid',
                  min: 1,
                  max: 8640000000000000,
                ),
                isUtc: true,
              )
            : null,
        unreadCount: entry.containsKey('unreadCount')
            ? _parseCount(entry['unreadCount'], 'gui_navigation_invalid')
            : null,
        indicator: switch (entry['indicator']) {
          null when !entry.containsKey('indicator') => null,
          {'icon': final String icon, 'label': final String label}
              when (entry['indicator'] as Map).length == 2 &&
                  PluginActionIcon.byName.containsKey(icon) =>
            (icon: PluginActionIcon.byName[icon]!, label: _label(label)),
          _ => throw const FormatException('gui_navigation_invalid'),
        },
        group: entry['group'] == true,
      ));
    }
    final selected = raw['selected'] == null ? null : _viewId(raw['selected']);
    if (selected != null && !ids.contains(selected)) {
      throw const FormatException('gui_navigation_invalid');
    }
    Set<String> validTargets(Object? targets) {
      if (targets is! List || targets.isEmpty || targets.length > ids.length) {
        throw const FormatException('gui_navigation_invalid');
      }
      final allowed = <String>{};
      for (final target in targets) {
        final itemId = _viewId(target);
        if (!ids.contains(itemId) || !allowed.add(itemId)) {
          throw const FormatException('gui_navigation_invalid');
        }
      }
      return Set.unmodifiable(allowed);
    }

    final recentFirst = raw.containsKey('recentFirst');
    if (recentFirst && (!conversation || raw['recentFirst'] != true)) {
      throw const FormatException('gui_navigation_invalid');
    }
    final hasPinned = raw.containsKey('pinned');
    if (hasPinned && !recentFirst) {
      throw const FormatException('gui_navigation_invalid');
    }
    final pinned = hasPinned ? validTargets(raw['pinned']) : const <String>{};
    final entryActions = <PluginNavigationEntryAction>[];
    if (raw.containsKey('entryActions')) {
      final candidates = raw['entryActions'];
      if (!(conversation || dialogList) ||
          candidates is! List ||
          candidates.isEmpty ||
          candidates.length > (conversation ? 3 : 6)) {
        throw const FormatException('gui_navigation_invalid');
      }
      final entryActionIds = <String>{};
      for (final action in candidates) {
        if (action is! Map<String, dynamic> ||
            !exactFields(action, {
              'id',
              'label',
              'items',
              if (action.containsKey('destructive')) 'destructive',
            })) {
          throw const FormatException('gui_navigation_invalid');
        }
        final actionId = _viewId(action['id']);
        final destructive = action.containsKey('destructive');
        if (actionId == id ||
            actionId == input ||
            actions.contains(actionId) ||
            !entryActionIds.add(actionId) ||
            (destructive && action['destructive'] != true)) {
          throw const FormatException('gui_navigation_invalid');
        }
        entryActions.add((
          id: actionId,
          label: displayTitle(boundedText(action['label'], 128)),
          items: validTargets(action['items']),
          destructive: destructive,
        ));
      }
    }
    return PluginWorkspaceNavigation(
      id,
      displayTitle(boundedText(raw['label'], 128)),
      displayTitle(boundedText(raw['emptyText'], 128)),
      selected,
      items,
      toolbarDeclared: raw.containsKey("toolbarActions"),
      toolbarActions: List.unmodifiable(toolbarActions),
      headerActions: List.unmodifiable(headerActions),
      entryActions: List.unmodifiable(entryActions),
      accountIds: Map.unmodifiable(accountIds),
      recentFirst: recentFirst,
      pinned: pinned,
    );
  }
}

typedef PluginInputSuggestion = ({String label, String value});

final class PluginTextInput {
  const PluginTextInput(
    this.id,
    this.label,
    this.maxBytes, [
    this.suggestions = const [],
    this.https,
  ]);
  final String? https;
  final List<PluginInputSuggestion> suggestions;
  final String id;
  final String label;
  final int maxBytes;

  bool allowsEdit(String value) {
    if (value.length > maxBytes) return false;
    try {
      pluginInputLine(value, maxBytes);
      return true;
    } on FormatException {
      return false;
    }
  }

  bool accepts(String value) => allowsEdit(value) && value.trim().isNotEmpty;
}

enum PluginMessageSide { incoming, outgoing }

const maxQuotePreviewBytes = 96;

typedef PluginQuoteRange = ({int start, int end});

final class PluginQuoteSelection {
  const PluginQuoteSelection(this.id, {this.range});
  final String id;
  final PluginQuoteRange? range;

  Map<String, Object> toJson() => {
    'id': id,
    if (range case final range?)
      'range': {'start': range.start, 'end': range.end},
  };
}

typedef PluginQuote = ({String id, String author, String? text});

final class PluginListItem {
  const PluginListItem(
    this.id,
    this.text, {
    this.side,
    this.attachmentBytes,
    this.attachmentSha256,
    this.attachmentName,
    this.sender,
    this.senderId,
    this.time,
    this.emphasized = false,
    this.highlights = const [],
    this.canQuote = false,
    this.menuAction,
    this.quoteAction,
    this.quote,
  });
  final String id;
  final String? text;
  final PluginMessageSide? side;
  final int? attachmentBytes;
  final String? attachmentSha256;
  final String? attachmentName;
  final String? sender;
  final String? senderId;
  final String? time;
  final bool canQuote;
  final PluginAction? menuAction;
  final String? quoteAction;
  final bool emphasized;
  final List<PluginQuoteRange> highlights;
  final PluginQuote? quote;
}

PluginTextInput _parseInput(Object? raw, Set<String> actionIds) {
  if (raw is! Map<String, dynamic> ||
      !exactFields(raw, {
        'id',
        'label',
        'maxBytes',
        if (raw.containsKey('suggestions')) 'suggestions',
        if (raw.containsKey('https')) 'https',
      })) {
    throw const FormatException('gui_input_invalid');
  }
  final id = _viewId(raw['id']);
  final https = raw.containsKey('https')
      ? boundedText(raw['https'], _maxHttpsArgumentBytes)
      : null;
  if (https != null && https.trim().isEmpty) {
    throw const FormatException('gui_input_invalid');
  }
  final limit = raw['maxBytes'];
  if (actionIds.contains(id) ||
      limit is! num ||
      !limit.isFinite ||
      limit < 1 ||
      limit > 2048 ||
      limit != limit.roundToDouble()) {
    throw const FormatException('gui_input_invalid');
  }
  final options = raw.containsKey('suggestions')
      ? raw['suggestions']
      : const [];
  if (options is! List || options.length > 16) {
    throw const FormatException('gui_input_invalid');
  }
  final suggestions = <PluginInputSuggestion>[];
  final seen = <String>{};
  for (final option in options) {
    if (option is! Map || option.length != 2) {
      throw const FormatException('gui_input_invalid');
    }
    final value = displayTitle(boundedText(option['value'], 64));
    final label = displayTitle(boundedText(option['label'], 128));
    if (!seen.add(value)) throw const FormatException('gui_input_invalid');
    suggestions.add((label: label, value: value));
  }
  return PluginTextInput(
    id,
    displayTitle(boundedText(raw['label'], 128)),
    limit.toInt(),
    List.unmodifiable(suggestions),
    https,
  );
}

List<PluginListItem> _parseItems(
  Object? raw,
  bool conversation, {
  required bool hasInput,
  required bool hasAttachments,
}) {
  if (raw is! List || raw.length > 12) {
    throw const FormatException('gui_items_invalid');
  }
  final ids = <String>{};
  final items = <PluginListItem>[];
  for (final item in raw) {
    if (item is! Map<String, dynamic> ||
        !exactFields(item, {
          'id',
          'text',
          if (conversation) ...{
            'side',
            if (item.containsKey('sender')) 'sender',
            if (item.containsKey('attachmentBytes')) 'attachmentBytes',
            if (item.containsKey('attachmentSha256')) 'attachmentSha256',
            if (item.containsKey('attachmentName')) 'attachmentName',
            if (item.containsKey('senderId')) 'senderId',
            if (item.containsKey('time')) 'time',
            if (item.containsKey('emphasized')) 'emphasized',
            if (item.containsKey('highlights')) 'highlights',
            if (item.containsKey('canQuote')) 'canQuote',
            if (item.containsKey('menuAction')) 'menuAction',
            if (item.containsKey('quoteAction')) 'quoteAction',
            if (item.containsKey('quote')) 'quote',
          },
        })) {
      throw const FormatException('gui_items_invalid');
    }
    final id = _viewId(item['id']);
    final rawText = item['text'];
    final text = conversation && rawText == null
        ? null
        : pluginInputLine(rawText, conversation ? 1024 : 512);
    if (!ids.add(id) || text?.trim().isEmpty == true) {
      throw const FormatException('gui_items_invalid');
    }
    final side = conversation
        ? switch (item['side']) {
            'incoming' => PluginMessageSide.incoming,
            'outgoing' => PluginMessageSide.outgoing,
            _ => throw const FormatException('gui_items_invalid'),
          }
        : null;
    String? label(String key) => item.containsKey(key)
        ? displayTitle(boundedText(item[key], 128))
        : null;
    PluginAction? menuAction;
    if (item.containsKey('menuAction')) {
      final action = item['menuAction'];
      if (text == null ||
          action is! Map<String, dynamic> ||
          !exactFields(action, {'id', 'label'})) {
        throw const FormatException('gui_items_invalid');
      }
      menuAction = PluginAction(
        _viewId(action['id']),
        displayTitle(boundedText(action['label'], 128)),
      );
    }
    final sender = label('sender');
    final senderId = item.containsKey('senderId')
        ? displayTitle(boundedText(item['senderId'], 64))
        : null;
    if (senderId != null && sender == null) {
      throw const FormatException('gui_items_invalid');
    }
    final canQuote = item.containsKey('canQuote');
    final attachmentBytes = item['attachmentBytes'];
    final attachmentSha256 = item['attachmentSha256'];
    final attachmentName = item.containsKey('attachmentName')
        ? checkedAttachmentName(item['attachmentName'])
        : null;
    if (attachmentName != null && attachmentBytes == null) {
      throw const FormatException('gui_items_invalid');
    }
    if (item.containsKey('attachmentBytes') !=
        item.containsKey('attachmentSha256')) {
      throw const FormatException('gui_items_invalid');
    }
    if (item.containsKey('attachmentBytes') &&
        (!validAttachmentLength(attachmentBytes) ||
            attachmentSha256 is! String ||
            !isSha256Hex(attachmentSha256) ||
            !hasAttachments ||
            text == null)) {
      throw const FormatException('gui_items_invalid');
    }
    final hasQuote = item.containsKey('quote');
    if ((item.containsKey('emphasized') &&
            (item['emphasized'] != true || text == null)) ||
        (canQuote && (item['canQuote'] != true || !hasInput || text == null)) ||
        (hasQuote && text == null)) {
      throw const FormatException('gui_quote_invalid');
    }
    items.add(
      PluginListItem(
        id,
        text,
        side: side,
        attachmentBytes: attachmentBytes as int?,
        attachmentSha256: attachmentSha256 as String?,
        attachmentName: attachmentName,
        sender: sender,
        senderId: senderId,
        time: label('time'),
        canQuote: canQuote,
        menuAction: menuAction,
        quoteAction: item.containsKey('quoteAction')
            ? _viewId(item['quoteAction'])
            : null,
        emphasized: item["emphasized"] == true,
        highlights: item.containsKey('highlights')
            ? _parseHighlights(item['highlights'], text)
            : const [],
        quote: hasQuote ? _parseQuote(item['quote'], id) : null,
      ),
    );
  }
  for (final item in items) {
    final quote = item.quote;
    if (quote != null &&
        quote.text != null &&
        items.any((target) => target.id == quote.id && target.text == null)) {
      throw const FormatException('gui_quote_invalid');
    }
  }
  return List.unmodifiable(items);
}

List<PluginQuoteRange> _parseHighlights(Object? raw, String? text) {
  const error = FormatException('gui_items_invalid');
  if (text == null || raw is! List || raw.isEmpty || raw.length > 16) {
    throw error;
  }
  final length = text.runes.length;
  var previous = 0;
  final ranges = <PluginQuoteRange>[];
  for (final range in raw) {
    if (range case {'start': final int start, 'end': final int end}
        when range.length == 2 &&
            previous <= start &&
            start < end &&
            end <= length) {
      ranges.add((start: start, end: end));
      previous = end;
    } else {
      throw error;
    }
  }
  return List.unmodifiable(ranges);
}

PluginQuote _parseQuote(Object? raw, String itemId) {
  if (raw is! Map<String, dynamic> ||
      !exactFields(raw, {
        'id',
        'author',
        if (raw.containsKey('text')) 'text',
      })) {
    throw const FormatException('gui_quote_invalid');
  }
  final id = _viewId(raw['id']);
  final text = raw.containsKey('text')
      ? pluginInputLine(raw['text'], maxQuotePreviewBytes)
      : null;
  if (id == itemId || text?.trim().isEmpty == true) {
    throw const FormatException('gui_quote_invalid');
  }
  return (
    id: id,
    author: displayTitle(boundedText(raw['author'], 128)),
    text: text,
  );
}

String pluginInputLine(Object? value, int limit) {
  final text = boundedText(value, limit);
  if (text.contains('\u2028') || text.contains('\u2029')) {
    throw const FormatException('gui_text_invalid');
  }
  return text;
}

enum PluginStatusIcon { people, inbox, sync, upload, download }

final class PluginStatusItem {
  const PluginStatusItem(
    this.id,
    this.label, {
    this.action,
    this.icon,
    this.count,
  });
  final String id;
  final String label;
  final String? action;
  final PluginStatusIcon? icon;
  final int? count;
  bool get visible => count != 0;
}

int _parseCount(Object? value, String error) =>
    _boundedInteger(value, error, min: 0, max: 999999);

int _boundedInteger(
  Object? value,
  String error, {
  required int min,
  required int max,
}) {
  if (value is! num ||
      !value.isFinite ||
      value < min ||
      value > max ||
      value != value.roundToDouble()) {
    throw FormatException(error);
  }
  return value.toInt();
}

final class PluginSetting {
  const PluginSetting(this.id, this.label, this.enabled);
  final String id;
  final String label;
  final bool enabled;
}

final _viewIdentifier = RegExp(r'^[a-z][a-z0-9-]{0,31}$');
String _viewId(Object? value) {
  final id = boundedText(value, 32);
  if (!_viewIdentifier.hasMatch(id)) {
    throw const FormatException('gui_view_invalid');
  }
  return id;
}

class PluginPage {
  const PluginPage(
    this.compose,
    this.title, {
    this.detail,
    this.notice,
    this.headerAction,
    this.backAction,
    this.composerAction,
    this.menu = false,
    this.selectedAction,
    this.composerStatus,
  });
  final bool compose, menu;
  final String title;
  final String? detail,
      notice,
      headerAction,
      backAction,
      composerAction,
      selectedAction;
  final ({String label, int? progress})? composerStatus;

  static PluginPage parse(Map<String, dynamic> view, Set<String> actions) {
    final raw = view['page'];
    if (raw is! Map<String, dynamic> ||
        ['layout', 'dialog', 'navigation', 'settings'].any(view.containsKey) ||
        !exactFields(raw, {
          'type',
          'title',
          for (final k in [
            'detail',
            'notice',
            'headerAction',
            'backAction',
            'composerAction',
            'selectedAction',
            'composerStatus',
          ])
            if (raw.containsKey(k)) k,
        }) ||
        !['compose', 'form', 'menu'].contains(raw['type'])) {
      throw const FormatException('gui_view_invalid');
    }
    String? text(String k) =>
        raw.containsKey(k) ? displayTitle(boundedText(raw[k], 128)) : null;
    String? action(String k) {
      if (!raw.containsKey(k)) return null;
      final id = _viewId(raw[k]);
      if (!actions.contains(id)) {
        throw const FormatException('gui_view_invalid');
      }
      return id;
    }

    final compose = raw['type'] == 'compose';
    final menu = raw['type'] == 'menu';
    final back = action('backAction');
    final header = action('headerAction');
    final composer = action('composerAction');
    final selected = action('selectedAction');
    final hasInput = view.containsKey('input');
    if ((back != null && back == header) ||
        (menu && (back == null || hasInput)) ||
        (selected != null &&
            (!menu || selected == back || selected == header)) ||
        (composer != null &&
            (!compose ||
                !hasInput ||
                composer == back ||
                composer == header))) {
      throw const FormatException('gui_view_invalid');
    }
    ({String label, int? progress})? status;
    if (raw.containsKey('composerStatus')) {
      final value = raw['composerStatus'];
      if (composer == null ||
          value is! Map<String, dynamic> ||
          !exactFields(value, {
            'label',
            if (value.containsKey('progress')) 'progress',
          })) {
        throw const FormatException('gui_view_invalid');
      }
      final progress = value['progress'];
      if (value.containsKey('progress') &&
          (progress is! int || progress < 0 || progress > 10000)) {
        throw const FormatException('gui_view_invalid');
      }
      status = (
        label: displayTitle(boundedText(value['label'], 128)),
        progress: progress as int?,
      );
    }
    return PluginPage(
      compose,
      text('title')!,
      detail: text('detail'),
      notice: text('notice'),
      backAction: back,
      headerAction: header,
      composerAction: composer,
      menu: menu,
      selectedAction: selected,
      composerStatus: status,
    );
  }
}

enum PluginActionIcon {
  add,
  personAdd,
  groupAdd,
  inbox,
  refresh,
  more,
  search,
  history,
  latest,
  bell,
  bellOff,
  terminal,
  tune,
  key,
  globe;

  static final byName = values.asNameMap();
}

final class PluginAction {
  const PluginAction(
    this.id,
    this.label, {
    this.device,
    this.https,
    this.icon,
    this.destructive = false,
  });
  final PluginActionIcon? icon;
  final String? device;
  final String? https;
  final String id;
  final String label;
  final bool destructive;
}
