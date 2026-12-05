import '../brand_logo.dart';
import '../../navigation/navigation_badge.dart';
import '../navigation/navigation_badge.dart';

import 'package:material_ui/material_ui.dart';

import '../../bridge/account_connection.dart';
import '../../bridge/cli_connection.dart';
import '../../strings.dart';
import 'server_setup_dialog.dart';
import '../settings/settings_row.dart';

class ServerSettingsRow extends StatelessWidget {
  const ServerSettingsRow({
    super.key,
    required this.account,
    required this.strings,
    this.onRegistrationApplications,
  });

  final AccountConnection account;
  final ClientStrings strings;
  final VoidCallback? onRegistrationApplications;

  @override
  Widget build(BuildContext context) {
    final origin = account.origin;
    if (!CliConnection.supported) {
      return SettingsRow(
        leading: const BrandLogo(BrandLogo.server, size: 20),
        label: Text(strings.server),
        control: Text(
          strings.serverRuntimeUnavailable,
          textAlign: TextAlign.end,
        ),
        wideControl: true,
      );
    }
    return SettingsRow(
      leading: const BrandLogo(BrandLogo.server, size: 20),
      wideControl: true,
      stackOnNarrow: false,
      label: Column(
        key: const ValueKey('server-origin'),
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          Text(strings.server, style: Theme.of(context).textTheme.titleSmall),
          const SizedBox(height: 4),
          Text(
            origin ?? strings.serverNotConfigured,
            maxLines: origin == null ? null : 1,
            overflow: origin == null ? null : TextOverflow.ellipsis,
            style: Theme.of(context).textTheme.bodySmall,
          ),
        ],
      ),
      control: LayoutBuilder(
        builder: (context, bounds) {
          final compact =
              bounds.maxWidth < MediaQuery.textScalerOf(context).scale(225);
          final import = ServerProfileImportButton(
            key: const ValueKey('server-import'),
            connection: account,
            strings: strings,
            compact: compact,
          );
          return Row(
            mainAxisSize: MainAxisSize.min,
            spacing: 8,
            children: [
              if (compact) import else Flexible(child: import),
              Flexible(
                child: NavigationBadgeIcon(
                  badge: NavigationBadge(
                    count: account.pendingRegistrationCount,
                  ),
                  child: OutlinedButton(
                    key: const ValueKey('server-settings'),
                    onPressed: account.busy
                        ? null
                        : () => showServerSetup(
                            context,
                            account,
                            strings,
                            onRegistrationApplications:
                                onRegistrationApplications,
                          ),
                    child: Text(
                      strings.configureServer,
                      textAlign: TextAlign.center,
                    ),
                  ),
                ),
              ),
            ],
          );
        },
      ),
    );
  }
}
