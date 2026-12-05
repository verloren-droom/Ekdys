import 'dart:ui' show PointerDeviceKind;

import 'package:material_ui/material_ui.dart';

import '../navigation/client_page.dart';
import '../strings.dart';

class PageHeader extends StatelessWidget {
  const PageHeader({
    super.key,
    required this.page,
    required this.strings,
    required this.onOpen,
    required this.padding,
    this.title,
  });

  final ClientPage page;
  final ClientStrings strings;
  final ValueChanged<ClientPage> onOpen;
  final EdgeInsets padding;
  final String? title;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final style = theme.textTheme.titleLarge;
    final heading = Semantics(
      header: true,
      child: Text(
        key: const ValueKey('page-title'),
        title ?? page.label(strings),
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: style?.copyWith(
          color: colors.onSurface,
          fontWeight: FontWeight.w600,
        ),
      ),
    );
    final scrollBehavior = ScrollConfiguration.of(context);
    return Container(
      width: double.infinity,
      padding: padding,
      decoration: BoxDecoration(
        color: colors.surface,
        border: Border(bottom: BorderSide(color: colors.outlineVariant)),
      ),
      child: Align(
        alignment: AlignmentDirectional.centerStart,
        heightFactor: 1,
        child: page.parent == null
            ? heading
            : ScrollConfiguration(
                behavior: scrollBehavior.copyWith(
                  dragDevices: {
                    ...scrollBehavior.dragDevices,
                    PointerDeviceKind.mouse,
                  },
                ),
                child: SingleChildScrollView(
                  key: ValueKey(page),
                  scrollDirection: Axis.horizontal,
                  reverse: true,
                  primary: false,
                  child: Row(
                    mainAxisSize: MainAxisSize.min,
                    spacing: 8,
                    children: [
                      for (final ancestor in page.ancestors) ...[
                        TextButton(
                          key: ValueKey('breadcrumb-${ancestor.name}'),
                          onPressed: () => onOpen(ancestor),
                          style: TextButton.styleFrom(
                            foregroundColor: colors.onSurfaceVariant,
                            textStyle: style,
                            padding: const EdgeInsets.symmetric(horizontal: 4),
                            minimumSize: const Size(0, 40),
                          ),
                          child: Text(ancestor.label(strings), maxLines: 1),
                        ),
                        ExcludeSemantics(
                          child: Icon(
                            Directionality.of(context) == TextDirection.rtl
                                ? Icons.chevron_left
                                : Icons.chevron_right,
                            size: 20,
                            color: colors.onSurfaceVariant,
                          ),
                        ),
                      ],
                      heading,
                    ],
                  ),
                ),
              ),
      ),
    );
  }
}

class PageBody extends StatelessWidget {
  const PageBody({
    super.key,
    required this.child,
    this.maxWidth = 720,
    this.footer,
  });

  final Widget child;
  final double maxWidth;
  final Widget? footer;

  @override
  Widget build(BuildContext context) {
    final inset = MediaQuery.sizeOf(context).width < 760 ? 16.0 : 24.0;
    Widget centered(Widget content) => Align(
      alignment: Alignment.topCenter,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: maxWidth),
        child: content,
      ),
    );
    final body = SingleChildScrollView(
      padding: EdgeInsets.all(inset),
      child: centered(child),
    );
    final footer = this.footer;
    if (footer == null) return body;
    return Column(
      children: [
        Expanded(child: body),
        Padding(
          padding: EdgeInsets.fromLTRB(inset, 0, inset, inset),
          child: centered(SizedBox(width: double.infinity, child: footer)),
        ),
      ],
    );
  }
}

class PageSection extends StatelessWidget {
  const PageSection({super.key, required this.child});

  final Widget child;

  @override
  Widget build(BuildContext context) => Card(
    margin: EdgeInsets.zero,
    child: Padding(padding: const EdgeInsets.all(20), child: child),
  );
}
