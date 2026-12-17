import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/foundation.dart' show defaultTargetPlatform;
import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../presentation_preferences.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_config.dart';
import '../resize_edge.dart';

class SidebarLayout extends StatefulWidget {
  const SidebarLayout({
    super.key,
    required this.wide,
    required this.defaultWidth,
    required this.preferences,
    required this.strings,
    required this.save,
    required this.navigation,
    required this.child,
  });

  final bool wide;
  final double defaultWidth;
  final PresentationPreferences preferences;
  final ClientStrings strings;
  final Future<void> Function(Future<void> Function()) save;
  final Widget Function(double width) navigation;
  final Widget child;

  @override
  State<SidebarLayout> createState() => SidebarLayoutState();
}

class SidebarLayoutState extends State<SidebarLayout> {
  static const _buttonExtent = 48.0;
  static const _titlebar = MethodChannel('app.ekdys/sidebar');
  bool _native = const {
    TargetPlatform.macOS,
    TargetPlatform.windows,
    TargetPlatform.linux,
  }.contains(defaultTargetPlatform);
  (String, bool, bool)? _titlebarState;
  Timer? _leaveTitlebar;
  bool _hovered = false;
  double? _dragWidth;

  bool get _hidden => widget.preferences.sidebarHidden;
  bool get _enabled =>
      widget.wide && !widget.preferences.busy && _dragWidth == null;

  @override
  void initState() {
    super.initState();
    if (_native) _titlebar.setMethodCallHandler(_handleTitlebar);
  }

