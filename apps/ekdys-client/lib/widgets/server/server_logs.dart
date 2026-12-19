import 'dart:async';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../strings.dart';
import '../search_input.dart';
import 'server_admin_dialog.dart';
import 'server_log_console.dart';

class ServerLogs extends StatefulWidget {
  const ServerLogs({
    super.key,
    required this.connection,
    required this.strings,
  });

  final AccountConnection connection;
  final ClientStrings strings;

  @override
  State<ServerLogs> createState() => _ServerLogsState();
}

class _ServerLogsState extends State<ServerLogs> {
  late final ServerManagement _management;
  late final AppLifecycleListener _lifecycle;
  Timer? _timer;
  Future<void>? _reading;
  bool _paused = false;
  bool _atTop = true;
  bool _reviewing = false;
  bool _visible = true;
  bool _routeActive = true;
  int _idleReads = 0;
  Duration? _retryAfter;
  String? _liveError;
  final _search = TextEditingController();
  final _scroll = ScrollController();
  final _cursors = <int>[];
  ServerLogPage? _page;
  ServerLogLevel? _level;
  DateTimeRange? _range;
  ServerLogFilter _filter = const ServerLogFilter();
  String? _error;
  bool _loading = false;
  bool get _pendingSearch => _search.text.trim() != _filter.query;
  bool get _following =>
      !_paused && _atTop && _cursors.isEmpty && !_pendingSearch;
  bool get _canRead =>
      mounted &&
      _visible &&
      _routeActive &&
      _following &&
      !_loading &&
      !_reviewing &&
      widget.connection.management == _management;

  @override
  void initState() {
    super.initState();
    _management = widget.connection.management!;
    _scroll.addListener(_positionChanged);
    _visible = switch (WidgetsBinding.instance.lifecycleState) {
      null || AppLifecycleState.resumed || AppLifecycleState.inactive => true,
      _ => false,
    };
    _lifecycle = AppLifecycleListener(
      onHide: () {
        _visible = false;
        _timer?.cancel();
      },
      onShow: () {
        _visible = true;
        _idleReads = 0;
        _schedule();
      },
    );
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _load();
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    final active =
        ModalRoute.isCurrentOf(context) != false &&
        TickerMode.valuesOf(context).enabled;
    if (_routeActive != active) {
      _routeActive = active;
      if (active) _idleReads = 0;
      _schedule();
    }
  }

  void _positionChanged() {
    final atTop = _scroll.position.extentBefore == 0;
    if (atTop == _atTop) return;
    setState(() => _atTop = atTop);
    if (atTop) _idleReads = 0;
    _schedule();
  }

  void _schedule() {
    _timer?.cancel();
    if (!_canRead || _reading != null) return;
    final interval = _page?.pollAfter;
    if (interval == null && _page != null) return;
    final delay = _retryAfter ?? interval ?? const Duration(seconds: 2);
    // The server reserves management capacity. Idle feeds and slow transports use less.
    final idle = Duration(milliseconds: 500 << _idleReads);
    _timer = Timer(delay > idle ? delay : idle, () {
      if (!_canRead) return;
      if (widget.connection.busy) {
        _schedule();
        return;
      }
      _retryAfter = null;
      _reading = _readLatest().whenComplete(() {
        _reading = null;
        _schedule();
      });
    });
  }

  Future<void> _readLatest() async {
    final current = _page;
    try {
      final next = await _management.logs(
        current: current,
        filter: _filter,
        background: true,
      );
      if (!_canRead || next == null) return;
      final changed = next.revision != current?.revision;
      _idleReads = changed ? 0 : (_idleReads + 1).clamp(0, 3);
      if (changed || _liveError != null) {
        setState(() {
          _page = next;
          _liveError = null;
        });
      }
    } on Exception catch (error) {
      if (!_canRead) return;
      _idleReads = (_idleReads + 1).clamp(0, 3);
      final message = _readError(error, widget.strings.logReconnecting);
      if (_liveError != message) setState(() => _liveError = message);
    }
  }

