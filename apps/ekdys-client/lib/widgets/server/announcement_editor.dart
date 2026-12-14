import '../client_notice.dart';

import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import '../../bridge/server_announcement.dart';
import '../../bridge/account_connection.dart';
import '../../strings.dart';
import 'announcement_surface.dart';
import 'server_user_list.dart';

class AnnouncementEditor extends StatefulWidget {
  const AnnouncementEditor({
    super.key,
    required this.connection,
    required this.strings,
    required this.busy,
    required this.onCancel,
    required this.onSubmit,
    this.maintenance = false,
    this.initial,
  });

  final ClientStrings strings;
  final bool maintenance;
  final Map<String, Object?>? initial;
  final AccountConnection connection;
  final bool busy;
  final VoidCallback onCancel;
  final ValueChanged<Map<String, Object?>> onSubmit;

  @override
  State<AnnouncementEditor> createState() => _AnnouncementEditorState();
}

class _AnnouncementEditorState extends State<AnnouncementEditor> {
  AnnouncementStyle _style = AnnouncementStyle.dialog;
  AnnouncementTrigger _trigger = AnnouncementTrigger.immediate;
  DateTime? _at;
  bool _invalidLocalTime = false;
  String _text = '';
  String _title = '';
  bool _targeted = false;
  final _recipients = <String>{};

  @override
  void initState() {
    super.initState();
    final draft = widget.initial;
    if (draft == null) return;
    _style = AnnouncementStyle.values.byName(draft['style'] as String);
    _title = draft['title'] as String;
    _text = draft['text'] as String;
    _trigger = AnnouncementTrigger.values.firstWhere(
      (t) => t.wire == draft['trigger'],
    );
    if (draft['at'] case final int millis) {
      _at = DateTime.fromMillisecondsSinceEpoch(millis);
    }
    if (draft['recipients'] case final List ids) {
      _targeted = true;
      _recipients.addAll(ids.cast<String>());
    }
  }

