import 'dart:async';

import 'package:flutter/gestures.dart' show PointerDeviceKind;
import 'package:material_ui/material_ui.dart';

import '../strings.dart';

enum NoticeKind { information, warning, error }

enum ErrorPresentation { dialog, timedToast, dismissibleToast }

void showClientSuccess(BuildContext context, String message) {
  final colors = Theme.of(context).colorScheme;
  ScaffoldMessenger.maybeOf(context)?.showSnackBar(
    SnackBar(
      behavior: SnackBarBehavior.floating,
      width: (MediaQuery.sizeOf(context).width * 0.66).clamp(0.0, 420.0),
      duration: const Duration(seconds: 3),
      backgroundColor: colors.primaryContainer,
      content: Row(
        spacing: 10,
        children: [
          Icon(Icons.check_circle_outline, color: colors.onPrimaryContainer),
          Expanded(
            child: Text(
              message,
              style: TextStyle(color: colors.onPrimaryContainer),
            ),
          ),
        ],
      ),
    ),
  );
}

final _toastQueues = Expando<_ErrorToastQueue>();
final _toastLineBreak = RegExp(r'\s*[\r\n\u2028\u2029]+\s*');

typedef _ErrorToast = ({
  String message,
  bool persistent,
  ClientStrings strings,
  Color foreground,
  Color background,
});

class _ErrorToastQueue {
  static const _maxPending = 8;
  final _pending = <_ErrorToast>[];
  final _pendingCount = ValueNotifier(0);
  _ErrorToast? _current;
  _ErrorToast? _overflow;
  int _overflowCount = 0;

  void add(ScaffoldMessengerState messenger, _ErrorToast toast) {
    final current = _current;
    if (current?.message == toast.message &&
        (current!.persistent || !toast.persistent)) {
      return;
    }
    final duplicate = _pending.indexWhere(
      (entry) => entry.message == toast.message,
    );
    if (duplicate >= 0) {
      if (_pending[duplicate].persistent || !toast.persistent) return;
      _pending.removeAt(duplicate);
    }
    if (_pending.length == _maxPending) {
      final replace = toast.persistent
          ? _pending.lastIndexWhere((entry) => !entry.persistent)
          : -1;
      final excluded = replace < 0 ? toast : _pending.removeAt(replace);
      if (_overflow?.persistent != true) _overflow = excluded;
      _overflowCount++;
      if (replace < 0) {
        _updateCount();
        return;
      }
    }
    final firstTimed = toast.persistent
        ? _pending.indexWhere((entry) => !entry.persistent)
        : -1;
    _pending.insert(firstTimed < 0 ? _pending.length : firstTimed, toast);
    _showNext(messenger);
    _updateCount();
  }

  void _updateCount() {
    _pendingCount.value = _pending.length + _overflowCount;
  }

