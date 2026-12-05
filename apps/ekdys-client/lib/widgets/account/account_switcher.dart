import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../client_notice.dart';

typedef AccountChoice = ({RecentLogin? login, bool importProfile});

Future<AccountChoice?> showAccountSwitcher(
  BuildContext context,
  AccountConnection connection,
  ClientStrings strings,
  List<RecentLogin> logins,
) => showDialog<AccountChoice>(
  context: context,
  builder: (_) => _AccountSwitcher(
    connection: connection,
    strings: strings,
    logins: logins,
  ),
);

class _AccountSwitcher extends StatefulWidget {
  const _AccountSwitcher({
    required this.connection,
    required this.strings,
    required this.logins,
  });

  final AccountConnection connection;
  final ClientStrings strings;
  final List<RecentLogin> logins;

  @override
  State<_AccountSwitcher> createState() => _AccountSwitcherState();
}

class _AccountSwitcherState extends State<_AccountSwitcher> {
  late final _logins = widget.logins.toList();
  bool _removing = false;

  Future<void> _remove(RecentLogin login) async {
    final s = widget.strings;
    if (await showClientNotice(
              context,
              kind: NoticeKind.warning,
              title: s.removeRecentAccount,
              message: s.removeRecentAccountDetail,
              dismissLabel: s.cancel,
              confirmLabel: s.remove,
            ) !=
            true ||
        !mounted) {
      return;
    }
    setState(() => _removing = true);
    bool removed;
    try {
      removed = await widget.connection.removeRecentLogin(login);
    } on Object {
      removed = false;
    } finally {
      if (mounted) setState(() => _removing = false);
    }
    if (!mounted) return;
    if (removed) {
      setState(() => _logins.remove(login));
    } else {
      await showClientError(
        context,
        s,
        s.recentAccountRemoveFailed,
        title: s.removeRecentAccount,
      );
    }
  }

  void _choose({RecentLogin? login, bool importProfile = false}) =>
      Navigator.pop(context, (login: login, importProfile: importProfile));

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    return AlertDialog(
      title: Text(s.switchAccount),
      scrollable: true,
      insetPadding: const EdgeInsets.symmetric(horizontal: 16, vertical: 24),
      titlePadding: const EdgeInsets.fromLTRB(16, 20, 16, 0),
      contentPadding: const EdgeInsets.fromLTRB(16, 14, 16, 12),
      content: SizedBox(
        width: 420,
        child: ListTileTheme.merge(
          contentPadding: const EdgeInsetsDirectional.only(start: 12, end: 4),
          horizontalTitleGap: 10,
          minLeadingWidth: 20,
          child: Column(
            crossAxisAlignment: CrossAxisAlignment.stretch,
            mainAxisSize: MainAxisSize.min,
            spacing: 4,
            children: [
              if (_logins.isNotEmpty)
                DecoratedBox(
                  decoration: BoxDecoration(
                    border: Border.all(color: theme.colorScheme.outlineVariant),
                    borderRadius: BorderRadius.circular(12),
                  ),
                  child: Column(
                    mainAxisSize: MainAxisSize.min,
                    children: [
                      for (final (index, login) in _logins.indexed) ...[
                        if (index != 0) const Divider(height: 1),
                        _entry(login),
                      ],
                    ],
                  ),
                ),
              if (widget.connection.canSignIn)
                _option(
                  Icons.person_add_outlined,
                  s.otherAccount,
                  () => _choose(),
                ),
              _option(
                Icons.file_open_outlined,
                s.importServerForAccount,
                () => _choose(importProfile: true),
              ),
            ],
          ),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
      ],
    );
  }

  Widget _entry(RecentLogin login) {
    final theme = Theme.of(context);
    final current = widget.connection.isCurrentLogin(login);
    final title = login.loginName ?? login.account;
    final server = Uri.tryParse(login.origin)?.authority ?? login.origin;
    return ListTile(
      leading: Icon(
        login.administrator
            ? Icons.admin_panel_settings_outlined
            : Icons.person_outline,
        color: current ? theme.colorScheme.primary : null,
        size: 20,
      ),
      title: Tooltip(
        message: title,
        child: Text(title, maxLines: 1, overflow: TextOverflow.ellipsis),
      ),
      subtitle: Tooltip(
        message: login.origin,
        child: Text(
          current ? '${widget.strings.currentAccount} · $server' : server,
          maxLines: 2,
          overflow: TextOverflow.ellipsis,
        ),
      ),
      enabled: current || !_removing,
      selected: current,
      onTap: current || _removing ? null : () => _choose(login: login),
      trailing: SizedBox.square(
        dimension: 48,
        child: current
            ? Center(
                child: Icon(
                  Icons.check_circle_outline,
                  color: theme.colorScheme.primary,
                  size: 20,
                ),
              )
            : IconButton(
                tooltip: widget.strings.removeRecentAccount,
                onPressed: _removing ? null : () => _remove(login),
                iconSize: 20,
                padding: EdgeInsets.zero,
                alignment: Alignment.center,
                icon: const Icon(Icons.remove_circle_outline),
              ),
      ),
    );
  }

  Widget _option(IconData icon, String label, VoidCallback onTap) => ListTile(
    leading: Icon(icon, size: 20),
    title: Text(label),
    enabled: !_removing,
    onTap: _removing ? null : onTap,
  );
}
