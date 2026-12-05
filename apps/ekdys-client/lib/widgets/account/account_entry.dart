import 'package:material_ui/material_ui.dart';

import '../client_menu_item.dart';

import '../../account/account_avatar.dart';
import '../../strings.dart';
import '../../account/account_action.dart';
import 'account_avatar.dart';
import '../navigation/navigation_entry.dart';
import '../../navigation/navigation_badge.dart';

/// Shows the account action supplied by the application.
class AccountEntry extends StatelessWidget {
  static const _bottomMenuWidth = 200.0;

  const AccountEntry({
    super.key,
    required this.strings,
    required this.onAccountAction,
    this.onUserDetails,
    this.avatar,
    this.accountAction = AccountAction.signIn,
    this.badge,
    this.entries = const [],
    this.compact = false,
    this.sidebar = false,
    this.stacked = false,
    this.openDetailsDirectly = false,
  });
  final ClientStrings strings;
  final VoidCallback onAccountAction;
  final VoidCallback? onUserDetails;
  final AccountAvatarImage? avatar;
  final AccountAction accountAction;
  final NavigationBadge? badge;
  final List<NavigationItem> entries;
  final bool compact;
  final bool sidebar;
  final bool stacked;
  final bool openDetailsDirectly;

  @override
  Widget build(BuildContext context) {
    Widget entry(VoidCallback onPressed) => NavigationEntry(
      key: const ValueKey('account-entry'),
      label: strings.account,
      compact: compact,
      stacked: stacked,
      iconOnly: accountAction == AccountAction.signOut,
      onPressed: onPressed,
      leading: AccountAvatar(label: strings.account, size: 30, avatar: avatar),
      badge: NavigationBadge.combine([
        badge,
        for (final item in entries)
          if (item.id == 'settings' && badge != null)
            if (item.badge?.updateAvailable == true)
              const NavigationBadge(updateAvailable: true)
            else
              null
          else
            item.badge,
      ]),
    );

    return Semantics(
      value: accountAction == AccountAction.signIn
          ? strings.signedOut
          : strings.user,
      child: openDetailsDirectly && onUserDetails != null
          ? entry(onUserDetails!)
          : MenuAnchor(
              crossAxisUnconstrained: false,
              alignmentOffset: sidebar
                  ? const Offset(8, 0)
                  : const Offset(-_bottomMenuWidth - 8, 6),
              style: MenuStyle(
                alignment: sidebar
                    ? AlignmentDirectional.topEnd
                    : AlignmentDirectional.bottomEnd,
                minimumSize: const WidgetStatePropertyAll(Size(176, 0)),
                maximumSize: const WidgetStatePropertyAll(
                  Size(264, double.infinity),
                ),
                fixedSize: sidebar
                    ? null
                    : const WidgetStatePropertyAll(
                        Size.fromWidth(_bottomMenuWidth),
                      ),
              ),
              menuChildren: deferredMenuItems(
                () => [
                  if (onUserDetails case final details?
                      when accountAction == AccountAction.signOut)
                    NavigationMenuItem(
                      key: const ValueKey('account-user-details'),
                      leading: const Icon(
                        Icons.person_outline_rounded,
                        size: 18,
                      ),
                      label: strings.user,
                      onPressed: details,
                      badge: badge,
                    ),
                  NavigationMenuItem(
                    key: ValueKey('account-${accountAction.name}'),
                    leading: Icon(
                      accountAction == AccountAction.signIn
                          ? Icons.login_rounded
                          : Icons.logout_rounded,
                      size: 18,
                    ),
                    label: accountAction.label(strings),
                    onPressed: onAccountAction,
                  ),
                  if (entries.isNotEmpty) const Divider(height: 8),
                  for (final item in entries)
                    NavigationMenuItem(
                      key: ValueKey('account-${item.id}'),
                      leading: NavigationGraphic.item(item, size: 18),
                      label: item.label,
                      onPressed: item.onPressed,
                      badge: item.badge,
                    ),
                ],
              ),
              builder: (context, controller, child) => entry(
                () =>
                    controller.isOpen ? controller.close() : controller.open(),
              ),
            ),
    );
  }
}
