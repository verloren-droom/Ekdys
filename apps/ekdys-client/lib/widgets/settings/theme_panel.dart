import '../client_notice.dart';

import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../client_menu_item.dart';

import 'settings_row.dart';

import '../../strings.dart';
import '../../theme/theme_files.dart';
import '../../theme/theme_library.dart';
import '../../theme/theme_package.dart';
import '../file_drop_target.dart';
import 'settings_action_button.dart';
import '../overflow_label.dart';

class ThemePanel extends StatefulWidget {
  const ThemePanel({
    super.key,
    required this.strings,
    required this.library,
    this.selectFiles = selectThemeFiles,
  });
  final ClientStrings strings;
  final ThemeLibrary library;
  final Future<List<ThemePackage>> Function() selectFiles;

  @override
  State<ThemePanel> createState() => _ThemePanelState();
}

class _ThemePanelState extends State<ThemePanel> {
  final _selectorFocus = FocusNode();
  bool _busy = false;
  final _menu = MenuController();

  @override
  void dispose() {
    _selectorFocus.dispose();
    super.dispose();
  }

  Future<void> _run(Future<void> Function() operation) async {
    if (_busy || widget.library.busy) return;
    setState(() => _busy = true);
    try {
      await operation();
      if (mounted && widget.library.cleanupFailed) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          s.themeCleanupFailed,
          title: s.customThemes,
        );
      }
    } catch (error) {
      if (mounted) {
        final s = widget.strings;
        await showClientError(
          context,
          s,
          error is FormatException ? s.themeInvalid : s.themeSaveFailed,
          title: s.customThemes,
        );
      }
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _remove(SavedTheme theme) async {
    final library = widget.library;
    if (!library.canRemove(theme.id)) return;
    _menu.close();
    final s = widget.strings;
    final confirmed = await showClientNotice(
      context,
      kind: NoticeKind.warning,
      title: s.removeTheme,
      message: s.confirmRemoveTheme(theme.config.name),
      dismissLabel: s.cancel,
      confirmLabel: s.remove,
      confirmKey: const ValueKey('confirm-theme-remove'),
    );
    if (mounted && confirmed == true && library.canRemove(theme.id)) {
      await _run(() => library.remove(theme.id));
    }
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    final library = widget.library;
    return ListenableBuilder(
      listenable: library,
      builder: (context, _) {
        final busy = _busy || library.busy;
        final activeName = library.activeId == 0
            ? s.defaultTheme
            : library.active.name;
        String name(SavedTheme theme) =>
            theme.id == 0 ? s.defaultTheme : theme.config.name;
        final selector = LayoutBuilder(
          builder: (context, bounds) => MenuAnchor(
            childFocusNode: _selectorFocus,
            controller: _menu,
            alignmentOffset: const Offset(0, 4),
            crossAxisUnconstrained: false,
            style: MenuStyle(
              alignment: AlignmentDirectional.bottomStart,
              visualDensity: VisualDensity.standard,
              minimumSize: WidgetStatePropertyAll(Size(bounds.maxWidth, 0)),
              maximumSize: WidgetStatePropertyAll(Size(bounds.maxWidth, 300)),
            ),
            menuChildren: deferredMenuItems(
              () => [
                for (final theme in library.themes)
                  Row(
                    children: [
                      Expanded(
                        child: Semantics(
                          selected: theme.id == library.activeId,
                          child: MenuItemButton(
                            key: ValueKey('theme-option-${theme.id}'),
                            leadingIcon: theme.id == library.activeId
                                ? Icon(
                                    Icons.check_rounded,
                                    size: 16,
                                    semanticLabel: s.themeApplied,
                                  )
                                : const SizedBox(width: 16),
                            onPressed: busy
                                ? null
                                : () {
                                    if (theme.id != library.activeId) {
                                      _run(() => library.apply(theme.id));
                                    }
                                  },
                            child: Text(
                              name(theme),
                              maxLines: 2,
                              overflow: TextOverflow.ellipsis,
                            ),
                          ),
                        ),
                      ),
                      if (library.canRemove(theme.id))
                        IconButton(
                          key: ValueKey('theme-remove-${theme.id}'),
                          icon: const Icon(Icons.delete_outline, size: 18),
                          tooltip: s.removeTheme,
                          onPressed: busy ? null : () => _remove(theme),
                        ),
                    ],
                  ),
              ],
            ),
            builder: (context, controller, child) => Semantics(
              label: s.customThemes,
              expanded: controller.isOpen,
              child: OutlinedButton(
                key: const ValueKey('theme-select'),
                focusNode: _selectorFocus,
                onPressed: busy
                    ? null
                    : () => controller.isOpen
                          ? controller.close()
                          : controller.open(),
                child: Row(
                  children: [
                    Expanded(child: OverflowLabel(activeName)),
                    const SizedBox(width: 8),
                    Icon(
                      controller.isOpen
                          ? Icons.keyboard_arrow_up_rounded
                          : Icons.keyboard_arrow_down_rounded,
                      size: 18,
                    ),
                  ],
                ),
              ),
            ),
          ),
        );
        Future<void> importThemes(
          Future<List<ThemePackage>> Function() select,
        ) => _run(() async {
          final sources = await select();
          if (sources.isEmpty || !mounted) return;
          final previousCount = library.themes.length;
          await library.importPackages(sources);
          if (context.mounted && !library.cleanupFailed) {
            showClientSuccess(
              context,
              library.themes.length > previousCount
                  ? s.themesImported
                  : s.themesAlreadyImported,
            );
          }
        });
        return Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          children: [
            SettingsRow(
              icon: Icons.palette_outlined,
              label: Text(s.customThemes),
              wideControl: true,
              control: LayoutBuilder(
                builder: (context, bounds) {
                  final onImport = busy
                      ? null
                      : () => importThemes(widget.selectFiles);
                  final compact =
                      bounds.maxWidth <
                      384 * MediaQuery.textScalerOf(context).scale(1);
                  final importButton = FileDropTarget(
                    kind: FileDropKind.theme,
                    enabled: !busy,
                    onPathDropped: (path, _) =>
                        importThemes(() => readThemePaths([path])),
                    onDropped: (files, name) => importThemes(() async {
                      if (files case {'file': final Uint8List bytes}
                          when name != null && files.length == 1) {
                        return [await readThemeBytes(name, bytes)];
                      }
                      throw const FormatException('theme_drop_invalid');
                    }),
                    child: SettingsActionButton.importFile(
                      key: const ValueKey('theme-import'),
                      label: s.importTheme,
                      onPressed: onImport,
                      compact: compact,
                    ),
                  );
                  return Row(
                    mainAxisAlignment: MainAxisAlignment.end,
                    children: [
                      if (compact)
                        importButton
                      else
                        Flexible(child: importButton),
                      SizedBox(width: compact ? 8 : 12),
                      Expanded(flex: 2, child: selector),
                    ],
                  );
                },
              ),
            ),
          ],
        );
      },
    );
  }
}
