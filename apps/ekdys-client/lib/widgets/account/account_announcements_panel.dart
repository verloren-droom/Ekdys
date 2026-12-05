import '../client_notice.dart';

import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/server_announcement.dart';
import '../../strings.dart';
import '../server/announcement_surface.dart';
import '../page_layout.dart';

class AccountAnnouncementsPanel extends StatefulWidget {
  const AccountAnnouncementsPanel({
    super.key,
    required this.connection,
    required this.strings,
  });

  final AccountConnection connection;
  final ClientStrings strings;

  @override
  State<AccountAnnouncementsPanel> createState() =>
      _AccountAnnouncementsPanelState();
}

class _AccountAnnouncementsPanelState extends State<AccountAnnouncementsPanel> {
  List<AnnouncementSummary>? _entries;
  ServerAnnouncement? _notice;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  Future<void> _load({String? rule}) async {
    final account = widget.connection;
    final session = account.session;
    if (session == null || account.administrator || account.busy) return;
    try {
      final result = await account.readAnnouncementHistory(rule: rule);
      if (!mounted || account.session != session) return;
      setState(() {
        if (rule == null) {
          _notice = null;
          _entries = result?.entries ?? const [];
        } else if (result?.notice case final notice?) {
          _notice = notice;
        } else {
          _entries = _entries?.where((entry) => entry.id != rule).toList();
        }
      });
      if (rule != null && result?.notice == null) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          s.announcementRuleMissing,
          presentation: ErrorPresentation.timedToast,
        );
      }
    } catch (_) {
      if (mounted && account.session == session) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          s.announcementReadFailed,
          presentation: ErrorPresentation.timedToast,
        );
      }
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.connection,
    builder: (context, _) {
      final s = widget.strings;
      final busy = widget.connection.busy;
      final entries = _entries;
      if (widget.connection.session == null ||
          widget.connection.administrator) {
        return Center(child: Text(s.signedOut));
      }
      return PageBody(
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 12,
          children: [
            if (busy) const LinearProgressIndicator(),
            if (_notice case final notice?) ...[
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: TextButton.icon(
                  onPressed: () => setState(() => _notice = null),
                  icon: const BackButtonIcon(),
                  label: Text(s.serverAnnouncement),
                ),
              ),
              AnnouncementSurface(
                style: AnnouncementStyle.dialog,
                title: notice.title,
                publishedAt: notice.publishedAt,
                text: notice.text,
                strings: s,
              ),
            ] else ...[
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: OutlinedButton.icon(
                  onPressed: busy ? null : () => _load(),
                  icon: const Icon(Icons.refresh),
                  label: Text(s.refreshServerAnnouncements),
                ),
              ),
              if (entries?.isEmpty == true)
                PageSection(child: Text(s.noVisibleAnnouncements)),
              if (entries != null)
                for (final entry in entries)
                  Card(
                    margin: EdgeInsets.zero,
                    child: ListTile(
                      leading: const Icon(Icons.campaign_outlined),
                      title: Text(entry.title),
                      subtitle: Text(
                        formatAnnouncementTime(context, entry.publishedAt),
                      ),
                      trailing: const Icon(Icons.chevron_right),
                      onTap: busy ? null : () => _load(rule: entry.id),
                    ),
                  ),
            ],
          ],
        ),
      );
    },
  );
}
