import '../client_notice.dart';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/server_announcement.dart';
import '../../strings.dart';
import '../search_input.dart';
import 'profile_moderation.dart';

class ServerUserList extends StatefulWidget {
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
  State<ServerUserList> createState() => _ServerUserListState();
}

class _ServerUserListState extends State<ServerUserList> {
  final _search = TextEditingController();
  List<ServerUser>? _users;
  String? _next;
  String? _appliedQuery;

  @override
  void dispose() {
    _search.dispose();
    super.dispose();
  }

  Future<void> _load({String? after}) async {
    final connection = widget.connection;
    final session = connection.session;
    final s = widget.strings;
    if (session == null || connection.busy) return;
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
      final page = await connection.listServerUsers(
        after: after,
        query: query?.isNotEmpty == true ? query : null,
      );
      if (!mounted || connection.session != session || page == null) return;
      setState(() {
        _users = [if (after != null) ...?_users, ...page.users];
        _next = page.next;
        _appliedQuery = query;
      });
    } catch (error) {
      if (!mounted || connection.session != session) return;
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

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.connection,
    builder: (context, _) {
      final s = widget.strings;
      final users = _users;
      final selection = widget.selected;
      final colors = Theme.of(context).colorScheme;
      final busy = widget.connection.busy || !widget.connection.administrator;
      return Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          if (selection == null && widget.connection.administrator)
            ProfileModerationPanel(
              key: ValueKey(widget.connection.session),
              connection: widget.connection,
              strings: s,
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
                icon: Icon(
                  users == null ? Icons.groups_outlined : Icons.refresh,
                ),
                label: Text(
                  users == null ? s.loadServerUsers : s.refreshServerUsers,
                ),
              ),
              if (_next case final next?)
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
            for (final user in users)
              Material(
                color: colors.surfaceContainer,
                borderRadius: BorderRadius.circular(12),
                child: selection == null
                    ? ListTile(
                        leading: const Icon(Icons.person_outline),
                        title: SelectableText(user.id),
                        subtitle: Text(
                          user.enabled
                              ? s.serverUserEnabled
                              : s.serverUserDisabled,
                        ),
                      )
                    : CheckboxListTile(
                        controlAffinity: ListTileControlAffinity.leading,
                        title: Text(user.id),
                        subtitle: Text(
                          user.enabled
                              ? s.serverUserEnabled
                              : s.serverUserDisabled,
                        ),
                        value: selection.contains(user.id),
                        onChanged:
                            busy ||
                                !selection.contains(user.id) &&
                                    (!user.enabled ||
                                        selection.length >=
                                            maxAnnouncementRecipients)
                            ? null
                            : (value) => widget.onSelection?.call(
                                user.id,
                                value == true,
                              ),
                      ),
              ),
        ],
      );
    },
  );
}
