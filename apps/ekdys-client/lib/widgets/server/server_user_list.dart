import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/server_announcement.dart';
import '../../strings.dart';
import '../../navigation/navigation_badge.dart';
import '../client_notice.dart';
import '../navigation/navigation_badge.dart';
import '../search_input.dart';
import 'profile_moderation.dart';
import 'server_admin_dialog.dart';

class ServerUserList extends StatelessWidget {
  const ServerUserList({
    super.key,
    required this.connection,
    required this.strings,
    this.selected,
    this.onSelection,
  });

  final AccountConnection connection;
  final ClientStrings strings;
  final Set<String>? selected;
  final void Function(String, bool)? onSelection;

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: connection,
    builder: (context, _) {
      final owner = connection.management;
      if (owner == null) return const SizedBox.shrink();
      // End the lifetime of the search, pages and moderation controls with
      // the exact management session, including re-login as the same user.
      return _Directory(key: ObjectKey(owner), list: this, owner: owner);
    },
  );
}

class _Directory extends StatefulWidget {
  const _Directory({super.key, required this.list, required this.owner});

  final ServerUserList list;
  final ServerManagement owner;

  @override
  State<_Directory> createState() => _DirectoryState();
}

class _DirectoryState extends State<_Directory> {
  bool get _current =>
      mounted && identical(widget.list.connection.management, widget.owner);

  final _search = TextEditingController();
  List<ServerUser>? _users;
  bool _started = false;
  String? _next;
  String? _appliedQuery;

  void _loadFirstPage() {
    if (_started || widget.list.connection.busy) return;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (!_current || _started || widget.list.connection.busy) return;
      _started = true;
      _load();
    });
  }

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  Future<void> _load({String? after}) async {
    final connection = widget.list.connection;
    final s = widget.list.strings;
    if (!_current || connection.busy) return;
    final query = after == null ? _search.text.trim() : _appliedQuery;
    if (query != null && query.isNotEmpty && !validServerUserQuery(query)) {
      await showClientError(
        context,
        s,
        s.searchServerUserInvalid,
        title: s.searchServerUsers,
        presentation: ErrorPresentation.timedToast,
      );
      return;
    }
    try {
      final page = await widget.owner.listUsers(
        after: after,
        query: query?.isNotEmpty == true ? query : null,
      );
      if (!_current || page == null) return;
      setState(() {
        _users = [if (after != null) ...?_users, ...page.users];
        _next = page.next;
        _appliedQuery = query;
      });
    } catch (error) {
      if (!mounted || !identical(connection.management, widget.owner)) return;
      await showClientError(
        context,
        s,
        switch (error) {
          PlatformException(code: 'user_directory_unavailable') =>
            s.serverUsersUnavailable,
          PlatformException(code: 'account_connection_failed') =>
            s.registrationMailConnectionFailed,
          PlatformException(code: 'account_management_timeout') =>
            s.accountManagementTimeout,
          _ => s.accountManagementFailed,
        },
        title: s.searchServerUsers,
        presentation: ErrorPresentation.timedToast,
      );
    }
  }

  Future<void> _details(ServerUser user) async {
    final owner = widget.list.connection;
    final session = owner.session;
    final s = widget.list.strings;
    if (!_current || session == null) return;
    try {
      final details = await widget.owner.userDetails(user.id);
      if (!mounted || owner.session != session || details == null) return;
      await showServerAdminDialog<void>(
        context,
        owner,
        session,
        ServerUserDetails(strings: s, details: details),
      );
    } catch (_) {
      if (mounted && owner.session == session) {
        await showClientError(
          context,
          s,
          s.operationFailed,
          presentation: ErrorPresentation.timedToast,
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.list.strings;
    final management = widget.owner;
    _loadFirstPage();
    final users = _users;
    final selection = widget.list.selected;
    final colors = Theme.of(context).colorScheme;
    final busy = widget.list.connection.busy;
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        if (selection == null)
          ExpansionTile(
            enabled: !busy,
            leading: NavigationBadgeIcon(
              badge: NavigationBadge(
                count: management.pendingAvatarSubmissions.length,
              ),
              child: const Icon(Icons.portrait_outlined),
            ),
            title: Text(s.profileModeration),
            children: [
              ProfileModerationPanel(
                connection: widget.list.connection,
                strings: s,
              ),
            ],
          ),
        SearchInput(
          key: const ValueKey('search-server-users'),
          label: s.searchServerUsers,
          controller: _search,
          maxLength: 254,
          enabled: !busy,
          onSearch: () => _load(),
        ),
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            OutlinedButton.icon(
              onPressed: busy ? null : () => _load(),
              icon: const Icon(Icons.refresh),
              label: Text(s.refreshServerUsers),
            ),
            if ((users == null ? null : _next) case final next?)
              TextButton(
                onPressed: busy ? null : () => _load(after: next),
                child: Text(s.moreServerUsers),
              ),
          ],
        ),
        if (users != null && users.isEmpty)
          Text(
            _appliedQuery?.isNotEmpty == true
                ? s.noMatchingUsers
                : s.serverUsersEmpty,
          ),
        if (users != null)
          for (final user in users.where(
            (user) =>
                selection == null ||
                user.deletionStatus == null ||
                selection.contains(user.id),
          ))
            Material(
              color: colors.surfaceContainer,
              borderRadius: BorderRadius.circular(12),
              child: selection == null
                  ? ListTile(
                      leading: const Icon(Icons.person_outline),
                      title: Text(user.id),
                      trailing: const Icon(Icons.chevron_right),
                      onTap: busy ? null : () => _details(user),
                      subtitle: Text(
                        _userStatus(s, user.enabled, user.deletionStatus),
                      ),
                    )
                  : CheckboxListTile(
                      controlAffinity: ListTileControlAffinity.leading,
                      title: Text(user.id),
                      subtitle: Text(
                        _userStatus(s, user.enabled, user.deletionStatus),
                      ),
                      value: selection.contains(user.id),
                      onChanged:
                          busy ||
                              !selection.contains(user.id) &&
                                  (!user.enabled ||
                                      selection.length >=
                                          maxAnnouncementRecipients)
                          ? null
                          : (value) => widget.list.onSelection?.call(
                              user.id,
                              value == true,
                            ),
                    ),
            ),
      ],
    );
  }
}

