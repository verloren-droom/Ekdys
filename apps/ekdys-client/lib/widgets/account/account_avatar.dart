import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../account/account_avatar.dart';
import '../../theme/theme.dart';
import '../../theme/theme_assets.dart';
import '../navigation/navigation_entry.dart';

class AccountAvatar extends StatelessWidget {
  const AccountAvatar({
    super.key,
    required this.label,
    required this.size,
    this.avatar,
  });

  final String label;
  final double size;
  final AccountAvatarImage? avatar;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final appearance = ClientAppearance.of(context);
    final icon = appearance.icon('account');
    final image = appearance.images['account'];
    final fallback = icon == null
        ? Text(
            navigationIconText(label),
            maxLines: 1,
            style: TextStyle(fontSize: size * 0.36),
          )
        : Icon(icon, size: size * 0.62);
    final themed = image == null
        ? fallback
        : ThemeImage(path: image, size: size, fallback: fallback);
    return CircleAvatar(
      radius: size / 2,
      backgroundColor: colors.surfaceContainerHighest,
      foregroundColor: colors.onSurfaceVariant,
      child: ClipOval(
        child: avatar == null
            ? themed
            : _AvatarPlayback(avatar: avatar!, size: size),
      ),
    );
  }
}

class _AvatarPlayback extends StatefulWidget {
  const _AvatarPlayback({required this.avatar, required this.size});

  final AccountAvatarImage avatar;
  final double size;

  @override
  State<_AvatarPlayback> createState() => _AvatarPlaybackState();
}

class _AvatarPlaybackState extends State<_AvatarPlayback> {
  var _index = 0;
  Timer? _timer;
  bool _animate = false;
  bool _visible = true;
  late final AppLifecycleListener _lifecycle;

  @override
  void initState() {
    super.initState();
    _visible = _isVisible(WidgetsBinding.instance.lifecycleState);
    _lifecycle = AppLifecycleListener(
      onStateChange: (state) {
        _visible = _isVisible(state);
        _schedule();
      },
    );
  }

  bool _isVisible(AppLifecycleState? state) =>
      state == null ||
      state == AppLifecycleState.resumed ||
      state == AppLifecycleState.inactive;

  void _schedule() {
    _timer?.cancel();
    final frames = widget.avatar.frames;
    if (!_animate || !_visible || frames.length == 1) return;
    _timer = Timer(frames[_index].duration, () {
      setState(() => _index = (_index + 1) % frames.length);
      _schedule();
    });
  }

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    _animate =
        TickerMode.valuesOf(context).enabled &&
        !MediaQuery.disableAnimationsOf(context);
    if (!_animate) _index = 0;
    _schedule();
  }

  @override
  void didUpdateWidget(_AvatarPlayback oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (widget.avatar != oldWidget.avatar) {
      _index = 0;
      _schedule();
    }
  }

  @override
  void dispose() {
    _timer?.cancel();
    _lifecycle.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => RawImage(
    image: widget.avatar.frames[_index].image,
    width: widget.size,
    height: widget.size,
    fit: BoxFit.cover,
  );
}
