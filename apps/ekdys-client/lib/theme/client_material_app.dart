import 'package:material_ui/material_ui.dart';

import '../strings.dart';
import 'theme.dart';
import 'theme_config.dart';

/// A separate View owns its viewport, accessibility settings and theme cache.
/// Resizing within a layout class or refreshing a plugin reuses the same theme.
class ClientMaterialApp extends StatefulWidget {
  const ClientMaterialApp({
    super.key,
    required this.locale,
    required this.home,
    this.navigatorKey,
    this.builder,
    this.document = ThemeDocument.standard,
    this.mode = ThemeMode.system,
  });

  final Locale locale;
  final Widget home;
  final GlobalKey<NavigatorState>? navigatorKey;
  final TransitionBuilder? builder;
  final ThemeDocument document;
  final ThemeMode mode;

  @override
  State<ClientMaterialApp> createState() => _ClientMaterialAppState();
}

class _ClientMaterialAppState extends State<ClientMaterialApp> {
  (ThemeDocument, Brightness, bool, bool)? _key;
  late ThemeRenderer _renderer;

  @override
  Widget build(BuildContext context) {
    final brightness = switch (widget.mode) {
      ThemeMode.system => MediaQuery.platformBrightnessOf(context),
      ThemeMode.light => Brightness.light,
      ThemeMode.dark => Brightness.dark,
    };
    final highContrast = MediaQuery.highContrastOf(context);
    final reduced = MediaQuery.disableAnimationsOf(context);
    return LayoutBuilder(
      builder: (context, bounds) {
        final compact = bounds.maxWidth < wideViewWidth;
        final next = (widget.document, brightness, compact, highContrast);
        if (next != _key) {
          _renderer = ThemeRenderer(
            widget.document.resolve(
              brightness,
              compact: compact,
              highContrast: highContrast,
            ),
            brightness,
            highContrast: highContrast,
          );
          _key = next;
        }
        return MaterialApp(
          title: 'Ekdys',
          debugShowCheckedModeBanner: false,
          navigatorKey: widget.navigatorKey,
          locale: widget.locale,
          supportedLocales: ClientStrings.supportedLocales,
          localizationsDelegates: GlobalMaterialLocalizations.delegates,
          theme: _renderer.base,
          themeMode: widget.mode,
          // Animate the final theme once, after Material selects a script.
          themeAnimationStyle: AnimationStyle.noAnimation,
          builder: (context, child) {
            final script = MaterialLocalizations.of(context).scriptCategory;
            final builder = widget.builder;
            return AnimatedTheme(
              data: _renderer.forScript(script),
              duration: reduced ? Duration.zero : kThemeAnimationDuration,
              child: builder == null
                  ? child!
                  : Builder(builder: (context) => builder(context, child)),
            );
          },
          home: widget.home,
        );
      },
    );
  }
}