  Future<void> _chooseTime() async {
    final now = DateTime.now();
    final current = _at ?? now.add(const Duration(minutes: 5));
    final last = DateTime(2099, 12, 31);
    final date = await showDatePicker(
      context: context,
      initialDate: current.isBefore(now) ? now : current,
      firstDate: now,
      lastDate: last,
    );
    if (!mounted || date == null) return;
    final time = await showTimePicker(
      context: context,
      initialTime: TimeOfDay.fromDateTime(current),
    );
    if (!mounted || time == null) return;
    final selected = DateTime(
      date.year,
      date.month,
      date.day,
      time.hour,
      time.minute,
    );
    setState(() {
      _invalidLocalTime =
          selected.day != date.day ||
          selected.hour != time.hour ||
          selected.minute != time.minute;
      _at = _invalidLocalTime ? null : selected;
    });
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final at = _at;
    final past = _trigger.timed && at != null && !at.isAfter(DateTime.now());
    final canTarget =
        widget.connection.management?.status['userDirectory'] == true;
    final ready =
        !widget.busy &&
        _title.isNotEmpty &&
        _text.isNotEmpty &&
        (!_targeted || (canTarget && _recipients.isNotEmpty)) &&
        (!_trigger.timed || at != null || _invalidLocalTime);
    final issues = [
      if (_title.isNotEmpty && !validAnnouncementTitle(_title))
        s.announcementTitleInvalid,
      if (_text.isNotEmpty && !_style.accepts(_text))
        s.announcementTooLong(_style.maxBytes),
      if (_trigger.timed && (past || _invalidLocalTime))
        _invalidLocalTime
            ? s.announcementLocalTimeInvalid
            : s.announcementFuture,
    ];
    final editor = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 16,
      children: [
        TextFormField(
          initialValue: _title,
          key: const ValueKey('announcement-title'),
          enabled: !widget.busy,
          maxLength: maxAnnouncementTitleBytes,
          decoration: InputDecoration(
            labelText: s.announcementTitle,
            border: const OutlineInputBorder(),
            filled: true,
            counterText:
                '${utf8.encode(_title).length} / $maxAnnouncementTitleBytes B',
          ),
          onChanged: (value) => setState(() => _title = value.trim()),
        ),
        TextFormField(
          initialValue: _text,
          key: const ValueKey('announcement-content'),
          enabled: !widget.busy,
          minLines: 4,
          maxLines: 7,
          maxLength: AnnouncementStyle.dialog.maxBytes,
          decoration: InputDecoration(
            alignLabelWithHint: true,
            labelText: s.announcementText,
            border: const OutlineInputBorder(),
            filled: true,
            counterText: '${utf8.encode(_text).length} / ${_style.maxBytes} B',
          ),
          onChanged: (text) => setState(() => _text = text.trim()),
        ),
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 6,
          children: [
            Text(s.announcementFormat, style: theme.textTheme.labelLarge),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              children: [
                for (final style in AnnouncementStyle.values)
                  ChoiceChip(
                    avatar: Icon(announcementIcon(style), size: 16),
                    label: Text(announcementStyleLabel(s, style)),
                    selected: _style == style,
                    showCheckmark: false,
                    onSelected: widget.busy
                        ? null
                        : (_) => setState(() => _style = style),
                  ),
              ],
            ),
          ],
        ),
        Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 8,
          children: [
            Text(s.announcementAudience, style: theme.textTheme.labelLarge),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              children: [
                ChoiceChip(
                  label: Text(s.announcementAllUsers),
                  selected: !_targeted,
                  onSelected: widget.busy
                      ? null
                      : (_) => setState(() => _targeted = false),
                ),
                ChoiceChip(
                  label: Text(s.announcementSelectedUsers),
                  selected: _targeted,
                  onSelected: widget.busy || !canTarget
                      ? null
                      : (_) => setState(() => _targeted = true),
                ),
              ],
            ),
            if (_targeted && canTarget) ...[
              Text(s.announcementRecipientCount(_recipients.length)),
              ServerUserList(
                connection: widget.connection,
                strings: s,
                selected: _recipients,
                onSelection: (id, selected) => setState(() {
                  if (selected) {
                    _recipients.add(id);
                  } else {
                    _recipients.remove(id);
                  }
                }),
              ),
            ],
          ],
        ),
        Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 6,
          children: [
            Text(s.announcementDelivery, style: theme.textTheme.labelLarge),
            Wrap(
              spacing: 8,
              runSpacing: 6,
              children: [
                for (final trigger
                    in widget.maintenance
                        ? [
                            AnnouncementTrigger.immediate,
                            AnnouncementTrigger.scheduled,
                          ]
                        : AnnouncementTrigger.values)
                  ChoiceChip(
                    label: Text(announcementTriggerLabel(s, trigger)),
                    selected: _trigger == trigger,
                    onSelected: widget.busy
                        ? null
                        : (_) => setState(() => _trigger = trigger),
                  ),
              ],
            ),
            if (_trigger.timed)
              OutlinedButton.icon(
                onPressed: widget.busy ? null : _chooseTime,
                icon: const Icon(Icons.event_outlined),
                label: Text(
                  at == null
                      ? s.announcementChooseTime
                      : announcementTimeLabel(
                          context,
                          at,
                          daily: _trigger == AnnouncementTrigger.daily,
                        ),
                ),
              ),
          ],
        ),
      ],
    );
    final preview = Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 8,
      children: [
        Text(s.announcementPreview, style: theme.textTheme.labelLarge),
        AnnouncementSurface(
          strings: s,
          style: _style,
          title: _title.isEmpty ? s.announcementTitle : _title,
          publishedAt: _trigger.timed && at != null ? at : DateTime.now(),
          text: _text.isEmpty ? s.announcementText : _text,
        ),
      ],
    );
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 16,
      children: [
        Text(
          widget.maintenance
              ? s.operationAnnouncement
              : s.createAnnouncementRule,
          style: theme.textTheme.titleLarge,
        ),
        if (widget.maintenance) Text(s.operationDeliveryHelp),
        LayoutBuilder(
          builder: (context, constraints) {
            final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
            if (constraints.maxWidth < 680 * scale) {
              return Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 16,
                children: [editor, preview],
              );
            }
            return Row(
              crossAxisAlignment: CrossAxisAlignment.start,
              children: [
                Expanded(flex: 3, child: editor),
                const SizedBox(width: 24),
                Expanded(flex: 2, child: preview),
              ],
            );
          },
        ),
        Align(
          alignment: AlignmentDirectional.centerEnd,
          child: Wrap(
            alignment: WrapAlignment.end,
            spacing: 8,
            runSpacing: 8,
            children: [
              TextButton(
                onPressed: widget.busy ? null : widget.onCancel,
                child: Text(s.cancel),
              ),
              FilledButton.icon(
                onPressed: ready
                    ? () async {
                        if (issues.isNotEmpty) {
                          await showClientError(
                            context,
                            s,
                            issues.join('\n'),
                            title: s.announcementPublish,
                          );
                          return;
                        }
                        widget.onSubmit({
                          'operation': 'create',
                          'style': _style.name,
                          'title': _title,
                          'text': _text,
                          'trigger': _trigger.wire,
                          'at': _trigger.timed
                              ? at!.millisecondsSinceEpoch
                              : null,
                          'recipients': _targeted
                              ? (_recipients.toList()..sort())
                              : null,
                        });
                      }
                    : null,
                icon: const Icon(Icons.send_outlined),
                label: Text(
                  widget.maintenance ? s.save : s.announcementPublish,
                ),
              ),
            ],
          ),
        ),
      ],
    );
  }
}

String announcementTriggerLabel(
  ClientStrings strings,
  AnnouncementTrigger trigger,
) => switch (trigger) {
  AnnouncementTrigger.immediate => strings.announcementImmediate,
  AnnouncementTrigger.scheduled => strings.announcementScheduled,
  AnnouncementTrigger.daily => strings.announcementDaily,
  AnnouncementTrigger.firstConnection => strings.announcementFirstConnection,
};

String announcementTimeLabel(
  BuildContext context,
  DateTime at, {
  required bool daily,
}) {
  final formats = MaterialLocalizations.of(context);
  final time = formats.formatTimeOfDay(TimeOfDay.fromDateTime(at));
  final start = '${formats.formatCompactDate(at)} $time';
  if (!daily) return start;
  final utc = formats.formatTimeOfDay(
    TimeOfDay.fromDateTime(at.toUtc()),
    alwaysUse24HourFormat: true,
  );
  return '$start · $utc UTC';
}
