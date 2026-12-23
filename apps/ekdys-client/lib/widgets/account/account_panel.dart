import 'dart:async';
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../../account/account_avatar.dart';
import '../../bridge/account_connection.dart';
import '../../display_text.dart';
import '../../navigation/navigation_badge.dart';
import '../../platform/selected_file.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../brand_logo.dart';
import '../client_notice.dart';
import '../navigation/navigation_badge.dart';
import '../page_layout.dart';
import '../settings/settings_row.dart';
import 'account_avatar.dart';
import 'account_devices.dart';
import 'avatar_crop_dialog.dart';

class AccountPanel extends StatefulWidget {
  const AccountPanel({
    super.key,
    required this.connection,
    required this.owner,
    required this.strings,
    required this.onSignOut,
    this.onSwitchAccount,
    this.onServerManagement,
    this.onAnnouncements,
    this.announcementPending = false,
    this.onChangePassword,
    this.onDeleteAccount,
    this.selectAvatar = selectAccountAvatar,
  });

  final AccountConnection connection;
  final String owner;
  final ClientStrings strings;
  final VoidCallback onSignOut;
  final VoidCallback? onSwitchAccount;
  final VoidCallback? onServerManagement;
  final VoidCallback? onAnnouncements;
  final bool announcementPending;
  final VoidCallback? onChangePassword;
  final Future<void> Function()? onDeleteAccount;
  final Future<Uint8List?> Function({required bool Function() current})
  selectAvatar;

  @override
  State<AccountPanel> createState() => _AccountPanelState();
}