  String _readError(Exception error, String fallback) {
    final s = widget.strings;
    if (error is! PlatformException) return fallback;
    switch (error.code) {
      case 'management_rate_limited':
        if (error.details case final Duration delay) _retryAfter = delay;
        return s.logRateLimited;
      case 'management_log_expired':
        return s.logExpired;
      case 'management_log_unavailable':
        return s.logUnavailable;
      default:
        return fallback;
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    _lifecycle.dispose();
    _search.dispose();
    _scroll.dispose();
    super.dispose();
  }

  Future<void> _load({int direction = 0}) async {
    if (_loading) return;
    _timer?.cancel();
    final s = widget.strings;
    final before = switch (direction) {
      1 => _page!.page,
      -1 when _cursors.length > 1 => _cursors[_cursors.length - 2],
      _ => null,
    };
    setState(() {
      _loading = true;
      _error = null;
      _liveError = null;
      _retryAfter = null;
      _idleReads = 0;
      _atTop = true;
      if (direction == 0) {
        final end = _range?.end;
        _filter = ServerLogFilter(
          query: _search.text.trim(),
          level: _level,
          from:
              _range?.start.isBefore(DateTime.fromMillisecondsSinceEpoch(0)) ==
                  true
              ? DateTime.fromMillisecondsSinceEpoch(0)
              : _range?.start,
          until: end == null
              ? null
              : DateTime(end.year, end.month, end.day + 1),
        );
        _page = null;
        _cursors.clear();
      }
    });
    try {
      if (_reading case final pending?) await pending;
      if (!mounted) return;
      final page = await _management.logs(before: before, filter: _filter);
      if (!mounted) return;
      if (page == null) {
        _liveError = s.accountManagementFailed;
      } else {
        if (direction == 1) _cursors.add(before!);
        if (direction == -1) _cursors.removeLast();
        _page = page;
        if (_scroll.hasClients) _scroll.jumpTo(0);
      }
    } on Exception catch (error) {
      _liveError = _readError(error, s.accountManagementFailed);
    } finally {
      if (mounted) setState(() => _loading = false);
      _schedule();
    }
  }

  Future<void> _pickDates() async {
    final range = await showDateRangePicker(
      context: context,
      initialDateRange: _range,
      firstDate: DateTime(1970),
      lastDate: DateTime.now(),
    );
    if (mounted && range != null) {
      _range = range;
      await _load();
    }
  }

  String _dates() {
    final range = _range;
    if (range == null) return widget.strings.logAllDates;
    final local = MaterialLocalizations.of(context);
    return '${local.formatShortDate(range.start)} – ${local.formatShortDate(range.end)}';
  }

  Future<void> _clear(String level) async {
    final session = widget.connection.session;
    if (session == null || _pendingSearch || _loading || _reviewing) return;
    _timer?.cancel();
    _reviewing = true;
    final s = widget.strings;
    final filter = _filter;
    setState(() {
      _loading = true;
      _error = null;
    });
    var refresh = false;
    try {
      if (_reading case final pending?) await pending;
      if (!mounted) return;
      final review = await _management.reviewLogCleanup(filter);
      if (!mounted) return;
      if (review == null || review.count == 0) {
        _error = review == null ? s.accountManagementFailed : s.logEmpty;
        return;
      }
      final scope = [
        _dates(),
        level,
        if (filter.query.isNotEmpty) filter.query,
      ].join(' · ');
      setState(() => _loading = false);
      final confirmed = await showServerAdminDialog<bool>(
        context,
        widget.connection,
        session,
        AlertDialog(
          scrollable: true,
          title: Text(s.logCleanup),
          content: Text('${s.logCleanupPrompt(review.count)}\n\n$scope'),
          actions: [
            TextButton(
              onPressed: () => Navigator.pop(context),
              child: Text(s.cancel),
            ),
            FilledButton(
              style: FilledButton.styleFrom(
                backgroundColor: Theme.of(context).colorScheme.error,
              ),
              onPressed: () => Navigator.pop(context, true),
              child: Text(s.logCleanup),
            ),
          ],
        ),
      );
      if (!mounted || confirmed != true) return;
      setState(() => _loading = true);
      refresh = await _management.clearLogs(filter, review) == true;
      if (!refresh) _error = s.accountManagementFailed;
    } on PlatformException catch (error) {
      _error = switch (error.code) {
        'management_log_changed' => s.logChanged,
        'management_log_cleanup_unknown' => s.logCleanupUnknown,
        'management_log_unavailable' => s.logUnavailable,
        'account_management_unknown' => s.accountManagementUnknown,
        _ => s.accountManagementFailed,
      };
    } on FormatException {
      _error = s.accountManagementFailed;
    } finally {
      _reviewing = false;
      if (mounted) setState(() => _loading = false);
      _schedule();
    }
    if (mounted && refresh) await _load();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final page = _page;
    final levels = {
      null: s.logLevelAll,
      ServerLogLevel.info: s.logLevelInfo,
      ServerLogLevel.warn: s.logLevelWarn,
      ServerLogLevel.error: s.logLevelError,
    };
    return LayoutBuilder(
      builder: (context, constraints) {
        final compact =
            constraints.maxWidth < MediaQuery.textScalerOf(context).scale(600);
        final inset = compact ? 10.0 : 18.0;
        return Padding(
          padding: EdgeInsets.fromLTRB(inset, inset, inset, 4),
          child: Column(
            children: [
              Row(
                spacing: compact ? 0 : 8,
                children: [
                  Expanded(
                    child: SearchInput(
                      label: compact ? s.logSearchShort : s.searchServerLogs,
                      controller: _search,
                      enabled: !_loading,
                      onChanged: (_) {
                        setState(() {});
                        _schedule();
                      },
                      onSearch: _load,
                    ),
                  ),
                  PopupMenuButton<int>(
                    tooltip: levels[_level],
                    enabled: !_loading,
                    initialValue: levels.keys.toList().indexOf(_level),
                    onSelected: (index) {
                      _level = levels.keys.elementAt(index);
                      _load();
                    },
                    itemBuilder: (_) => [
                      for (final (index, label) in levels.values.indexed)
                        PopupMenuItem(value: index, child: Text(label)),
                    ],
                    child: Padding(
                      padding: const EdgeInsets.symmetric(
                        vertical: 12,
                        horizontal: 4,
                      ),
                      child: Row(
                        spacing: 6,
                        children: [
                          Icon(
                            Icons.filter_list,
                            size: 20,
                            color: _level == null
                                ? null
                                : Theme.of(context).colorScheme.primary,
                          ),
                          if (!compact) Text(levels[_level]!),
                        ],
                      ),
                    ),
                  ),
                  IconButton(
                    tooltip: s.logDateRange,
                    onPressed: _loading ? null : _pickDates,
                    icon: const Icon(Icons.date_range_outlined),
                  ),
                  if (page == null || page.pollAfter != null)
                    IconButton(
                      tooltip: _following ? s.logPause : s.logFollow,
                      icon: Icon(
                        _following
                            ? Icons.pause_circle_outline
                            : Icons.play_circle_outline,
                      ),
                      onPressed: _loading || _pendingSearch
                          ? null
                          : () {
                              if (_following) {
                                setState(() => _paused = true);
                                _timer?.cancel();
                              } else {
                                _paused = false;
                                _load();
                              }
                            },
                    ),
                ],
              ),
              if (_range != null || compact && _level != null)
                Align(
                  alignment: AlignmentDirectional.centerStart,
                  child: Wrap(
                    spacing: 8,
                    children: [
                      if (compact && _level != null)
                        InputChip(
                          label: Text(levels[_level]!),
                          onDeleted: _loading
                              ? null
                              : () {
                                  _level = null;
                                  _load();
                                },
                        ),
                      if (_range != null)
                        InputChip(
                          label: Text(_dates()),
                          onDeleted: _loading
                              ? null
                              : () {
                                  _range = null;
                                  _load();
                                },
                        ),
                    ],
                  ),
                ),
              const SizedBox(height: 10),
              if (_loading) const LinearProgressIndicator(),
              if (_error ??
                      _liveError ??
                      (page?.writeFailed == true ? s.logWriteFailed : null)
                  case final message?)
                Padding(
                  padding: const EdgeInsets.only(bottom: 8),
                  child: Text(
                    message,
                    style: TextStyle(
                      color: Theme.of(context).colorScheme.error,
                    ),
                  ),
                ),
              Expanded(
                child: ServerLogConsole(
                  controller: _scroll,
                  page: page,
                  strings: s,
                  compact: compact,
                  filtered:
                      _level != null ||
                      _filter.query.isNotEmpty ||
                      _range != null,
                ),
              ),
              Row(
                children: [
                  IconButton(
                    tooltip: s.logCleanup,
                    icon: const Icon(Icons.delete_outline, size: 20),
                    onPressed:
                        _loading ||
                            _pendingSearch ||
                            page == null ||
                            page.entries.isEmpty
                        ? null
                        : () => _clear(levels[_level]!),
                  ),
                  Expanded(
                    child: Text(
                      page == null ? '' : s.logCount(page.entries.length),
                      style: Theme.of(context).textTheme.bodySmall,
                    ),
                  ),
                  TextButton.icon(
                    onPressed:
                        !_loading && !_pendingSearch && _cursors.isNotEmpty
                        ? () => _load(direction: -1)
                        : null,
                    icon: const Icon(Icons.chevron_left, size: 18),
                    label: Text(s.logNewer),
                  ),
                  TextButton.icon(
                    onPressed:
                        !_loading && !_pendingSearch && page?.more == true
                        ? () => _load(direction: 1)
                        : null,
                    iconAlignment: IconAlignment.end,
                    icon: const Icon(Icons.chevron_right, size: 18),
                    label: Text(s.logOlder),
                  ),
                ],
              ),
            ],
          ),
        );
      },
    );
  }
}
