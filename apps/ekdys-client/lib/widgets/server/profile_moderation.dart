import '../../navigation/navigation_badge.dart';
import '../navigation/navigation_badge.dart';

import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../account/account_avatar.dart';
import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../../display_text.dart';
import '../client_notice.dart';
import '../settings/settings_row.dart';
import 'word_list_import.dart';

const _chunkSize = 2688;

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
  List<String> _words = const [];
  bool _queueOpen = false;
  final _selected = <String>{};
  bool _selecting = false;
  static const _batchLimit = 4;
  int? _revision;
  bool _avatar = false, _filter = false, _working = false;
  List<AvatarReviewEntry>? _rows;
  String? _next;
  int? _previewPercent;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _run(_policy);
    });
  }

  Future<Map<String, Object?>> _request(
    String op, [
    Map<String, Object?> fields = const {},
  ]) async {
    if (!mounted || !widget.connection.administrator) {
      throw StateError('session');
    }
    final reply = await widget.connection.manageAdministrator(
      moderation: {'operation': op, ...fields},
    );
    if (reply == null || !mounted) throw StateError('session');
    return reply;
  }

  Future<void> _run(Future<void> Function() work) async {
    if (_working) return;
    final owner = widget.connection.session;
    setState(() => _working = true);
    try {
      await work();
    } catch (error) {
      if (!mounted || widget.connection.session != owner) return;
      final s = widget.strings;
      final message = switch (error) {
        PlatformException(
          code: 'profile_submission_changed' || 'profile_policy_changed',
        ) =>
          s.profileModerationChanged,
        PlatformException(code: 'account_busy') => s.profileModerationBusy,
        PlatformException(code: 'account_management_timeout') =>
          s.accountManagementTimeout,
        PlatformException(code: 'account_management_unknown') =>
          s.accountManagementUnknown,
        FormatException(message: 'words') => s.nicknameWordsInvalid,
        _ => s.accountManagementFailed,
      };
      await showClientError(context, s, message);
      if (mounted &&
          widget.connection.session == owner &&
          error is PlatformException &&
          (error.code == 'profile_policy_changed' ||
              error.code == 'profile_submission_changed')) {
        try {
          if (error.code == 'profile_policy_changed') {
            await _policy();
          } else {
            await _queue();
          }
        } catch (_) {
          if (mounted) {
            await showClientError(context, s, s.accountManagementFailed);
          }
        }
      }
    } finally {
      if (mounted) {
        setState(() {
          _working = false;
          _previewPercent = null;
        });
      }
    }
  }

  Future<void> _policy({
    bool? review,
    bool? filter,
    List<String>? words,
  }) async {
    final save = review != null || filter != null || words != null;
    final result = save
        ? await _request('configure', {
            'revision': _revision,
            'avatar_review': review ?? _avatar,
            'nickname_filter': filter ?? _filter,
            'words': words ?? _words,
          })
        : await _request('policy');
    if (result
        case {
          'revision': final int revision,
          'avatar_review': final bool avatar,
          'nickname_filter': final bool filter,
          'words': final List list,
        }
        when revision >= 0 &&
            list.length <= 32 &&
            list.every((w) => w is String && utf8.encode(w).length <= 48)) {
      setState(() {
        _revision = revision;
        _avatar = avatar;
        _filter = filter;
        _words = List<String>.from(list);
      });
    } else {
      throw const FormatException('profile_policy');
    }
  }

  Future<void> _editWords() async {
    final s = widget.strings;
    final owner = widget.connection.session;
    final words = await showDialog<List<String>>(
      context: context,
      builder: (_) => _NicknameWords(initial: _words, strings: s),
    );
    if (widget.connection.session != owner) return;
    if (mounted && words != null) await _policy(words: words);
  }

  Future<void> _queue({String? after}) async {
    final page = await widget.connection.avatarReviewPage(after: after);
    if (!mounted || page == null) return;
    setState(() {
      if (after == null) {
        _selected.clear();
        if (page.rows.length < 2) _selecting = false;
      }
      _rows = [if (after != null) ...?_rows, ...page.rows];
      _next = page.next;
    });
  }

  Future<AccountAvatarImage> _loadAvatar(
    AvatarReviewEntry row,
    int previousBytes,
    int totalBytes,
  ) async {
    final bytes = Uint8List(row.bytes);
    for (var offset = 0; offset < bytes.length;) {
      final result = await _request('preview', {
        'user': row.user,
        'submission': row.id,
        'offset': offset,
      });
      if (result['submission'] != row.id ||
          result['offset'] != offset ||
          result['pixels'] is! String) {
        throw const FormatException('profile_preview');
      }
      final part = base64Decode(result['pixels'] as String);
      if (part.length != (bytes.length - offset).clamp(0, _chunkSize)) {
        throw const FormatException('profile_chunk');
      }
      bytes.setAll(offset, part);
      offset += part.length;
      setState(
        () => _previewPercent = 100 * (previousBytes + offset) ~/ totalBytes,
      );
    }
    return AccountAvatarImage.decode(bytes);
  }

  Future<void> _review(List<AvatarReviewEntry> rows) async {
    if (rows.isEmpty || rows.length > _batchLimit) return;
    final owner = widget.connection.session;
    final avatars = <AccountAvatarImage>[];
    final total = rows.fold<int>(0, (n, row) => n + row.bytes);
    setState(() => _previewPercent = 0);
    var completed = 0;
    try {
      var loaded = 0;
      for (final row in rows) {
        avatars.add(await _loadAvatar(row, loaded, total));
        loaded += row.bytes;
      }
      if (!mounted) return;
      final s = widget.strings;
      final route = DialogRoute<bool>(
        context: context,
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
                      color: Theme.of(context).colorScheme.surfaceContainerLow,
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
      );
      final decision = await Navigator.of(
        context,
        rootNavigator: true,
      ).push(route);
      await route.completed;
      if (!mounted || decision == null || widget.connection.session != owner) {
        return;
      }
      for (final row in rows) {
        final receipt = await _request('decide', {
          'user': row.user,
          'submission': row.id,
          'approve': decision,
        });
        if (receipt['submission'] != row.id ||
            receipt['approved'] != decision) {
          throw const FormatException('profile_decision');
        }
        completed++;
        _selected.remove(row.id);
      }
      if (mounted) setState(() => _selecting = false);
      await _queue();
    } catch (error) {
      if (completed > 0 &&
          rows.length > 1 &&
          mounted &&
          widget.connection.session == owner) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          s.reviewPartial(completed, rows.length),
        );
        if (mounted && widget.connection.session == owner) await _queue();
        return;
      }
      rethrow;
    } finally {
      for (final avatar in avatars) {
        avatar.dispose();
      }
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final busy = _working || widget.connection.busy;
    final loaded = _revision != null;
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
          onChanged: busy || !loaded ? null : change,
        ),
        Align(alignment: AlignmentDirectional.centerEnd, child: action),
      ],
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      children: [
        Text(
          s.profileModeration,
          style: Theme.of(context).textTheme.titleMedium,
        ),
        if (!loaded) ...[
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
            _avatar,
            (value) => _run(() => _policy(review: value)),
            TextButton.icon(
              icon: Icon(_queueOpen ? Icons.expand_less : Icons.expand_more),
              label: Text(s.avatarReviewQueue),
              onPressed: busy
                  ? null
                  : () {
                      setState(() => _queueOpen = !_queueOpen);
                      if (_queueOpen) _run(_queue);
                    },
            ),
            count: widget.connection.pendingAvatarSubmissions.length,
          ),
          if (_queueOpen) ...[
            if (_previewPercent != null && _previewPercent! < 100)
              LinearProgressIndicator(value: _previewPercent! / 100),
            if (_rows?.isEmpty == true)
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
            _filter,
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
      final result = await pickWordList(items: 32, wordBytes: 48);
      if (mounted && result != null) {
        if (!_valid(result)) throw const FormatException('words');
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

  bool _valid(List<String> words) =>
      words.length <= 32 &&
      words.every((w) => utf8.encode(w).length <= 48 && validNickname('x$w')) &&
      words.map(foldNickname).toSet().length == words.length;

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    return AlertDialog(
      scrollable: true,
      title: Text(s.editNicknameWords),
      content: SizedBox(
        width: 360,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.end,
          children: [
            TextField(
              controller: _draft,
              minLines: 3,
              maxLines: 7,
              decoration: InputDecoration(
                labelText: s.nicknameWords,
                helperText: s.nicknameWordsHint,
                helperMaxLines: 3,
              ),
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
                  if (!_valid(words)) {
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
