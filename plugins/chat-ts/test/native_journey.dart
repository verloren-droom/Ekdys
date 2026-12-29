// Exercises the installed chat package using the native client's test driver.
import 'dart:convert';
import 'dart:io';

import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/bridge/plugin_view.dart';
import 'package:ekdys_client/navigation/navigation_badge.dart';
import 'package:ekdys_client/plugin_package.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/client_notice.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

Future<bool> runChatJourney(
  String resources, {
  required bool windowsOnly,
  required ClientBridge bridge,
  required int? originalRuntime,
  required ValueNotifier<Size?> previewSize,
  required Future<void> Function() frames,
  required Future<void> Function(BridgeStatus) waitFor,
  required Element? Function(Object) control,
  required Future<BuildContext> Function(String) reveal,
  required Future<void> Function(String) tap,
  required Future<void> Function(String) dragShortcut,
  required Future<void> Function(String, Offset) resizeEdge,
  required Future<void> Function(String, {double pixelRatio}) snapshot,
  required Future<void> Function(String) install,
}) async {
  Future<void> selectPage(String key) => tap('navigation-$key');

  Future<PluginView> verifyWindows(String id, String entry) async {
    final originalView = View.of(await reveal(entry)).viewId;
    Future<void> goToEnable(String plugin, int childView) async {
      final action = control('workspace-enable-$plugin');
      if (action == null || View.of(action).viewId != childView) {
        throw StateError('disabled_window_missing_enable_action');
      }
      await tap('workspace-enable-$plugin');
      final toggle = control('plugin-switch-$plugin');
      if (toggle == null ||
          View.of(toggle).viewId != originalView ||
          toggle.widget is! Switch ||
          (toggle.widget as Switch).value ||
          control('allow-session') != null) {
        throw StateError('disabled_window_enable_action_skipped_management');
      }
    }

    await tap(entry);
    if (control('workspace-disabled-$id') == null ||
        bridge.view != null ||
        bridge.pendingConsent != null) {
      throw StateError('navigation_started_disabled');
    }
    if (windowsOnly) {
      await snapshot('EKDYS_DISABLED_WORKSPACE_IMAGE');
      previewSize.value = const Size(360, 640);
      await frames();
      if (control('workspace-enable-$id') == null) {
        throw StateError('disabled_workspace_compact_enable_missing');
      }
      await snapshot('EKDYS_DISABLED_WORKSPACE_COMPACT_IMAGE');
      previewSize.value = null;
      await frames();
    }
    await dragShortcut(entry);
    final placeholder = control('workspace-disabled-$id');
    if (placeholder == null ||
        View.of(placeholder).viewId == originalView ||
        control(entry) != null ||
        bridge.pendingConsent != null ||
        bridge.view != null) {
      throw StateError('disabled_window_started_widget');
    }
    final workspaceView = View.of(placeholder).viewId;
    await goToEnable(id, workspaceView);
    const accountPermission = 'client.account.invoke';
    const backgroundPermission = 'client.background.run';
    const notificationPermission = 'client.notification.show';
    Future<void> startChatConsent() async {
      await tap('plugin-switch-$id');
      await waitFor(BridgeStatus.consent);
      bool required(String capability) => bridge.permissions
          .singleWhere((permission) => permission.capability == capability)
          .required;
      bool? checked(String capability) =>
          switch (control('permission-$capability')?.widget) {
            CheckboxListTile(:final value) => value,
            _ => null,
          };
      if (!required(accountPermission) ||
          required(backgroundPermission) ||
          required(notificationPermission) ||
          checked(accountPermission) != true ||
          checked(backgroundPermission) != false ||
          checked(notificationPermission) != false ||
          control('permission-host.echo') != null) {
        throw StateError('chat_consent_defaults_invalid');
      }
    }

    await startChatConsent();
    if (!windowsOnly) {
      await snapshot('EKDYS_CHAT_CONSENT_IMAGE');
    }
    await tap('permission-$accountPermission');
    await tap('permission-$notificationPermission');
    final confirm = control('allow-session')?.widget;
    if (confirm is! FilledButton || confirm.onPressed != null) {
      throw StateError('chat_consent_missing_required_permission_allowed');
    }
    await tap('allow-session');
    if (bridge.status != BridgeStatus.consent || bridge.view != null) {
      throw StateError('chat_consent_without_account_started_widget');
    }
    await tap('deny-session');
    await waitFor(BridgeStatus.disconnected);
    final cancelledWorkspace = control('workspace-disabled-$id');
    if (cancelledWorkspace == null ||
        View.of(cancelledWorkspace).viewId != workspaceView ||
        bridge.view != null ||
        bridge.runtime.processId != originalRuntime) {
      throw StateError('chat_cancelled_consent_changed_workspace');
    }
    await startChatConsent();
    await tap('allow-session');
    await waitFor(BridgeStatus.active);
    final chatView = bridge.view!;
    final generation = bridge.widgetGeneration;
    final detachedPanel = control('plugin-empty-panel');
    if (detachedPanel == null ||
        View.of(detachedPanel).viewId != workspaceView ||
        control('plugin-account-setup') == null ||
        bridge.pluginConnected ||
        chatView.input != null) {
      throw StateError('workspace_window_not_detached');
    }
    if (control('dock-plugin-window') != null) {
      throw StateError('workspace_window_has_redundant_return_button');
    }
    final childView = View.of(detachedPanel).viewId;
    if (control('toggle-plugin-status') != null) {
      throw StateError('empty_workspace_status_bar');
    }

    // A synthetic status snapshot exercises the real secondary Flutter view.
    bridge.view = PluginView(
      chatView.revision,
      chatView.text,
      chatView.actions,
      navigation: chatView.navigation,
      statusItems: const [PluginStatusItem('probe', 'Ready')],
    );
    bridge.notifyListeners();
    await frames();
    final status = control('plugin-status-probe');
    if (status == null ||
        View.of(status).viewId != childView ||
        control('status-server') == null ||
        View.of(control('status-server')!).viewId == childView ||
        control('status-bandwidth') == null ||
        View.of(control('status-bandwidth')!).viewId == childView) {
      throw StateError('workspace_window_status_scope');
    }
    await tap('toggle-plugin-status');
    if (control('plugin-status-probe') != null) {
      throw StateError('workspace_window_status_collapse');
    }
    bridge.view = chatView;
    bridge.notifyListeners();
    await frames();
    const secondId = 'dev.example.detached';
    final fixture = Directory('$resources/synthetic-plugin');
    final manifest = jsonDecode(
      await File('${fixture.path}/plugin.json').readAsString(),
    ) as Map<String, dynamic>;
    manifest.addAll({
      'name': secondId,
      'target': 'client',
      'permissions': [],
      'contributions': [
        {
          'type': 'ui.navigation',
          'label': 'Second workspace',
          'labels': {'zh': '测试工作区'},
        },
      ],
    });
    final selection = await bridge.library.selectPackage(
      PluginFiles(
        utf8.encode(jsonEncode(manifest)),
        await File('${fixture.path}/plugin.js').readAsBytes(),
      ),
    );
    await bridge.library.installSelection(selection, null);
    await frames();
    await dragShortcut('navigation-$secondId');
    final secondPlaceholder = control('workspace-disabled-$secondId');
    if (secondPlaceholder == null ||
        View.of(secondPlaceholder).viewId == childView ||
        control('allow-session') != null ||
        control('action-increment') != null) {
      throw StateError('second_disabled_window_invalid');
    }
    await goToEnable(secondId, View.of(secondPlaceholder).viewId);
    if (windowsOnly) {
      await snapshot('EKDYS_DISABLED_TARGET_IMAGE');
    }
    await tap('plugin-switch-$secondId');
    final second = control('action-increment');
    if (second == null ||
        View.of(second).viewId == childView ||
        View.of(second).viewId == originalView ||
        control(entry) != null ||
        control('navigation-$secondId') != null ||
        control('allow-session') != null) {
      throw StateError('independent_window_missing');
    }
    final secondView = View.of(second).viewId;
    await tap('action-increment');
    if (bridge.view != chatView ||
        bridge.runtime.processId != originalRuntime) {
      throw StateError('cross_window_action');
    }
    await selectPage('plugins');
    await tap('plugin-switch-$secondId');
    final stopped = control('workspace-disabled-$secondId');
    if (stopped == null ||
        View.of(stopped).viewId != secondView ||
        control('action-increment') != null ||
        bridge.view != chatView) {
      throw StateError('stopped_window_kept_running');
    }
    await tap('plugin-switch-$secondId');
    if (View.of(await reveal('action-increment')).viewId != secondView) {
      throw StateError('enabled_window_moved');
    }
    await const MethodChannel('app.ekdys/workspace-window')
        .invokeMethod<void>('close', childView);
    await frames();
    final restoredPanel = control('plugin-empty-panel');
    if (restoredPanel == null ||
        View.of(restoredPanel).viewId != originalView ||
        bridge.widgetGeneration != generation ||
        !identical(bridge.view, chatView)) {
      throw StateError('workspace_window_not_restored');
    }
    if (control(entry) == null ||
        View.of(await reveal('action-increment')).viewId != secondView ||
        control('navigation-$secondId') != null) {
      throw StateError('sibling_window_closed');
    }
    await const MethodChannel('app.ekdys/workspace-window')
        .invokeMethod<void>('close', secondView);
    await frames();
    if (control('navigation-$secondId') == null || control(entry) == null) {
      throw StateError('window_entry_not_returned');
    }
    await tap(entry);
    await frames();
    final secondPackage = bridge.library.items.singleWhere(
      (item) => item.name == secondId,
    );
    await selectPage('plugins');
    await tap('plugin-switch-$secondId');
    await bridge.library.uninstall(secondPackage);
    await tap(entry);
    await frames();
    return chatView;
  }

  final chat = '$resources/chat-journey-package';
  if (!await Directory(chat).exists()) {
    if (windowsOnly) throw StateError('missing_chat_journey_package');
    return false;
  }

  await install(chat);
  final id = bridge.library.items.single.name;
  final entry = 'navigation-$id';
  if (id != 'dev.ekdys.chat-ts' ||
      bridge.library.logo(bridge.library.items.single) == null ||
      bridge.view != null ||
      bridge.library.items.single.localizedLabel('en') != 'Chat' ||
      bridge.library.items.single.localizedLabel('zh') != '聊天') {
    throw StateError('chat_navigation_registration_missing');
  }
  if (windowsOnly) {
    await verifyWindows(id, entry);
    return true;
  }
  final about = await bridge.library.about(bridge.library.items.single);
  if (about.author != 'benfach' ||
      about.description?.contains('group conversations') != true) {
    throw StateError('chat_about_manifest_missing');
  }
  await tap('plugin-menu-$id');
  await tap('about-$id');
  if (control('plugin-repository-link') == null) {
    throw StateError('chat_repository_link_missing');
  }
  await snapshot('EKDYS_PLUGIN_ABOUT_IMAGE');
  await tap('plugin-about-close');
  final chatView = await verifyWindows(id, entry);
  if (!chatView.conversation ||
      chatView.localizedTrayLabel('en') != 'Chat' ||
      chatView.localizedTrayLabel('zh') != '聊天' ||
      chatView.localizations['zh']?.navigationLabel != '会话' ||
      chatView.localizations['zh']?.navigationEmptyText != '暂未载入会话') {
    throw StateError('chat_language_pack_missing');
  }
  if (bridge.view?.input != null ||
      control('plugin-input') != null ||
      control('revoke-$id') != null ||
      control('plugin-pages') == null ||
      control('plugin-empty-panel') == null ||
      control('plugin-account-setup') == null ||
      control(entry) == null ||
      bridge.runtime.processId != originalRuntime) {
    throw StateError('chat_workspace_without_transport_invalid');
  }
  await snapshot('EKDYS_CHAT_IMAGE');
  previewSize.value = const Size(390, 600);
  await frames();
  if (control('plugin-pages') == null ||
      control('plugin-empty-panel') == null ||
      control('plugin-account-setup') == null) {
    throw StateError('chat_phone_layout_invalid');
  }
  await snapshot('EKDYS_CHAT_PHONE_IMAGE');
  previewSize.value = null;
  await frames();
  await selectPage('settings');
  await tap('language-select');
  await tap('language-zh');
  await tap('theme-light');
  await tap('settings-screen-privacy');
  if (control('status-screen-privacy') == null) {
    throw StateError('screen_privacy_status_missing');
  }
  await tap(entry);
  if (bridge.view!.actions.isNotEmpty ||
      (control('plugin-toolbar-menu')?.widget as IconButton?)?.onPressed !=
          null) {
    throw StateError('signed_out_toolbar_enabled');
  }
  final returnedChatView = bridge.view!;
  previewSize.value = null;
  await frames();
  final today = DateTime.now();
  int messageTime(int hour, int minute) => DateTime(
    today.year,
    today.month,
    today.day,
    hour,
    minute,
  ).millisecondsSinceEpoch;
  bridge.view = PluginView.parse({
    'revision': returnedChatView.revision,
    'view': {
      'layout': 'conversation',
      'text': '',
      'badge': {'count': 11},
      'actions': [
        {'id': 'create-group', 'label': '创建群聊', 'icon': 'groupAdd'},
        {'id': 'add-contacts', 'label': '加好友/群', 'icon': 'personAdd'},
        {'id': 'requests', 'label': '好友申请', 'icon': 'inbox'},
        {'id': 'conversation-options', 'label': '聊天设置'},
      ],
      'statusItems': [
        {'id': 'requests', 'label': '待处理好友申请', 'icon': 'inbox', 'count': 3},
      ],
      'navigation': {
        'id': 'conversation',
        'label': '会话',
        'emptyText': '暂无会话',
        'selected': 'book-club',
        'toolbarActions': ['create-group', 'add-contacts', 'requests'],
        'headerActions': ['conversation-options'],
        'recentFirst': true,
        'pinned': ['lin'],
        'items': [
          {
            'id': 'book-club',
            'label': '周末读书会',
            'group': true,
            'detail': '好，到时见！',
            'lastMessageAt': messageTime(14, 12),
            'indicator': {'icon': 'bellOff', 'label': '消息免打扰'},
          },
          {
            'id': 'lin',
            'label': '林浅',
            'detail': '有空发我那篇文章',
            'lastMessageAt': messageTime(13, 48),
            'unreadCount': 2,
          },
          {
            'id': 'photo',
            'label': '城市漫步',
            'group': true,
            'detail': '周日早上光线应该不错',
            'lastMessageAt': messageTime(12, 16),
            'unreadCount': 5,
          },
          {
            'id': 'xu',
            'label': '许然',
            'detail': '收到，我看一下',
            'lastMessageAt': messageTime(11, 53),
          },
          {
            'id': 'studio',
            'label': '工作室',
            'detail': '设计稿已发到群里',
            'lastMessageAt': messageTime(10, 24),
            'unreadCount': 1,
          },
          {
            'id': 'music',
            'label': '音乐交换站',
            'detail': '今天分享一首老歌',
            'lastMessageAt': messageTime(9, 5),
          },
        ],
      },
      'items': [
        {
          'id': 'a',
          'text': '大家周六下午有空吗？我们在旧书店碰面。',
          'side': 'incoming',
          'sender': '林浅',
          'time': '14:06',
        },
        {'id': 'b', 'text': '我可以，两点怎么样？', 'side': 'outgoing', 'time': '14:08'},
        {'id': 'c', 'text': '我带上上次聊到的那本书。', 'side': 'outgoing'},
        {
          'id': 'd',
          'text': '两点没问题。我会提前到，帮大家留个位子。',
          'side': 'incoming',
          'sender': '许然',
          'time': '14:10',
        },
        {'id': 'e', 'text': null, 'side': 'incoming', 'sender': '许然'},
        {
          'id': 'f',
          'text': '好，到时见！',
          'side': 'outgoing',
          'time': '14:12',
          'quote': {'id': 'e', 'author': '许然'},
        },
      ],
      'attachments': {
        'send': 'send-attachment',
        'read': 'read-attachment',
        'label': '发送图片',
        'maxBytes': 4608,
        'maxCount': 4,
        'formats': ['png', 'txt', 'csv', 'json'],
      },
      'input': {
        'id': 'send',
        'label': '输入消息',
        'maxBytes': 576,
        'suggestions': [
          for (final (label, value) in [
            ('林浅', '@${'1' * 32}'),
            ('许然', '@${'2' * 32}'),
            ('周齐', '@${'3' * 32}'),
            ('陈舟', '@${'4' * 32}'),
            ('孟秋', '@${'5' * 32}'),
            ('方圆', '@${'6' * 32}'),
            ('程远', '@${'7' * 32}'),
            ('苏晴', '@${'8' * 32}'),
          ])
            {'label': label, 'value': value},
        ],
      },
    },
  });
  bridge.notifyListeners();
  await frames();
  if (control('plugin-pages') == null ||
      control('plugin-page-search') == null ||
      control('plugin-toolbar-menu') == null ||
      control('plugin-status-requests') == null ||
      control('status-screen-privacy') == null ||
      control('plugin-header-conversation-options') == null ||
      control('conversation-group-book-club') == null ||
      control('conversation-group-lin') != null ||
      control('plugin-send-attachment') == null ||
      control('plugin-submit') == null ||
      control('plugin-input') == null) {
    throw StateError('conversation_desktop_split_missing');
  }
  if ((control(entry)?.widget as NavigationEntry?)?.badge?.count != 11) {
    throw StateError('conversation_navigation_badge_missing');
  }
  double statusX(String key) {
    final box = control(key)!.findRenderObject()! as RenderBox;
    return box.localToGlobal(Offset.zero).dx;
  }

  final toggleKey = 'toggle-plugin-status';
  final privacyKey = 'status-screen-privacy';
  final toggleX = statusX(toggleKey);
  final privacyX = statusX(privacyKey);
  final requestX = statusX('plugin-status-requests');
  if (!(toggleX < requestX && requestX < privacyX)) {
    throw StateError('plugin_status_not_leading');
  }
  await tap(toggleKey);
  if (control('plugin-status-requests') != null ||
      statusX(toggleKey) != toggleX ||
      statusX(privacyKey) != privacyX) {
    throw StateError('plugin_status_collapse_shifted_controls');
  }
  await tap(toggleKey);
  await snapshot('EKDYS_CONVERSATION_DESKTOP_IMAGE', pixelRatio: 2);
  final composer = (control('plugin-input')!.widget as TextField).controller!;
  composer.value = const TextEditingValue(
    text: '周六见，@',
    selection: TextSelection.collapsed(offset: 5),
  );
  await frames();
  final filter = control('plugin-suggestion-search')?.widget as TextField?;
  if (filter == null || control('plugin-insert-suggestion') != null) {
    throw StateError('conversation_mention_picker_missing');
  }
  await snapshot('EKDYS_CONVERSATION_MENTION_IMAGE', pixelRatio: 2);
  filter.controller!.text = '许';
  await frames();
  final xuMention = '@${'2' * 32}';
  if (control('plugin-suggestion-$xuMention') == null ||
      control('plugin-suggestion-@${'1' * 32}') != null) {
    throw StateError('conversation_mention_filter_invalid');
  }
  await tap('plugin-suggestion-$xuMention');
  if (composer.text != '周六见，$xuMention ' ||
      control('plugin-suggestion-search') != null) {
    throw StateError('conversation_mention_replacement_invalid');
  }
  composer.clear();
  await frames();
  final threadView = bridge.view!;
  bridge.view = PluginView.parse({
    'revision': threadView.revision + 1,
    'view': {
      'text': '',
      'syncAction': 'sync-group-details',
      'dialog': {'title': '周末读书会', 'closeAction': 'return-to-chat'},
      'actions': [
        {'id': 'return-to-chat', 'label': '返回会话'},
        {'id': 'rename-group', 'label': '修改群名'},
        {'id': 'open-group-admission', 'label': '入群申请与邀请'},
        {'id': 'manage-group-members', 'label': '管理成员'},
        {'id': 'disband-group', 'label': '解散群聊'},
      ],
      'items': [
        {'id': 'group-id', 'text': '群 ID · 01b339582c38488493bcad61a8e65213'},
        {'id': 'owner', 'text': '群主 · 林浅'},
        {'id': 'member-1', 'text': '成员 · 许然'},
        {'id': 'member-2', 'text': '成员 · 周齐'},
      ],
    },
  });
  bridge.notifyListeners();
  await frames();
  if (control('plugin-dialog') == null ||
      control('action-sync-group-details') != null) {
    throw StateError('group_details_layout_invalid');
  }
  await snapshot('EKDYS_GROUP_DETAILS_IMAGE', pixelRatio: 2);
  bridge.view = threadView;
  bridge.notifyListeners();
  await frames();

  const editorGrip = 'resize-conversation-editor';
  final draftInput = control('plugin-input')!;
  final editor = draftInput.findRenderObject()! as RenderBox;
  final initialHeight = editor.size.height;
  final draftController = (draftInput.widget as TextField).controller!;
  draftController.text =
      '我会带上那本书，也准备了几个问题。想先和大家聊聊最喜欢的章节，'
      '再一起定下次的阅读计划。书店二楼有一张长桌，到了可以先在那里等。';
  await resizeEdge(editorGrip, const Offset(0, -120));
  if (editor.size.height <= initialHeight + 80 ||
      editor.size.height > 320 ||
      draftController.text.isEmpty) {
    throw StateError('conversation_editor_resize_invalid');
  }
  await snapshot('EKDYS_CONVERSATION_EDITOR_IMAGE', pixelRatio: 2);
  await resizeEdge(editorGrip, const Offset(0, 220));
  draftController.clear();
  await frames();
  bridge.pluginConnectionIssue = PluginConnectionIssue.packageNotSelected;
  bridge.notifyListeners();
  await frames();
  final mismatchBadge = (control(entry)?.widget as NavigationEntry?)?.badge;
  if (mismatchBadge?.primary() != NavigationBadgeType.mismatch ||
      mismatchBadge?.count != 11) {
    throw StateError('conversation_navigation_badge_priority_invalid');
  }
  await snapshot('EKDYS_CONVERSATION_BADGE_WARNING_IMAGE', pixelRatio: 2);
  bridge.pluginConnectionIssue = null;
  bridge.notifyListeners();
  await frames();
  await tap('plugin-toolbar-menu');
  if ([
    'create-group',
    'add-contacts',
  ].any((action) => control('plugin-toolbar-$action') == null)) {
    throw StateError('conversation_toolbar_actions_missing');
  }
  await snapshot('EKDYS_CONVERSATION_MENU_IMAGE', pixelRatio: 2);
  await tap('plugin-toolbar-menu');
  final conversation = bridge.view!;
  bridge.view = PluginView.parse({
    'revision': conversation.revision + 1,
    'view': {
      'text': '',
      'actions': [
        {'id': 'close', 'label': '关闭'},
      ],
      'dialog': {
        'title': '加好友/群',
        'closeAction': 'close',
        'submitLabel': '搜索',
        'blocked': false,
      },
      'input': {'id': 'contact-query', 'label': '群名称或群 ID', 'maxBytes': 128},
      'navigation': {
        'id': 'search-category',
        'label': '搜索结果',
        'emptyText': '没有匹配结果',
        'selected': 'groups',
        'items': [
          {'id': 'users', 'label': '用户'},
          {'id': 'groups', 'label': '群聊'},
          {'id': 'result-0', 'label': '周末读书会', 'detail': '群聊'},
          {'id': 'result-1', 'label': '深夜读书会', 'detail': '群聊'},
        ],
      },
    },
  });
  bridge.notifyListeners();
  await frames();
  if (control('page-title') != null ||
      control('plugin-dialog-entry-result-0') == null ||
      control('plugin-dialog-entry-groups') == null) {
    throw StateError('conversation_contact_search_layout_invalid');
  }
  final searchInput = control('plugin-dialog-input')!.widget as TextField;
  searchInput.controller!.text = '读书';
  await frames();
  await snapshot('EKDYS_CONTACT_SEARCH_IMAGE', pixelRatio: 2);
  Future<void> showFriendRequests({required bool incoming}) async {
    final selected = incoming ? 'received' : 'sent';
    final label = incoming ? '收到的申请' : '发出的申请';
    final rowActions = incoming
        ? const [('accept-contact', '同意'), ('decline-contact', '拒绝')]
        : const [('withdraw-friend-request', '撤回申请')];
    bridge.view = PluginView.parse({
      'revision': conversation.revision + (incoming ? 2 : 3),
      'view': {
        'text': '',
        'actions': [
          {'id': 'close', 'label': '关闭'},
          {'id': 'received', 'label': '收到的申请'},
          {'id': 'sent', 'label': '发出的申请'},
        ],
        'dialog': {
          'title': '好友申请',
          'closeAction': 'close',
          'tabs': {
            'actions': ['received', 'sent'],
            'selected': selected,
          },
        },
        'navigation': {
          'id': 'friend-request-entry',
          'label': label,
          'emptyText': '暂无$label',
          'selected': null,
          'items': [
            {'id': 'r0', 'label': '普通用户', 'accountId': 'user:${'b' * 32}'},
          ],
          'entryActions': [
            for (final (id, label) in rowActions)
              {
                'id': id,
                'label': label,
                'items': ['r0'],
              },
          ],
        },
      },
    });
    bridge.notifyListeners();
    await frames();
    if (control('page-title') != null ||
        control('plugin-dialog-tab-received') == null ||
        control('plugin-dialog-tab-sent') == null ||
        control('plugin-dialog-entry-r0') == null ||
        rowActions.any(
          (action) =>
              control(('plugin-dialog-row-action', 'r0', action.$1)) == null,
        )) {
      throw StateError('conversation_requests_layout_invalid');
    }
  }

  await showFriendRequests(incoming: true);
  await snapshot('EKDYS_FRIEND_REQUESTS_IMAGE', pixelRatio: 2);
  await showFriendRequests(incoming: false);
  await snapshot('EKDYS_FRIEND_REQUESTS_SENT_IMAGE', pixelRatio: 2);
  bridge.view = conversation;
  bridge.notifyListeners();
  await frames();
  previewSize.value = const Size(390, 680);
  await frames();
  if (control('plugin-input') != null ||
      control('plugin-status-requests') != null ||
      control('status-screen-privacy') != null ||
      control('plugin-page-search') == null ||
      control('plugin-toolbar-menu') == null) {
    throw StateError('conversation_phone_list_missing');
  }
  if ((control(entry)?.widget as NavigationEntry?)?.badge?.count != 11) {
    throw StateError('conversation_phone_badge_missing');
  }
  await snapshot('EKDYS_CONVERSATION_LIST_IMAGE', pixelRatio: 2);
  final conversationView = bridge.view!;
  bridge.view = PluginView.parse({
    'revision': conversationView.revision,
    'view': {
      'text': '',
      'actions': [
        {'id': 'return-to-chat', 'label': '返回会话'},
        {'id': 'search-history', 'label': '查找聊天记录'},
        {'id': 'remove-friend', 'label': '删除好友', 'destructive': true},
      ],
      'dialog': {
        'title': '聊天设置',
        'closeAction': 'return-to-chat',
        'menu': true,
      },
      'settings': [
        {'id': 'toggle-conversation-pin', 'label': '设为置顶', 'enabled': false},
        {'id': 'toggle-conversation-mute', 'label': '消息免打扰', 'enabled': true},
      ],
    },
  });
  bridge.notifyListeners();
  await frames();
  await snapshot('EKDYS_CONVERSATION_OPTIONS_IMAGE', pixelRatio: 2);
  bridge.view = conversationView;
  bridge.notifyListeners();
  await frames();
  await tap('plugin-page-back');
  await tap('plugin-page-book-club');
  if (control('plugin-page-back') == null ||
      control('plugin-item-a') == null ||
      control('plugin-item-e') == null ||
      control('plugin-item-f') == null ||
      control('plugin-send-attachment') == null ||
      control('plugin-input') == null ||
      control('plugin-pages') != null) {
    throw StateError('conversation_phone_layout_missing');
  }
  final withdrawn = control('plugin-item-e')!.findRenderObject()! as RenderBox;
  final latest = control('plugin-item-f')!.findRenderObject()! as RenderBox;
  if (withdrawn.size.height >= 28 ||
      withdrawn.localToGlobal(Offset.zero).dy >=
          latest.localToGlobal(Offset.zero).dy) {
    throw StateError('conversation_withdrawn_row_invalid');
  }
  await snapshot('EKDYS_CONVERSATION_IMAGE', pixelRatio: 2);
  await tap('plugin-page-back');
  if (control('plugin-pages') == null || control('plugin-input') != null) {
    throw StateError('conversation_phone_back_failed');
  }
  bridge.view = returnedChatView;
  bridge.notifyListeners();
  previewSize.value = null;
  await frames();
  await selectPage('settings');
  await tap('settings-screen-privacy');
  if (control('status-screen-privacy') != null) {
    throw StateError('screen_privacy_status_retained');
  }
  await selectPage('plugins');
  final errorContext = control('search-plugins')!;
  final errorMessenger = ScaffoldMessenger.of(errorContext);
  errorMessenger.removeCurrentSnackBar();
  await tap('plugin-menu-$id');
  await tap('storage-$id');
  await waitFor(BridgeStatus.active);
  if (control('clear-plugin-cache') == null) {
    throw StateError('chat_storage_usage_missing');
  }
  await snapshot('EKDYS_PLUGIN_CACHE_IMAGE');
  await tap('plugin-details-close');
  await tap('plugin-menu-$id');
  await tap('details-$id');
  await snapshot('EKDYS_PLUGIN_PERMISSIONS_IMAGE');
  await tap('revoke-$id');
  await waitFor(BridgeStatus.revoked);
  if (control(entry) == null || bridge.view != null) {
    throw StateError('revoked_chat_still_visible');
  }
  final errorStrings = ClientStrings.resolve(
    Localizations.localeOf(errorContext),
  );
  await showClientError(
    errorContext,
    errorStrings,
    errorStrings.serverCheckFailed,
    presentation: ErrorPresentation.timedToast,
  );
  await frames();
  await snapshot('EKDYS_TIMED_ERROR_IMAGE');
  errorMessenger.removeCurrentSnackBar();
  await frames();
  await showClientError(
    errorContext,
    errorStrings,
    errorStrings.pluginLibraryError('gui_permission_state_unconfirmed'),
    presentation: ErrorPresentation.dismissibleToast,
  );
  await showClientError(
    errorContext,
    errorStrings,
    errorStrings.pluginLibraryError('gui_permission_state_unconfirmed'),
    presentation: ErrorPresentation.dismissibleToast,
  );
  await showClientError(
    errorContext,
    errorStrings,
    errorStrings.serverUsersBusy,
    presentation: ErrorPresentation.timedToast,
  );
  await frames();
  await snapshot('EKDYS_PERSISTENT_ERROR_IMAGE');
  errorMessenger.removeCurrentSnackBar();
  await selectPage('plugins');
  await tap('plugin-menu-$id');
  await tap('uninstall-$id');
  await tap('confirm-uninstall-plugin');
  if (bridge.library.items.isNotEmpty || control(entry) != null) {
    throw StateError('chat_uninstall_failed');
  }
  return true;
}