class ServerUserDetails extends StatelessWidget {
  const ServerUserDetails({
    super.key,
    required this.strings,
    required this.details,
  });
  final ClientStrings strings;
  final Map<String, Object?> details;

  @override
  Widget build(BuildContext context) {
    final s = strings;
    final deletionStatus = details['status'];
    final connections = details['connections'] as Map?;
    final addresses = connections?['addresses'] as List?;
    final theme = Theme.of(context);
    Widget field(String label, String value) => Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(
          label,
          style: theme.textTheme.labelMedium?.copyWith(
            color: theme.colorScheme.onSurfaceVariant,
          ),
        ),
        SelectableText(value),
      ],
    );
    return AlertDialog(
      title: Text(s.serverUserDetails),
      scrollable: true,
      content: SizedBox(
        width: 420,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 14,
          children: [
            Text(_userStatus(s, details['enabled'] == true, deletionStatus)),
            field(s.serverUserId, details['id'] as String),
            if (deletionStatus == null) ...[
              field(s.serverUserEmail, details['email'] as String),
              field(
                s.serverUserDevices,
                details['registeredDevices'].toString(),
              ),
              const Divider(height: 1),
              field(
                s.serverUserConnections,
                addresses == null
                    ? s.serverUserUnobserved
                    : addresses.isEmpty
                    ? s.serverUserNoConnections
                    : addresses.join('\n'),
              ),
            ],
            if (addresses != null &&
                (connections!['count'] as int) > addresses.length)
              Text(s.serverUserConnectionCount(connections['count'] as int)),
            if (addresses != null)
              Text(s.serverUserSnapshot, style: theme.textTheme.bodySmall),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.close),
        ),
      ],
    );
  }
}

String _userStatus(ClientStrings s, bool enabled, Object? status) =>
    switch (status) {
      'deletion_pending' => s.serverUserDeletionPending,
      'deleted' => s.serverUserDeleted,
      _ => enabled ? s.serverUserEnabled : s.serverUserDisabled,
    };
