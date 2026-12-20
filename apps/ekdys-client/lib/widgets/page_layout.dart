import 'dart:ui' show PointerDeviceKind;

import 'package:material_ui/material_ui.dart';

import '../navigation/client_page.dart';
import '../strings.dart';
import '../theme/theme.dart';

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
    final header = ClientAppearance.of(context).controls['header'];
    final style = theme.textTheme.titleLarge?.copyWith(
      fontSize: header.number('titleSize'),
    );
    final heading = Semantics(
      header: true,
      child: Text(
        key: const ValueKey('page-title'),
        title ?? page.label(strings),
        maxLines: 1,
        overflow: TextOverflow.ellipsis,
        style: style?.copyWith(
          color:
              contrastForeground(
                header.color('foreground'),
                header.color('background'),
              ) ??
              colors.onSurface,
          fontWeight:
              ClientAppearance.of(context).typography.titleWeight ??
              FontWeight.w600,
        ),
      ),
    );
    final scrollBehavior = ScrollConfiguration.of(context);
    return Container(
      width: double.infinity,
      padding: EdgeInsets.symmetric(
        horizontal:
            header.number('paddingHorizontal') ?? padding.horizontal / 2,
        vertical: header.number('paddingVertical') ?? padding.vertical / 2,
      ),
      decoration: BoxDecoration(
        color: header.color('background') ?? colors.surface,
        border: Border(
          bottom: BorderSide(
            color: header.color('border') ?? colors.outlineVariant,
            width: header.number('borderWidth') ?? 1,
          ),
        ),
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
    final inset = ClientAppearance.of(context).layout
        .insets(MediaQuery.sizeOf(context).width)
        .page;
    Widget centered(Widget content) => Align(
      alignment: Alignment.topCenter,
      child: ConstrainedBox(
        constraints: BoxConstraints(maxWidth: maxWidth),
        child: content,
      ),
    );
    final body = SingleChildScrollView(padding: inset, child: centered(child));
    final footer = this.footer;
    if (footer == null) return body;
    return Column(
      children: [
        Expanded(child: body),
        Padding(
          padding: inset.copyWith(top: 0),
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
    child: Padding(
      padding: ClientAppearance.of(context).layout
          .insets(MediaQuery.sizeOf(context).width)
          .section,
      child: child,
    ),
  );
}
