import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../account/account_avatar.dart';
import '../../bridge/account_connection.dart';
import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import '../client_notice.dart';
import '../help_label.dart';
import '../navigation/navigation_badge.dart';
import '../settings/settings_row.dart';
import 'server_admin_dialog.dart';
import 'word_list_import.dart';

class ProfileModerationPanel extends StatefulWidget {
  const ProfileModerationPanel({
    super.key,
    required this.connection,
    required this.strings,
  });
  final AccountConnection connection;
  final ClientStrings strings;

  @override
  State<ProfileModerationPanel> createState() => _ProfileModerationPanelState();
}

class _ProfileModerationPanelState extends State<ProfileModerationPanel> {
  late final ServerManagement? _management;
  bool get _current =>
      mounted &&
      _management != null &&
      identical(widget.connection.management, _management);
  ProfileModerationPolicy? _settings;
  bool _queueOpen = false;
  final _selected = <String>{};
  bool _selecting = false;
  static const _batchLimit = 4;
  bool _working = false;
  List<AvatarReviewEntry>? _rows;
  String? _next;
  int? _previewPercent;

  @override
  void initState() {
    super.initState();
    _management = widget.connection.management;
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (_current) _run(_policy);
    });
  }

  Future<void> _run(Future<void> Function() work) async {
    if (!_current || _working) return;
    setState(() => _working = true);
    try {
      await work();
    } catch (error) {
      if (_current) unawaited(_report(error));
    } finally {
      if (mounted) setState(() => _working = false);
    }
  }

  Future<void> _report(Object error, {String? partial}) {
    final s = widget.strings;
    final message = switch (error) {
      AccountFailure(
        code: 'profile_submission_changed' || 'profile_policy_changed',
      ) =>
        s.profileModerationChanged,
      AccountFailure(code: 'account_busy') => s.profileModerationBusy,
      AccountFailure(code: 'account_management_unknown') =>
        s.accountManagementRechecking,
      FormatException(message: 'words') => s.nicknameWordsInvalid,
      _ => s.managementFailure(error),
    };
    return showClientError(
      context,
      s,
      partial == null ? message : '$partial\n$message',
    );
  }

  Future<void> _policy({
    bool? review,
    bool? filter,
    List<String>? words,
  }) async {
    if (!_current) return;
    final previous = _settings;
    final save = review != null || filter != null || words != null;
    final update = save
        ? (
            scope: previous!.scope,
            revision: previous.revision,
            avatarReview: review ?? previous.avatarReview,
            nicknameFilter: filter ?? previous.nicknameFilter,
            words: words ?? previous.words,
          )
        : null;
    try {
      final policy = await _management!.profileModerationPolicy(update: update);
      if (_current && policy != null) setState(() => _settings = policy);
    } on AccountFailure catch (error) {
      if (!_current) return;
      if (!save ||
          (error.code != 'profile_policy_changed' &&
              error.code != 'account_management_unknown')) {
        rethrow;
      }
      setState(() {
        _settings = null;
        _queueOpen = false;
        _clearQueue();
      });
      await reloadAdminPanel(notice: _report(error), read: _policy);
    }
  }

  Future<void> _editWords() async {
    final s = widget.strings;
    final owner = widget.connection.session;
    if (owner == null) return;
    final words = await showServerAdminDialog<List<String>>(
      context,
      widget.connection,
      owner,
      _NicknameWords(initial: _settings!.words, strings: s),
      barrierDismissible: true,
    );
    if (_current && words != null) await _policy(words: words);
  }

  Future<void> _queue({String? after}) async {
    if (!_current) return;
    final page = await _management!.avatarReviewPage(after: after);
    if (!_current || page == null) return;
    setState(() {
      if (after == null) {
        _selected.clear();
        if (page.rows.length < 2) _selecting = false;
      }
      _rows = [if (after != null) ...?_rows, ...page.rows];
      _next = page.next;
    });
  }

  void _clearQueue() {
    _rows = null;
    _next = null;
    _selected.clear();
    _selecting = false;
  }

  Future<void> _review(List<AvatarReviewEntry> rows) async {
    if (rows.isEmpty || rows.length > _batchLimit) return;
    var completed = 0;
    try {
      final decision = await _previewDecision(rows);
      if (!_current || decision == null) return;
      for (final row in rows) {
        final confirmed = await _management!.decideAvatar(
          row,
          approve: decision,
        );
        if (!_current) return;
        if (!confirmed) throw const AccountFailure(code: 'account_busy');
        completed++;
        setState(() {
          _selected.remove(row.id);
          _rows = _rows!.where((item) => item.id != row.id).toList();
          if (_rows!.length < 2 || _selected.isEmpty) _selecting = false;
        });
      }
    } catch (error) {
      if (!_current) return;
      final stale =
          error is AccountFailure &&
          (error.code == 'profile_submission_changed' ||
              error.code == 'account_management_unknown');
      if (!stale && completed == 0) rethrow;
      setState(_clearQueue);
      final partial = completed == 0
          ? null
          : widget.strings.reviewPartial(done: completed, total: rows.length);
      await reloadAdminPanel(
        notice: _report(error, partial: partial),
        read: _queue,
      );
      return;
    }
    if (_rows!.isEmpty && _next != null) await _queue(after: _next);
  }

  Future<bool?> _previewDecision(List<AvatarReviewEntry> rows) async {
    final owner = widget.connection.session;
    if (owner == null) return null;
    final avatars = <AccountAvatarImage>[];
    final total = rows.fold<int>(0, (n, row) => n + row.bytes);
    setState(() => _previewPercent = 0);
    try {
      var loaded = 0;
      for (final row in rows) {
        if (!_current) return null;
        final avatar = await _management!.avatarReviewPreview(
          row,
          onProgress: (received) {
            if (!_current) return false;
            final percent = 100 * (loaded + received) ~/ total;
            if (percent != _previewPercent) {
              setState(() => _previewPercent = percent);
            }
            return true;
          },
        );
        if (avatar == null) return null;
        avatars.add(avatar);
        loaded += row.bytes;
      }
      if (!mounted || !_current) return null;
      final s = widget.strings;
      return await showServerAdminDialog<bool>(
        context,
        widget.connection,
        owner,
        Builder(
          builder: (context) => AlertDialog(
            scrollable: true,
            title: Text(
              rows.length == 1 ? s.avatarReview : s.reviewSelected(rows.length),
            ),
            content: SizedBox(
              width: 440,
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 12,
                mainAxisSize: MainAxisSize.min,
                children: [
                  for (final (i, row) in rows.indexed)
                    DecoratedBox(
                      decoration: BoxDecoration(
                        color: Theme.of(context)
                            .colorScheme
                            .surfaceContainerLow,
                        borderRadius: BorderRadius.circular(12),
                      ),
                      child: Padding(
                        padding: const EdgeInsets.all(14),
                        child: Column(
                          crossAxisAlignment: CrossAxisAlignment.start,
                          spacing: 10,
                          children: [
                            Text(
                              row.name,
                              style: Theme.of(context).textTheme.titleSmall,
                            ),
                            Tooltip(
                              message: row.user,
                              child: Text(
                                row.user,
                                maxLines: 1,
                                overflow: TextOverflow.ellipsis,
                                style: Theme.of(context).textTheme.bodySmall,
                              ),
                            ),
                            Wrap(
                              spacing: 8,
                              runSpacing: 8,
                              children: [
                                for (final (index, frame)
                                    in avatars[i].frames.indexed)
                                  Column(
                                    mainAxisSize: MainAxisSize.min,
                                    children: [
                                      RawImage(
                                        image: frame.image,
                                        width: avatars[i].frames.length == 1
                                            ? 112
                                            : 80,
                                        height: avatars[i].frames.length == 1
                                            ? 112
                                            : 80,
                                      ),
                                      if (avatars[i].frames.length > 1)
                                        Text(
                                          s.avatarFrame(index + 1),
                                          style: Theme.of(context)
                                              .textTheme
                                              .labelSmall,
                                        ),
                                    ],
                                  ),
                              ],
                            ),
                          ],
                        ),
                      ),
                    ),
                ],
              ),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: Text(s.cancel),
              ),
              OutlinedButton(
                onPressed: () => Navigator.pop(context, false),
                child: Text(s.rejectAvatar),
              ),
              FilledButton(
                onPressed: () => Navigator.pop(context, true),
                child: Text(s.approveAvatar),
              ),
            ],
          ),
        ),
        barrierDismissible: true,
      );
    } finally {
      if (mounted) setState(() => _previewPercent = null);
      for (final avatar in avatars) {
        avatar.dispose();
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final busy = _working || widget.connection.busy;
    final settings = _settings;
    Widget option(
      IconData icon,
      String title,
      String hint,
      bool enabled,
      ValueChanged<bool> change,
      Widget action, {
      int count = 0,
    }) => Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        SettingsSwitchRow(
          switchKey: ValueKey(icon),
          leading: NavigationBadgeIcon(
            badge: NavigationBadge(count: count),
            child: Icon(icon),
          ),
          label: title,
          help: hint,
          value: enabled,
          onChanged: busy ? null : change,
        ),
        Align(alignment: AlignmentDirectional.centerEnd, child: action),
      ],
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        if (settings == null) ...[
          if (_working)
            const LinearProgressIndicator()
          else
            TextButton(
              onPressed: () => _run(_policy),
              child: Text(s.retryModeration),
            ),
        ] else ...[
          option(
            Icons.portrait_outlined,
            s.avatarReview,
            s.avatarReviewHint,
            settings.avatarReview,
            (value) => _run(() => _policy(review: value)),
            TextButton.icon(
              icon: Icon(_queueOpen ? Icons.expand_less : Icons.expand_more),
              label: Text(s.avatarReviewQueue),
              onPressed: busy
                  ? null
                  : () {
                      setState(() {
                        _queueOpen = !_queueOpen;
                        if (!_queueOpen) _clearQueue();
                      });
                      if (_queueOpen) _run(_queue);
                    },
            ),
            count:
                (widget.connection.management?.pendingAvatarSubmissions ??
                        const <String>{})
                    .length,
          ),
          if (_queueOpen) ...[
            if (_previewPercent != null && _previewPercent! < 100)
              LinearProgressIndicator(value: _previewPercent! / 100),
            if (_rows == null)
              if (_working)
                const LinearProgressIndicator()
              else
                TextButton(
                  onPressed: busy ? null : () => _run(_queue),
                  child: Text(s.retryModeration),
                ),
            if (_rows?.isEmpty == true && _next == null)
              ListTile(title: Text(s.avatarReviewEmpty)),
            if ((_rows?.length ?? 0) > 1)
              Wrap(
                alignment: WrapAlignment.end,
                spacing: 8,
                children: [
                  if (_selecting)
                    TextButton(
                      onPressed: busy
                          ? null
                          : () => setState(() {
                              _selected.clear();
                              _selected.addAll(
                                _rows!.take(_batchLimit).map((row) => row.id),
                              );
                            }),
                      child: Text(
                        s.selectReviewBatch(
                          _rows!.length.clamp(1, _batchLimit),
                        ),
                      ),
                    ),
                  TextButton(
                    onPressed: busy
                        ? null
                        : () => setState(() {
                            _selecting = !_selecting;
                            _selected.clear();
                          }),
                    child: Text(_selecting ? s.cancel : s.batchReview),
                  ),
                  if (_selecting)
                    FilledButton(
                      onPressed: busy || _selected.isEmpty
                          ? null
                          : () => _run(
                              () => _review(
                                _rows!
                                    .where((r) => _selected.contains(r.id))
                                    .toList(),
                              ),
                            ),
                      child: Text(s.reviewSelected(_selected.length)),
                    ),
                ],
              ),
            for (final row in _rows ?? const <AvatarReviewEntry>[])
              if (_selecting)
                CheckboxListTile(
                  value: _selected.contains(row.id),
                  title: Text(row.name),
                  subtitle: Text(
                    row.user,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                  onChanged:
                      busy ||
                          (!_selected.contains(row.id) &&
                              _selected.length >= _batchLimit)
                      ? null
                      : (v) => setState(() {
                          if (v == true) {
                            _selected.add(row.id);
                          } else {
                            _selected.remove(row.id);
                          }
                        }),
                )
              else
                ListTile(
                  title: Text(row.name),
                  leading: const Icon(Icons.person_outline),
                  subtitle: Text(
                    row.user,
                    maxLines: 1,
                    overflow: TextOverflow.ellipsis,
                  ),
                  trailing: const Icon(Icons.chevron_right),
                  onTap: busy ? null : () => _run(() => _review([row])),
                ),
            if (_next != null)
              TextButton(
                onPressed: busy ? null : () => _run(() => _queue(after: _next)),
                child: Text(s.moreServerUsers),
              ),
          ],
          const Divider(),
          option(
            Icons.text_fields,
            s.nicknameFilter,
            s.nicknameFilterHint,
            settings.nicknameFilter,
            (value) => _run(() => _policy(filter: value)),
            TextButton.icon(
              icon: const Icon(Icons.edit_outlined),
              label: Text(s.editNicknameWords),
              onPressed: busy ? null : () => _run(_editWords),
            ),
          ),
          const Divider(),
        ],
      ],
    );
  }
}

