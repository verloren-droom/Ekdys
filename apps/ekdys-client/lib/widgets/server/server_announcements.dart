import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/server_announcement.dart';
import '../../platform/system_notifications.dart';
import '../../strings.dart';
import 'announcement_surface.dart';

class ServerAnnouncements extends StatefulWidget {
  const ServerAnnouncements({
    super.key,
    required this.connection,
    required this.navigator,
    required this.strings,
    required this.child,
    required this.notifications,
    this.canRead,
    this.onPendingChanged,
  });

  final AccountConnection connection;
  final GlobalKey<NavigatorState> navigator;
  final ClientStrings strings;
  final Widget child;
  final bool Function()? canRead;
  final ValueChanged<bool>? onPendingChanged;
  final SystemNotifications notifications;

  @override
  State<ServerAnnouncements> createState() => _ServerAnnouncementsState();
}

enum _DeliveryMode { idle, foreground, background }

class _ServerAnnouncementsState extends State<ServerAnnouncements>
    with WidgetsBindingObserver {
  static const _interval = Duration(seconds: 30);
  static const _backgroundInterval = Duration(minutes: 1);
  static const _toastDuration = Duration(seconds: 8);
  final _clock = WidgetsBinding.instance.samplingClock.stopwatch()..start();
  Duration? _lastRead;
  Timer? _readTimer;
  Timer? _toastTimer;
  int? _session;
  String? _showing;
  String? _acknowledge;
  OverlayEntry? _toast;
  DialogRoute<void>? _dialog;
  bool _reading = false;
  bool _postedNotification = false;
  bool _pausedForNotification = false;
  String? _notifiedOffer;
  int _deliveryGeneration = 0;
  _DeliveryMode _mode = _DeliveryMode.idle;

  _DeliveryMode get _desiredMode {
    if (_session == null) return _DeliveryMode.idle;
    return switch (WidgetsBinding.instance.lifecycleState) {
      null || AppLifecycleState.resumed => _DeliveryMode.foreground,
      AppLifecycleState.hidden ||
      AppLifecycleState.paused => _DeliveryMode.background,
      _ => _DeliveryMode.idle,
    };
  }

  void _clearNotification() {
    _pausedForNotification = false;
    if (!_postedNotification) return;
    _postedNotification = false;
    unawaited(widget.notifications.clear(ClientNotification.announcement));
  }

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    widget.connection.addListener(_accountChanged);
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) _accountChanged();
    });
  }

  void _accountChanged() {
    final account = widget.connection;
    final current = account.administrator || account.id == null
        ? null
        : account.session;
    if (_session == current) return;
    _session = current;
    _lastRead = null;
    widget.onPendingChanged?.call(false);
    _acknowledge = null;
    _notifiedOffer = null;
    _clearPresentation();
    _clearNotification();
    _updateDelivery(reset: true);
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    if (state == AppLifecycleState.inactive) {
      if (_mode == _DeliveryMode.foreground) {
        _readTimer?.cancel();
        _readTimer = null;
      }
      return;
    }
    if (state == AppLifecycleState.resumed &&
        _mode == _DeliveryMode.foreground) {
      _scheduleRead();
      return;
    }
    _updateDelivery();
  }

  void _updateDelivery({bool reset = false}) {
    final mode = _desiredMode;
    if (mode == _mode && !reset) return;
    _mode = mode;
    _deliveryGeneration++;
    _readTimer?.cancel();
    _readTimer = null;
    if (mode != _DeliveryMode.foreground) _clearPresentation();
    if (mode == _DeliveryMode.foreground) _clearNotification();
    _scheduleRead();
  }

  void _scheduleRead({bool defer = false}) {
    final foreground = _mode == _DeliveryMode.foreground;
    if (_mode == _DeliveryMode.idle ||
        _reading ||
        _readTimer != null ||
        _pausedForNotification ||
        (foreground &&
            WidgetsBinding.instance.lifecycleState ==
                AppLifecycleState.inactive)) {
      return;
    }
    final interval = foreground ? _interval : _backgroundInterval;
    final last = _lastRead;
    final wait = defer
        ? interval
        : last == null
        ? Duration.zero
        : last + interval - _clock.elapsed;
    if (wait > Duration.zero) {
      _readTimer = Timer(wait, () {
        _readTimer = null;
        unawaited(_read());
      });
    } else if (foreground) {
      final generation = _deliveryGeneration;
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted &&
            generation == _deliveryGeneration &&
            _readTimer == null) {
          unawaited(_read());
        }
      });
      WidgetsBinding.instance.ensureVisualUpdate();
    } else {
      unawaited(_read());
    }
  }

  bool _current(int session) =>
      mounted && _session == session && widget.connection.session == session;

  Future<void> _read() async {
    final account = widget.connection;
    final session = _session;
    final mode = _mode;
    final generation = _deliveryGeneration;
    if (session == null || mode == _DeliveryMode.idle || _reading) return;
    bool canRead() =>
        _current(session) &&
        generation == _deliveryGeneration &&
        !account.busy &&
        (mode == _DeliveryMode.background
            ? !_pausedForNotification
            : WidgetsBinding.instance.lifecycleState !=
                  AppLifecycleState.inactive) &&
        widget.canRead?.call() != false;
    _reading = true;
    var completed = false;
    try {
      if (!canRead()) return;
      do {
        while (account.pendingAutomation != null) {
          await account.pendingAutomation;
          if (!canRead()) return;
        }
        if (mode == _DeliveryMode.foreground) break;
        final allowed = await widget.notifications.canPost(
          ClientNotification.announcement,
        );
        if (!canRead()) return;
        if (!allowed) {
          _pausedForNotification = true;
          return;
        }
        // Another read can take the channel during the system permission check.
      } while (account.pendingAutomation != null);
      final delivery = await account.readAnnouncement(
        showing: _showing,
        ack: _acknowledge,
      );
      if (delivery == null || !_current(session)) return;
      completed = true;
      // Only a fresh result without a pending offer can defer the next read.
      // An offer still needs presentation on resume or a prompt foreground ack.
      _lastRead = delivery.notice == null ? _clock.elapsed : null;
      _acknowledge = null;
      if (generation != _deliveryGeneration ||
          delivery.active ||
          (mode == _DeliveryMode.foreground &&
              WidgetsBinding.instance.lifecycleState ==
                  AppLifecycleState.inactive)) {
        return;
      }
      final notice = delivery.notice;
      if (mode == _DeliveryMode.foreground) {
        _clearPresentation();
        if (notice != null && _show(notice)) {
          _acknowledge = notice.id;
          await _notify(notice.id, session, mode, generation);
        } else {
          _lastRead = _clock.elapsed;
          widget.onPendingChanged?.call(false);
        }
      } else if (notice != null) {
        await _notify(notice.id, session, mode, generation);
      }
    } on Exception {
      // A failed query never acknowledges the announcement.
    } finally {
      _reading = false;
      if (mounted) {
        _scheduleRead(defer: !completed && generation == _deliveryGeneration);
      }
    }
  }

  Future<void> _notify(
    String offer,
    int session,
    _DeliveryMode mode,
    int generation,
  ) async {
    final notifications = widget.notifications;
    final foreground = mode == _DeliveryMode.foreground;
    if (offer == _notifiedOffer ||
        await notifications.wasTrayAnnouncementNotified(offer)) {
      if (!_current(session)) return;
      _notifiedOffer = offer;
      if (!foreground && generation == _deliveryGeneration) {
        _pausedForNotification = true;
      }
      return;
    }
    if (foreground && !await notifications.requestPermission()) return;
    if (!_current(session) ||
        (!foreground && generation != _deliveryGeneration)) {
      return;
    }
    final strings = widget.strings;
    final posted = await notifications.show(
      ClientNotification.announcement,
      strings.serverAnnouncement,
      strings.announcementNotificationPrompt,
    );
    if (!_current(session)) {
      if (posted) await notifications.clear(ClientNotification.announcement);
      return;
    }
    if (posted) {
      _postedNotification = true;
      _notifiedOffer = offer;
    }
    if (!foreground && generation == _deliveryGeneration) {
      _pausedForNotification = true;
      _readTimer?.cancel();
      _readTimer = null;
      if (posted) {
        widget.onPendingChanged?.call(true);
      }
    } else if (!foreground && posted) {
      _clearNotification();
    }
  }

  bool _show(ServerAnnouncement notice) {
    final navigator = widget.navigator.currentState;
    if (navigator == null || !navigator.mounted) return false;
    if (notice.style == AnnouncementStyle.toast) {
      final overlay = navigator.overlay;
      if (overlay == null) return false;
      final entry = OverlayEntry(
        builder: (context) => _topToast(context, notice),
      );
      _toast = entry;
      _showing = notice.id;
      overlay.insert(entry);
      _toastTimer = Timer(_toastDuration, _clearToast);
    } else {
      final strings = widget.strings;
      final route = DialogRoute<void>(
        context: navigator.context,
        barrierDismissible: true,
        builder: (context) => Dialog(
          backgroundColor: Colors.transparent,
          elevation: 0,
          insetPadding: const EdgeInsets.all(16),
          constraints: const BoxConstraints(maxWidth: 520),
          child: SingleChildScrollView(
            child: AnnouncementSurface(
              style: notice.style,
              title: notice.title,
              publishedAt: notice.publishedAt,
              strings: strings,
              text: notice.text,
            ),
          ),
        ),
      );
      _dialog = route;
      _showing = notice.id;
      unawaited(
        navigator.push(route).whenComplete(() {
          if (_dialog == route) {
            _dialog = null;
            _showing = null;
            widget.onPendingChanged?.call(false);
          }
        }),
      );
    }
    widget.onPendingChanged?.call(true);
    return true;
  }

  void _clearToast({bool notify = true}) {
    _toastTimer?.cancel();
    final entry = _toast;
    _toast = null;
    if (entry != null) {
      _showing = null;
      if (notify) widget.onPendingChanged?.call(false);
    }
    entry?.remove();
    entry?.dispose();
  }

  void _clearPresentation() {
    _clearToast();
    final route = _dialog;
    _dialog = null;
    _showing = null;
    if (route != null) {
      if (route.isActive) route.navigator?.removeRoute(route);
      widget.onPendingChanged?.call(false);
    }
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    widget.connection.removeListener(_accountChanged);
    _readTimer?.cancel();
    _clearNotification();
    _clearToast(notify: false);
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => widget.child;

  Widget _topToast(BuildContext context, ServerAnnouncement notice) =>
      Positioned(
        top: 0,
        left: 0,
        right: 0,
        child: SafeArea(
          bottom: false,
          child: ConstrainedBox(
            constraints: BoxConstraints(
              maxHeight: MediaQuery.sizeOf(context).height * 0.65,
            ),
            child: SingleChildScrollView(
              child: AnnouncementSurface(
                key: const ValueKey('server-announcement-toast'),
                style: AnnouncementStyle.toast,
                title: notice.title,
                publishedAt: notice.publishedAt,
                strings: widget.strings,
                text: notice.text,
                onClose: _clearToast,
              ),
            ),
          ),
        ),
      );
}
