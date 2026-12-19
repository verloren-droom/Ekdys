import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';

/// Keep private content and any owned images within the session that opened it.
Future<T?> showServerAdminDialog<T>(
  BuildContext context,
  AccountConnection connection,
  int session,
  Widget dialog, {
  bool barrierDismissible = false,
}) async {
  bool current() => connection.administrator && connection.session == session;
  if (!current()) return null;
  final navigator = Navigator.of(context, rootNavigator: true);
  late final DialogRoute<T> route;
  route = DialogRoute<T>(
    context: context,
    themes: InheritedTheme.capture(from: context, to: navigator.context),
    barrierDismissible: barrierDismissible,
    builder: (context) => ListenableBuilder(
      listenable: connection,
      child: dialog,
      builder: (context, child) {
        if (current()) return child!;
        WidgetsBinding.instance.addPostFrameCallback((_) {
          if (route.isActive) route.navigator?.removeRoute(route);
        });
        return const SizedBox.shrink();
      },
    ),
  );
  final result = await navigator.push(route);
  // Popping completes before the last frame of the closing animation.
  await route.completed;
  return current() ? result : null;
}