class _NicknameWords extends StatefulWidget {
  const _NicknameWords({required this.initial, required this.strings});
  final List<String> initial;
  final ClientStrings strings;
  @override
  State<_NicknameWords> createState() => _NicknameWordsState();
}

class _NicknameWordsState extends State<_NicknameWords> {
  late final _draft = TextEditingController(text: widget.initial.join('\n'));
  bool _picking = false;
  @override
  void dispose() {
    _draft.dispose();
    super.dispose();
  }

  Future<void> _import() async {
    setState(() => _picking = true);
    try {
      final result = await pickWordList(
        current: () => mounted && ModalRoute.of(context)?.isCurrent == true,
        items: ServerModeration.maxWords,
        wordBytes: ServerModeration.maxWordBytes,
      );
      if (mounted && result != null) {
        if (!ServerModeration.validWords(result)) {
          throw const FormatException('words');
        }
        _draft.text = result.join('\n');
      }
    } on Exception {
      if (mounted) {
        await showClientError(
          context,
          widget.strings,
          widget.strings.wordImportInvalid,
        );
      }
    } finally {
      if (mounted) setState(() => _picking = false);
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    return AlertDialog(
      scrollable: true,
      title: HelpLabel(
        message: s.nicknameWordsHint(
          count: ServerModeration.maxWords,
          bytes: ServerModeration.maxWordBytes,
        ),
        child: Text(s.editNicknameWords),
      ),
      content: SizedBox(
        width: 360,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            TextField(
              controller: _draft,
              minLines: 3,
              maxLines: 7,
              decoration: InputDecoration(labelText: s.nicknameWords),
            ),
            TextButton.icon(
              onPressed: _picking ? null : _import,
              icon: const Icon(Icons.file_upload_outlined),
              label: Text(s.importWordList),
            ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(
          onPressed: _picking
              ? null
              : () {
                  final words = _draft.text
                      .split('\n')
                      .map((w) => w.trim())
                      .where((w) => w.isNotEmpty)
                      .toList();
                  if (!ServerModeration.validWords(words)) {
                    showClientError(context, s, s.nicknameWordsInvalid);
                    return;
                  }
                  Navigator.pop(context, words);
                },
          child: Text(s.save),
        ),
      ],
    );
  }
}
