import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';

/// A dialog containing private server data belongs to the authenticated session that opened it.
Future<T?> showServerAdminDialog<T>(
  BuildContext context,
  AccountConnection connection,
  int session,
  Widget dialog,
) => showDialog<T>(
  context: context,
  barrierDismissible: false,
  builder: (context) => ListenableBuilder(
    listenable: connection,
    child: dialog,
    builder: (context, child) {
      if (connection.administrator && connection.session == session) {
        return child!;
      }
      final route = ModalRoute.of(context);
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (route != null && route.isActive) {
          route.navigator?.removeRoute(route);
        }
      });
      return const SizedBox.shrink();
    },
  ),
);