  @override
  void didUpdateWidget(SidebarLayout oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!widget.wide || !_hidden) {
      _hovered = false;
      _leaveTitlebar?.cancel();
    }
    if (!widget.wide) _dragWidth = null;
  }

  @override
  void dispose() {
    _leaveTitlebar?.cancel();
    if (_native) {
      _titlebar.setMethodCallHandler(null);
      if (_titlebarState != null) {
        _titlebar.invokeMethod<void>('update').ignore();
      }
    }
    super.dispose();
  }

  Future<void> _handleTitlebar(MethodCall call) async {
    if (!_enabled || ModalRoute.of(context)?.isCurrent != true) return;
    switch (call.method) {
      case 'toggle':
        toggle();
      case 'enter':
        _hover(true);
      case 'exit':
        // The title bar and the Flutter content receive separate pointer events.
        _leaveTitlebar?.cancel();
        _leaveTitlebar = Timer(
          const Duration(milliseconds: 150),
          () => _hover(false),
        );
    }
  }

  Future<void> _updateTitlebar(String label, bool enabled) async {
    final next = widget.wide ? (label, _hidden, enabled) : null;
    if (next == _titlebarState) return;
    _titlebarState = next;
    try {
      await _titlebar.invokeMethod<void>(
        'update',
        next == null
            ? null
            : {'label': label, 'hidden': _hidden, 'enabled': enabled},
      );
    } on MissingPluginException {
      if (!mounted) return;
      _titlebar.setMethodCallHandler(null);
      setState(() => _native = false);
    }
  }

  void _hover(bool value) {
    _leaveTitlebar?.cancel();
    if (_hovered == value || !_hidden || !widget.wide) return;
    setState(() => _hovered = value);
  }

  void toggle() {
    if (!_enabled) return;
    unawaited(widget.save(() => widget.preferences.setSidebarHidden(!_hidden)));
  }

  void _resize(double value) {
    if (widget.preferences.busy) return;
    final width = value.clamp(0.0, NavigationAppearance.maxSidebarWidth);
    if (_dragWidth != width) setState(() => _dragWidth = width);
  }

  Future<void> _finishResize(bool commit) async {
    final width = _dragWidth;
    if (width == null) return;
    if (commit) {
      await widget.save(
        () => width == 0
            ? widget.preferences.setSidebarHidden(true)
            : widget.preferences.saveSidebarWidth(width),
      );
    }
    if (mounted) setState(() => _dragWidth = null);
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final appearance = ClientAppearance.of(context);
    final navigation = appearance.navigation;
    final label = _hidden
        ? widget.strings.showSidebar
        : widget.strings.hideSidebar;
    if (_native) {
      unawaited(
        _updateTitlebar(
          label,
          _enabled && ModalRoute.isCurrentOf(context) == true,
        ),
      );
    }
    final width =
        _dragWidth ?? widget.preferences.sidebarWidth ?? widget.defaultWidth;
    final reserved = widget.wide && !_hidden ? width : 0.0;
    final button = widget.wide && !_native;
    final top = button ? _buttonExtent : 0.0;
    final overlay = widget.wide && _hidden;
    final shown = !overlay || _hovered;
    final contentWidth = math.max(NavigationAppearance.sidebarIconWidth, width);
    final visibleWidth =
        overlay && width < NavigationAppearance.sidebarTitleWidth
        ? navigation.sidebarWidth
        : width;
    final panelWidth = overlay ? visibleWidth : contentWidth;
    return MouseRegion(
      onExit: overlay ? (_) => _hover(false) : null,
      onHover: overlay
          ? (event) {
              final position = event.localPosition;
              final overButton =
                  button &&
                  position.dx < _buttonExtent &&
                  position.dy < _buttonExtent;
              _hover(overButton || position.dx < (_hovered ? visibleWidth : 6));
            }
          : null,
      child: Stack(
        fit: StackFit.expand,
        children: [
          Positioned.fill(left: reserved, top: top, child: widget.child),
          if (widget.wide)
            Positioned(
              left: 0,
              top: top,
              bottom: 0,
              width: visibleWidth,
              child: TweenAnimationBuilder<double>(
                tween: Tween(end: shown ? 1 : 0),
                duration:
                    _dragWidth != null ||
                        MediaQuery.disableAnimationsOf(context)
                    ? Duration.zero
                    : Duration(milliseconds: navigation.animationMs),
                curve: Curves.easeOutCubic,
                builder: (_, fraction, child) => fraction == 0
                    ? const SizedBox.shrink()
                    : Transform.translate(
                        offset: Offset((fraction - 1) * visibleWidth, 0),
                        child: IgnorePointer(ignoring: !shown, child: child),
                      ),
                child: Material(
                  elevation: overlay ? 6 : 0,
                  child: ClipRect(
                    child: OverflowBox(
                      alignment: Alignment.centerRight,
                      minWidth: panelWidth,
                      maxWidth: panelWidth,
                      child: widget.navigation(panelWidth),
                    ),
                  ),
                ),
              ),
            ),
          if (widget.wide && !overlay)
            Positioned(
              left: math.max(0, width - 12),
              width: 12,
              top: top,
              bottom: 0,
              child: ResizeEdge(
                key: const ValueKey('resize-navigation-edge'),
                highlightKey: const ValueKey('navigation-edge-highlight'),
                extent: width,
                leftBoundary: MediaQuery.viewPaddingOf(context).left,
                onResize: _resize,
                onEnd: _finishResize,
                color: navigation.edgeHighlight ?? appearance.highlight(theme),
                lineWidth: navigation.edgeHighlightWidth,
              ),
            ),
          if (button)
            Positioned(
              top: 0,
              left: 0,
              right: 0,
              height: top,
              child: Material(
                color: theme.colorScheme.surfaceContainerLow,
                child: Align(
                  alignment: Alignment.centerLeft,
                  child: Semantics(
                    expanded: !_hidden,
                    child: IconButton(
                      key: const ValueKey('toggle-navigation'),
                      tooltip: label,
                      constraints: const BoxConstraints.tightFor(
                        width: _buttonExtent,
                        height: _buttonExtent,
                      ),
                      onPressed: _enabled ? toggle : null,
                      icon: _SidebarIcon(hidden: _hidden),
                    ),
                  ),
                ),
              ),
            ),
        ],
      ),
    );
  }
}

class _SidebarIcon extends StatelessWidget {
  const _SidebarIcon({required this.hidden});
  final bool hidden;

  @override
  Widget build(BuildContext context) {
    final color = IconTheme.of(context).color!;
    return Container(
      width: 20,
      height: 17,
      decoration: BoxDecoration(
        border: Border.all(color: color, width: 1.6),
        borderRadius: BorderRadius.circular(4),
      ),
      alignment: Alignment.centerLeft,
      padding: EdgeInsets.only(
        left: hidden ? 2.5 : 4,
        top: hidden ? 3 : 0,
        bottom: hidden ? 3 : 0,
      ),
      child: DecoratedBox(
        decoration: BoxDecoration(
          color: color,
          borderRadius: BorderRadius.circular(1),
        ),
        child: const SizedBox(width: 1.6, height: double.infinity),
      ),
    );
  }
}