class _AccountPanelState extends State<AccountPanel>
    with WidgetsBindingObserver {
  Timer? _timer;
  bool _detailsOpen = false;
  ProfileModeration? _scheduledStatus;

  void _menuVisibility(bool open) {
    if (!mounted) return;
    _timer?.cancel();
    _timer = null;
    _detailsOpen = open;
    _scheduleStatus(widget.connection.moderation);
  }

  final _sinceRead = Stopwatch()..start();

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
  }

  @override
  void dispose() {
    _timer?.cancel();
    WidgetsBinding.instance.removeObserver(this);
    super.dispose();
  }

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    _timer?.cancel();
    _timer = null;
    if (state == AppLifecycleState.resumed) setState(() {});
  }

  void _scheduleStatus(ProfileModeration? status) {
    if (!identical(_scheduledStatus, status)) {
      _timer?.cancel();
      _timer = null;
      _scheduledStatus = status;
    }
    final ticking =
        status != null && (status.avatarWait > 0 || status.nicknameWait > 0);
    final pending = status?.avatar == ProfileReviewState.pending;
    if (!(ticking || pending) ||
        WidgetsBinding.instance.lifecycleState != AppLifecycleState.resumed) {
      _timer?.cancel();
      _timer = null;
      return;
    }
    final deadlines = [
      if (pending) 30,
      if (ticking && _detailsOpen) 1,
      if ((status?.avatarWait ?? 0) > 0) status!.avatarWait,
      if ((status?.nicknameWait ?? 0) > 0) status!.nicknameWait,
    ];
    final delay = deadlines.reduce((a, b) => a < b ? a : b);
    _timer ??= Timer(Duration(seconds: delay), () async {
      _timer = null;
      if (!mounted || widget.connection.id != widget.owner) return;
      if (pending &&
          _sinceRead.elapsed.inSeconds >= 30 &&
          !widget.connection.busy) {
        _sinceRead.reset();
        try {
          await widget.connection.refreshProfile();
        } on Object {
          if (mounted) {
            await showClientError(
              context,
              widget.strings,
              widget.strings.accountSessionCheckFailed,
            );
          }
        }
      }
      if (mounted) setState(() {});
    });
  }

  Future<void> _withdraw(String submission) async {
    final s = widget.strings;
    try {
      final accepted = await widget.connection.withdrawAvatar(submission);
      if (!accepted && mounted && widget.connection.id == widget.owner) {
        await showClientError(context, s, s.profileModerationChanged);
      }
    } on Object {
      if (mounted) await showClientError(context, s, s.accountAvatarFailed);
    }
  }

  bool? _verified;
  bool _choosingAvatar = false;
  bool _confirmingDeletion = false;

  bool _sameSession(String address, int? session) =>
      mounted &&
      widget.connection.session == session &&
      widget.connection.id == widget.owner &&
      widget.connection.origin == address;

  Future<void> _confirmAccountDeletion(String address) async {
    final owner = widget.owner;
    final connection = widget.connection;
    final session = connection.session;
    if (session == null ||
        widget.onDeleteAccount == null ||
        _confirmingDeletion) {
      return;
    }
    setState(() => _confirmingDeletion = true);
    final s = widget.strings;
    try {
      final confirmed = await showDialog<bool>(
        context: context,
        builder: (context) {
          final theme = Theme.of(context);
          final colors = theme.colorScheme;
          return AlertDialog(
            scrollable: true,
            title: Row(
              spacing: 12,
              children: [
                DecoratedBox(
                  decoration: BoxDecoration(
                    color: colors.errorContainer,
                    borderRadius: BorderRadius.circular(12),
                  ),
                  child: Padding(
                    padding: const EdgeInsets.all(10),
                    child: Icon(
                      Icons.person_remove_outlined,
                      size: 20,
                      color: colors.onErrorContainer,
                    ),
                  ),
                ),
                Expanded(child: Text(s.accountDelete)),
              ],
            ),
            content: SizedBox(
              width: 370,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 16,
                children: [
                  Text(s.accountDeleteWarning),
                  Container(
                    width: double.infinity,
                    padding: const EdgeInsets.all(12),
                    decoration: BoxDecoration(
                      color: colors.surfaceContainerHighest,
                      borderRadius: BorderRadius.circular(12),
                    ),
                    child: Column(
                      crossAxisAlignment: CrossAxisAlignment.start,
                      spacing: 4,
                      children: [
                        Text(
                          s.accountDeleteTarget(owner),
                          style: theme.textTheme.bodySmall,
                        ),
                        Text(
                          s.accountDeleteServer(address),
                          style: theme.textTheme.bodySmall?.copyWith(
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                      ],
                    ),
                  ),
                ],
              ),
            ),
            actions: [
              TextButton(
                autofocus: true,
                onPressed: () => Navigator.pop(context),
                child: Text(s.cancel),
              ),
              FilledButton(
                key: const ValueKey('account-delete-confirm'),
                style: FilledButton.styleFrom(
                  backgroundColor: colors.error,
                  foregroundColor: colors.onError,
                ),
                onPressed: () => Navigator.pop(context, true),
                child: Text(s.accountDeleteConfirm),
              ),
            ],
          );
        },
      );
      if (confirmed == true &&
          widget.owner == owner &&
          identical(widget.connection, connection) &&
          _sameSession(address, session) &&
          !connection.administrator &&
          !connection.busy) {
        await widget.onDeleteAccount?.call();
      }
    } finally {
      if (mounted) setState(() => _confirmingDeletion = false);
    }
  }

  Future<void> _changeAvatar(String address) async {
    final session = widget.connection.session;
    setState(() {
      _choosingAvatar = true;
    });
    try {
      final image = await widget.selectAvatar(
        current: () => _sameSession(address, session),
      );
      if (image == null) return;
      final Uint8List pixels;
      try {
        if (!mounted || !_sameSession(address, session)) return;
        final crop = await showDialog<AvatarCrop>(
          context: context,
          builder: (_) =>
              AvatarCropDialog(bytes: image, strings: widget.strings),
        );
        if (crop == null || !_sameSession(address, session)) return;
        pixels = await renderAccountAvatar(image, crop);
      } finally {
        image.fillRange(0, image.length, 0);
      }
      final AvatarSubmission? submission;
      try {
        if (!_sameSession(address, session)) return;
        submission = await widget.connection.setAvatar(pixels);
      } finally {
        pixels.fillRange(0, pixels.length, 0);
      }
      if (!mounted || !_sameSession(address, session)) return;
      final s = widget.strings;
      if (submission == null) {
        await showClientError(context, s, s.accountAvatarFailed);
      } else if (submission == AvatarSubmission.pending) {
        ScaffoldMessenger.of(context).showSnackBar(
          SnackBar(
            content: Text(s.avatarSubmitted),
            duration: const Duration(seconds: 3),
          ),
        );
      } else if (submission == AvatarSubmission.declined &&
          widget.connection.moderation?.avatar != ProfileReviewState.pending &&
          widget.connection.moderation?.avatarWait == 0) {
        await showClientError(context, s, s.profileModerationChanged);
      }
    } catch (_) {
      if (mounted && _sameSession(address, session)) {
        final s = widget.strings;
        await showClientError(context, s, s.accountAvatarFailed);
      }
    } finally {
      if (mounted) setState(() => _choosingAvatar = false);
    }
  }

  Future<void> _changeNickname(String address) async {
    final session = widget.connection.session;
    final s = widget.strings;
    final initial = widget.connection.nickname ?? '';
    var draft = initial;
    final nickname = await showDialog<String>(
      context: context,
      builder: (context) => StatefulBuilder(
        builder: (context, setState) {
          Future<void> submit() async {
            if (validNickname(draft)) {
              Navigator.pop(context, draft);
              return;
            }
            await showClientError(
              context,
              s,
              s.accountNicknameInvalid,
              title: s.accountNickname,
            );
          }

          return AlertDialog(
            title: Text(s.accountNickname),
            content: SizedBox(
              width: 320,
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.stretch,
                spacing: 8,
                children: [
                  TextFormField(
                    key: const ValueKey('account-nickname-input'),
                    initialValue: initial,
                    autofocus: true,
                    textInputAction: TextInputAction.done,
                    decoration: InputDecoration(
                      helperText: s.accountNicknameHint,
                      helperMaxLines: 2,
                    ),
                    onChanged: (value) => setState(() => draft = value),
                    onFieldSubmitted: (_) => submit(),
                  ),
                ],
              ),
            ),
            actions: [
              TextButton(
                onPressed: () => Navigator.pop(context),
                child: Text(s.cancel),
              ),
              FilledButton(onPressed: submit, child: Text(s.save)),
            ],
          );
        },
      ),
    );
    if (nickname == null ||
        nickname == initial ||
        !_sameSession(address, session)) {
      return;
    }
    var saved = false;
    try {
      saved = await widget.connection.setNickname(nickname);
    } on Object {
      // The bridge checks ownership and closes the session on transport errors.
    }
    if (mounted &&
        !saved &&
        _sameSession(address, session) &&
        widget.connection.moderation?.nickname != ProfileReviewState.rejected &&
        (widget.connection.moderation?.nicknameWait ?? 0) == 0) {
      await showClientError(
        context,
        s,
        s.accountNicknameFailed,
        title: s.accountNickname,
      );
    }
  }

  Future<void> _check() async {
    var verified = false;
    try {
      verified = await widget.connection.checkSession();
    } on Object {
      // The account bridge retires a session after a failed verification.
    }
    if (!mounted) return;
    setState(() => _verified = verified);
    if (!verified) {
      final s = widget.strings;
      await showClientError(
        context,
        s,
        s.accountSessionCheckFailed,
        title: s.accountCheckSession,
      );
    }
  }

  @override
  Widget build(BuildContext context) => ListenableBuilder(
    listenable: widget.connection,
    builder: (context, _) {
      final s = widget.strings;
      final current = widget.connection.id == widget.owner;
      final busy = widget.connection.busy;
      final address = widget.connection.origin;
      final theme = Theme.of(context);
      final colors = theme.colorScheme;
      final style = ClientAppearance.of(context).controls['accountProfile'];
      final profileBackground = style.color('background');
      if (!current) return Center(child: Text(s.signedOut));
      final administrator = widget.connection.administrator;
      final review = widget.connection.moderation;
      _scheduleStatus(review);
      final avatarLocked =
          (review?.avatarWait ?? 0) > 0 ||
          review?.avatar == ProfileReviewState.pending;
      Widget? statusButton({required bool avatar}) {
        final state = avatar ? review?.avatar : review?.nickname;
        final wait = avatar ? review?.avatarWait : review?.nicknameWait;
        final label = switch (state) {
          ProfileReviewState.pending => s.avatarPending,
          ProfileReviewState.rejected =>
            avatar ? s.avatarRejected : s.nicknameRejected,
          ProfileReviewState.withdrawn => s.avatarWithdrawn,
          ProfileReviewState.published when (wait ?? 0) > 0 => s.profileUpdated,
          _ => null,
        };
        if (label == null) return null;
        final color = state == ProfileReviewState.rejected
            ? colors.error
            : colors.primary;
        final icon = switch (state) {
          ProfileReviewState.pending => Icons.schedule_outlined,
          ProfileReviewState.rejected => Icons.info_outline,
          ProfileReviewState.withdrawn => Icons.undo_outlined,
          _ => Icons.check_circle_outline,
        };
        return MenuAnchor(
          key: ValueKey((avatar, state, review?.submission)),
          onOpen: () => _menuVisibility(true),
          onClose: () => _menuVisibility(false),
          menuChildren: [
            Padding(
              padding: const EdgeInsets.fromLTRB(16, 10, 16, 10),
              child: Column(
                mainAxisSize: MainAxisSize.min,
                crossAxisAlignment: CrossAxisAlignment.start,
                spacing: 4,
                children: [
                  Text(label, style: theme.textTheme.labelLarge),
                  if ((wait ?? 0) > 0)
                    Text(
                      s.profileCooldown(wait!),
                      style: theme.textTheme.bodySmall,
                    ),
                ],
              ),
            ),
            if (avatar)
              if (review?.submission case final String id)
                MenuItemButton(
                  onPressed: busy ? null : () => _withdraw(id),
                  leadingIcon: const Icon(Icons.undo_outlined, size: 18),
                  child: Text(s.withdrawProfileRequest),
                ),
            if (state != ProfileReviewState.pending &&
                wait == 0 &&
                address != null)
              MenuItemButton(
                onPressed: busy || (avatar && _choosingAvatar)
                    ? null
                    : () => avatar
                          ? _changeAvatar(address)
                          : _changeNickname(address),
                leadingIcon: const Icon(Icons.edit_outlined, size: 18),
                child: Text(avatar ? s.accountChangeAvatar : s.accountNickname),
              ),
          ],
          builder: (context, controller, child) => IconButton(
            key: ValueKey(
              avatar ? 'avatar-review-status' : 'nickname-review-status',
            ),
            tooltip: label,
            onPressed: () =>
                controller.isOpen ? controller.close() : controller.open(),
            icon: DecoratedBox(
              decoration: BoxDecoration(
                shape: BoxShape.circle,
                color: colors.surface,
              ),
              child: Padding(
                padding: const EdgeInsets.all(3),
                child: Icon(icon, size: 17, color: color),
              ),
            ),
          ),
        );
      }

      final avatarStatus = statusButton(avatar: true);
      final nicknameStatus = statusButton(avatar: false);
      final role = administrator
          ? s.accountAdministratorRole
          : s.accountOrdinaryRole;
      final avatar = AccountAvatar(
        label: s.account,
        size: 88,
        avatar: widget.connection.avatar,
      );
      final canDelete =
          !administrator && widget.onDeleteAccount != null && address != null;
      Widget accountButton({
        required String id,
        required String label,
        required IconData icon,
        required VoidCallback onPressed,
        Color? color,
      }) => OutlinedButton.icon(
        key: ValueKey(id),
        style: OutlinedButton.styleFrom(
          minimumSize: const Size(0, 56),
          foregroundColor: color,
        ),
        onPressed: busy ? null : onPressed,
        icon: Icon(icon),
        label: Padding(
          padding: const EdgeInsets.symmetric(vertical: 12),
          child: Text(label, textAlign: TextAlign.center),
        ),
      );
      return PageBody(
        footer: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 8,
          children: [
            if (!administrator)
              if (widget.onChangePassword case final change?)
                accountButton(
                  id: 'account-details-change-password',
                  label: s.accountChangePassword,
                  icon: Icons.lock_outline,
                  onPressed: change,
                ),
            if (widget.onSwitchAccount case final switchAccount?)
              accountButton(
                id: 'account-details-switch',
                label: s.switchAccount,
                icon: Icons.switch_account_outlined,
                onPressed: switchAccount,
              ),
            accountButton(
              id: 'account-details-sign-out',
              label: s.signOut,
              icon: Icons.logout,
              onPressed: widget.onSignOut,
              color: style.color('signOutColor') ?? colors.error,
            ),
          ],
        ),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          spacing: 16,
          children: [
            Container(
              padding: EdgeInsets.symmetric(
                vertical: style.number('paddingVertical') ?? 28,
                horizontal: style.number('paddingHorizontal') ?? 16,
              ),
              decoration: BoxDecoration(
                borderRadius: BorderRadius.circular(
                  style.number('radius') ?? 20,
                ),
                border: Border.all(
                  color: style.color('border') ?? colors.outlineVariant,
                  width: style.number('borderWidth') ?? 1,
                ),
                color: profileBackground,
                gradient: profileBackground != null
                    ? null
                    : LinearGradient(
                        begin: Alignment.topCenter,
                        end: Alignment.bottomCenter,
                        colors: [
                          Color.alphaBlend(
                            colors.primary.withValues(alpha: 0.09),
                            colors.surfaceContainer,
                          ),
                          colors.surface,
                        ],
                      ),
              ),
              child: Column(
                spacing: 12,
                children: [
                  if (administrator)
                    avatar
                  else
                    Stack(
                      clipBehavior: Clip.none,
                      children: [
                        IconButton(
                          key: const ValueKey('account-change-avatar'),
                          tooltip: s.accountChangeAvatar,
                          onPressed:
                              address == null ||
                                  busy ||
                                  _choosingAvatar ||
                                  avatarLocked
                              ? null
                              : () => _changeAvatar(address),
                          icon: Stack(
                            clipBehavior: Clip.none,
                            children: [
                              avatar,
                              if (avatarStatus == null && !avatarLocked)
                                PositionedDirectional(
                                  end: 0,
                                  bottom: 0,
                                  child: CircleAvatar(
                                    radius: 13,
                                    backgroundColor: colors.primaryContainer,
                                    foregroundColor: colors.onPrimaryContainer,
                                    child: const Icon(
                                      Icons.edit_outlined,
                                      size: 14,
                                    ),
                                  ),
                                ),
                            ],
                          ),
                        ),
                        if (avatarStatus != null)
                          PositionedDirectional(
                            bottom: -5,
                            end: -9,
                            child: avatarStatus,
                          ),
                      ],
                    ),
                  if (administrator)
                    Text(
                      role,
                      key: const ValueKey('administrator-name'),
                      style: theme.textTheme.titleLarge?.copyWith(
                        fontWeight: FontWeight.w700,
                        color:
                            style.color('administratorColor') ?? colors.error,
                      ),
                    )
                  else
                    Row(
                      mainAxisAlignment: MainAxisAlignment.center,
                      children: [
                        Flexible(
                          child: Text(
                            widget.connection.nickname ?? s.accountNickname,
                            maxLines: 2,
                            overflow: TextOverflow.ellipsis,
                            textAlign: TextAlign.center,
                            style: theme.textTheme.titleLarge?.copyWith(
                              fontWeight: FontWeight.w600,
                              color: style.color('foreground'),
                            ),
                          ),
                        ),
                        nicknameStatus ??
                            IconButton(
                              key: const ValueKey('account-change-nickname'),
                              tooltip: s.accountNickname,
                              onPressed: address == null || busy
                                  ? null
                                  : () => _changeNickname(address),
                              icon: const Icon(Icons.edit_outlined, size: 17),
                            ),
                      ],
                    ),
                  if (widget.connection.mailbox case final mailbox?)
                    SelectableText(
                      mailbox,
                      key: const ValueKey('account-profile-mailbox'),
                      semanticsLabel: '${s.accountMailbox} $mailbox',
                      textAlign: TextAlign.center,
                      style: theme.textTheme.bodyMedium?.copyWith(
                        color: style.color('foreground') ?? colors.onSurface,
                      ),
                    ),
                  SelectableText(
                    widget.owner,
                    semanticsLabel: '${s.account} ${widget.owner}',
                    textAlign: TextAlign.center,
                    style: theme.textTheme.bodySmall?.copyWith(
                      color:
                          style.color('foreground') ?? colors.onSurfaceVariant,
                    ),
                  ),
                ],
              ),
            ),
            if (widget.connection.hasDeviceSession)
              PageSection(
                child: AccountDeviceList(
                  directory: widget.connection.devices,
                  strings: s,
                ),
              ),
            PageSection(
              child: Column(
                crossAxisAlignment: CrossAxisAlignment.stretch,
                children: [
                  if (address != null)
                    SettingsRow(
                      label: Text(s.serverAddress),
                      control: SelectableText(
                        address,
                        textAlign: TextAlign.end,
                      ),
                    ),
                  if (!administrator && widget.onAnnouncements != null)
                    ListTile(
                      key: const ValueKey('account-announcements'),
                      contentPadding: EdgeInsets.zero,
                      leading: const Icon(Icons.campaign_outlined),
                      title: Text(s.serverAnnouncement),
                      trailing: NavigationBadgeIcon(
                        badge: NavigationBadge(
                          count: widget.announcementPending ? 1 : 0,
                        ),
                        child: const Icon(Icons.chevron_right),
                      ),
                      onTap: widget.onAnnouncements,
                    ),
                  if (administrator)
                    ListTile(
                      key: const ValueKey('account-server-management'),
                      contentPadding: EdgeInsets.zero,
                      leading: const BrandLogo(BrandLogo.server),
                      title: Text(s.serverManagement),
                      trailing: NavigationBadgeIcon(
                        badge: NavigationBadge(
                          count:
                              (widget.connection.management?.pendingCount ?? 0),
                        ),
                        child: const Icon(Icons.chevron_right),
                      ),
                      onTap: busy ? null : widget.onServerManagement,
                    )
                  else
                    OverflowBar(
                      alignment: MainAxisAlignment.spaceBetween,
                      overflowAlignment: OverflowBarAlignment.start,
                      spacing: 12,
                      children: [
                        Text(
                          role,
                          key: const ValueKey('account-role'),
                          semanticsLabel: '${s.accountRole} $role',
                          style: theme.textTheme.labelMedium?.copyWith(
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                        TextButton.icon(
                          key: const ValueKey('account-check-session'),
                          onPressed: busy ? null : _check,
                          icon: const Icon(Icons.verified_user_outlined),
                          label: Text(s.accountCheckSession),
                        ),
                      ],
                    ),
                  if (busy) const LinearProgressIndicator(),
                  if (_verified == true && !busy)
                    Semantics(
                      liveRegion: true,
                      child: Text(
                        s.accountSessionVerified,
                        style: theme.textTheme.bodySmall,
                      ),
                    ),
                ],
              ),
            ),
            if (canDelete)
              Align(
                alignment: AlignmentDirectional.centerStart,
                child: TextButton.icon(
                  key: const ValueKey('account-details-delete'),
                  style: TextButton.styleFrom(foregroundColor: colors.error),
                  onPressed: busy || _confirmingDeletion
                      ? null
                      : () => _confirmAccountDeletion(address),
                  icon: const Icon(Icons.person_remove_outlined, size: 18),
                  label: Text(s.accountDelete),
                ),
              ),
          ],
        ),
      );
    },
  );
}