  void _showNext(ScaffoldMessengerState messenger) {
    if (!messenger.mounted || _current != null) return;
    final overflow = _overflow;
    final _ErrorToast toast;
    if (_pending.isNotEmpty) {
      toast = _pending.removeAt(0);
    } else if (overflow != null) {
      toast = (
        message: overflow.strings.errorToastOverflow(_overflowCount),
        persistent: overflow.persistent,
        strings: overflow.strings,
        foreground: overflow.foreground,
        background: overflow.background,
      );
      _overflow = null;
      _overflowCount = 0;
    } else {
      return;
    }
    _current = toast;
    final controller = messenger.showSnackBar(
      SnackBar(
        behavior: SnackBarBehavior.fixed,
        duration: const Duration(seconds: 4),
        persist: toast.persistent,
        showCloseIcon: toast.persistent,
        closeIconColor: toast.foreground,
        dismissDirection: toast.persistent ? DismissDirection.none : null,
        backgroundColor: toast.background,
        content: ValueListenableBuilder<int>(
          valueListenable: _pendingCount,
          builder: (context, count, _) => Row(
            spacing: 8,
            children: [
              if (count > 0)
                Semantics(
                  label: toast.strings.errorToastCount(count + 1),
                  excludeSemantics: true,
                  child: DecoratedBox(
                    decoration: BoxDecoration(
                      color: toast.foreground.withValues(alpha: 0.12),
                      borderRadius: BorderRadius.circular(6),
                    ),
                    child: Padding(
                      padding: const EdgeInsets.symmetric(horizontal: 6),
                      child: Text(
                        '${count + 1}',
                        style: TextStyle(
                          color: toast.foreground,
                          fontWeight: FontWeight.w700,
                        ),
                      ),
                    ),
                  ),
                ),
              Expanded(
                child: ScrollConfiguration(
                  behavior: ScrollConfiguration.of(context).copyWith(
                    dragDevices: {
                      ...ScrollConfiguration.of(context).dragDevices,
                      PointerDeviceKind.mouse,
                    },
                  ),
                  child: SingleChildScrollView(
                    key: ValueKey(toast.message),
                    scrollDirection: Axis.horizontal,
                    child: Text(
                      toast.message,
                      maxLines: 1,
                      softWrap: false,
                      style: TextStyle(color: toast.foreground),
                    ),
                  ),
                ),
              ),
            ],
          ),
        ),
      ),
    );
    unawaited(
      controller.closed.then((_) {
        _current = null;
        _showNext(messenger);
        _updateCount();
      }),
    );
  }
}

Future<void> showClientError(
  BuildContext context,
  ClientStrings strings,
  String message, {
  String? title,
  ErrorPresentation presentation = ErrorPresentation.dialog,
}) async {
  final messenger =
      presentation != ErrorPresentation.dialog &&
          ModalRoute.of(context) is! PopupRoute
      ? ScaffoldMessenger.maybeOf(context)
      : null;
  if (messenger != null) {
    final colors = Theme.of(context).colorScheme;
    final queue = _toastQueues[messenger] ??= _ErrorToastQueue();
    queue.add(messenger, (
      message: message.replaceAll(_toastLineBreak, ' · '),
      persistent: presentation == ErrorPresentation.dismissibleToast,
      strings: strings,
      foreground: colors.onErrorContainer,
      background: colors.errorContainer,
    ));
    return;
  }
  await showClientNotice(
    context,
    kind: NoticeKind.error,
    title: title ?? strings.errorTitle,
    message: message,
    dismissLabel: strings.close,
  );
}

/// Closing or dismissing the dialog never confirms an operation.
Future<bool?> showClientNotice(
  BuildContext context, {
  required NoticeKind kind,
  required String title,
  required String message,
  required String dismissLabel,
  String? confirmLabel,
  Key? confirmKey,
  Duration? timeout,
}) async {
  Widget buildDialog(BuildContext dialog) {
    final colors = Theme.of(dialog).colorScheme;
    final (icon, color) = switch (kind) {
      NoticeKind.information => (Icons.info_outline, colors.primary),
      NoticeKind.warning => (Icons.warning_amber_rounded, colors.tertiary),
      NoticeKind.error => (Icons.error_outline, colors.error),
    };
    return AlertDialog(
      scrollable: true,
      title: Row(
        spacing: 12,
        children: [
          ExcludeSemantics(child: Icon(icon, color: color)),
          Expanded(child: Text(title)),
        ],
      ),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 400),
        child: Text(message),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(dialog, false),
          child: Text(dismissLabel),
        ),
        if (confirmLabel != null)
          FilledButton(
            key: confirmKey,
            onPressed: () => Navigator.pop(dialog, true),
            child: Text(confirmLabel),
          ),
      ],
    );
  }

  if (timeout == null) {
    return showDialog<bool>(context: context, builder: buildDialog);
  }
  final navigator = Navigator.of(context, rootNavigator: true);
  final route = DialogRoute<bool>(context: context, builder: buildDialog);
  final timer = Timer(timeout, () {
    if (route.isActive) navigator.removeRoute(route);
  });
  try {
    return await navigator.push(route);
  } finally {
    timer.cancel();
  }
}
