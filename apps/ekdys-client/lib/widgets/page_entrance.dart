import 'package:material_ui/material_ui.dart';

import '../navigation/client_page.dart';
import '../theme/theme_config.dart';

/// Animate just the incoming content. The page retains ownership of its state.
class PageEntrance extends StatefulWidget {
  const PageEntrance({
    super.key,
    required this.page,
    required this.motion,
    required this.child,
  });

  final ClientPage page;
  final PageMotion motion;
  final Widget child;

  @override
  State<PageEntrance> createState() => _PageEntranceState();
}

class _PageEntranceState extends State<PageEntrance>
    with SingleTickerProviderStateMixin {
  late final _animation = AnimationController(vsync: this, value: 1);
  bool get _enabled =>
      widget.motion.animates &&
      !MediaQuery.disableAnimationsOf(context) &&
      TickerMode.valuesOf(context).enabled;

  @override
  void didChangeDependencies() {
    super.didChangeDependencies();
    if (!_enabled && _animation.value != 1) _animation.value = 1;
  }

  @override
  void didUpdateWidget(PageEntrance oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!_enabled) {
      if (_animation.value != 1) _animation.value = 1;
    } else if (oldWidget.page != widget.page) {
      _animation.duration = Duration(milliseconds: widget.motion.durationMs);
      _animation.forward(from: 0);
    }
  }

  @override
  void dispose() {
    _animation.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) => AnimatedBuilder(
    animation: _animation,
    child: widget.child,
    builder: (context, child) {
      final motion = widget.motion;
      final remaining = 1 - motion.curve.transform(_animation.value);
      return Opacity(
        opacity: 1 - (1 - motion.opacity) * remaining,
        child: Transform.translate(
          offset: motion.offset * remaining,
          child: Transform.scale(
            scale: 1 + (motion.scale - 1) * remaining,
            child: child,
          ),
        ),
      );
    },
  );
}
