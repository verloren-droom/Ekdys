import 'dart:convert';

import 'package:material_ui/material_ui.dart';

import '../../display_text.dart';
import '../../platform/theme_picker.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_config.dart';
import '../../theme/theme_library.dart';
import '../../theme/theme_package.dart';
import '../help_label.dart';
import 'theme_control_fields.dart';
import 'theme_editor_fields.dart';
import 'theme_editor_toolbar.dart';
import 'theme_errors.dart';
import 'theme_preview.dart';
import 'theme_variables.dart';

class ThemeEditor extends StatefulWidget {
  const ThemeEditor({
    super.key,
    required this.library,
    required this.strings,
    required this.brightness,
  });

  final ThemeLibrary library;
  final ClientStrings strings;
  final Brightness brightness;

  @override
  State<ThemeEditor> createState() => _ThemeEditorState();
}

class _ThemeEditorState extends State<ThemeEditor> {
  late final _original = widget.library.selected;
  late final _name = TextEditingController(text: _initialName);
  late ThemeDraft _draft = ThemeDraft(_original.config);
  late Brightness _brightness = widget.brightness;
  late ThemeRenderer _renderer = _render();
  ThemeSection _section = ThemeSection.colors;
  String _controlGroup = 'filledButtons';
  ThemePicture? _picture;
  String? _error;
  String? _unconfirmed;
  bool _busy = false;
  bool _showPreview = false;
  final _scroll = ScrollController();

  ClientStrings get s => widget.strings;
  bool get _locked => _busy || _unconfirmed != null;

  void _begin() {
    FocusScope.of(context).unfocus();
    setState(() => _busy = true);
  }

  String get _initialName => _original.id == 0
      ? widget.library.availableName(s.themeNewName)
      : _original.config.name;

  @override
  void dispose() {
    _scroll.dispose();
    _name.dispose();
    super.dispose();
  }

  ThemeRenderer _render() => ThemeRenderer(
    _draft.preview(_brightness),
    _brightness,
    highContrast: _draft.layer == 'highContrast',
  );

  void _refresh([VoidCallback? change]) {
    setState(() {
      change?.call();
      _error = null;
      _renderer = _render();
      if (_section == ThemeSection.variables &&
          _renderer.appearance.variables.isEmpty) {
        _section = ThemeSection.colors;
      }
    });
  }

  void _change(String field, Object? value) {
    try {
      _draft.set(_draft.field(field, _brightness), value);
    } on FormatException {
      setState(() => _error = s.themeInvalid);
      return;
    }
    _refresh();
  }

  void _reset() => _refresh(() {
    _picture = null;
    _draft = ThemeDraft(_original.config);
    _name.text = _initialName;
  });

  Future<void> _pick() async {
    if (_locked) return;
    _begin();
    try {
      final picture = await selectThemeBackground(current: () => mounted);
      if (picture == null || !mounted) return;
      _refresh(() {
        _picture = picture;
        _draft.images = {..._draft.images, 'background': picture.name};
      });
    } catch (_) {
      if (mounted) setState(() => _error = s.themeImageInvalid);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Future<void> _save({bool copy = false}) async {
    if (_locked) return;
    final library = widget.library;
    if (_original != library.selected) {
      setState(() => _error = s.themeChanged);
      return;
    }
    final String name;
    try {
      final input = displayTitle(
        _name.text,
        maxCharacters: maxThemeNameCharacters,
      );
      name = copy && input == _original.config.name
          ? library.availableName(input)
          : input;
    } on FormatException {
      setState(() => _error = s.themeNameInvalid);
      return;
    }
    _begin();
    try {
      final package = ThemePackage.edited(
        _draft.build(name),
        background: _picture,
      );
      try {
        await library.save(_original, package, asCopy: copy);
      } on ThemeWriteUnconfirmed {
        _unconfirmed = jsonEncode(package.config);
        rethrow;
      }
      if (mounted) Navigator.of(context).pop();
    } catch (error) {
      if (!mounted) return;
      setState(() {
        _busy = false;
        _error = themeErrorMessage(s, error);
      });
    }
  }

  Future<void> _reload() async {
    if (_busy) return;
    _begin();
    final library = widget.library;
    try {
      await library.reload();
      if (!mounted) return;
      if (library.selected.item.encoding == _unconfirmed) {
        Navigator.of(context).pop();
        return;
      }
      setState(() {
        _unconfirmed = null;
        _error = _original == library.selected
            ? s.themeSaveFailed
            : s.themeChanged;
      });
    } catch (_) {
      if (mounted) setState(() => _error = s.themeUnconfirmed);
    } finally {
      if (mounted) setState(() => _busy = false);
    }
  }

  Widget _controls() {
    final theme = Theme.of(context);
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 14,
      children: [
        TextField(
          key: const ValueKey('theme-name'),
          controller: _name,
          decoration: InputDecoration(labelText: s.themeName),
          onChanged: (_) => setState(() => _error = null),
        ),
        HelpLabel(
          message: s.themeLayerHint,
          child: Text(s.themeLayer, style: theme.textTheme.labelLarge),
        ),
        Wrap(
          spacing: 8,
          runSpacing: 4,
          children: [
            for (final (id, label) in [
              (null, s.themeAllViews),
              ('compact', s.themeCompactViews),
              ('highContrast', s.themeContrastViews),
            ])
              ChoiceChip(
                key: ValueKey('theme-layer-${id ?? "all"}'),
                label: Text(label),
                selected: _draft.layer == id,
                onSelected: (_) => _refresh(() => _draft.layer = id),
              ),
          ],
        ),
        Wrap(
          spacing: 4,
          runSpacing: 4,
          children: [
            for (final (section, label) in [
              (ThemeSection.colors, s.themePalette),
              (ThemeSection.type, s.themeType),
              (ThemeSection.layout, s.themeShape),
              (ThemeSection.backdrop, s.themeBackdrop),
              (ThemeSection.motion, s.themeMotion),
              (ThemeSection.controls, s.themeControls),
              if (_renderer.appearance.variables.isNotEmpty)
                (ThemeSection.variables, s.themeVariables),
            ])
              HelpLabel(
                message: section != _section
                    ? null
                    : switch (section) {
                        ThemeSection.colors => s.themeLightDarkHint,
                        ThemeSection.controls => s.themeControlHint,
                        ThemeSection.variables => s.themeVariableHint,
                        _ => null,
                      },
                child: Semantics(
                  selected: section == _section,
                  child: TextButton(
                    key: ValueKey('theme-section-${section.name}'),
                    style: TextButton.styleFrom(
                      backgroundColor: section == _section
                          ? theme.colorScheme.secondaryContainer
                          : null,
                      foregroundColor: section == _section
                          ? theme.colorScheme.onSecondaryContainer
                          : theme.colorScheme.onSurfaceVariant,
                      padding: const EdgeInsets.symmetric(horizontal: 12),
                    ),
                    onPressed: () => setState(() => _section = section),
                    child: Text(label),
                  ),
                ),
              ),
          ],
        ),
        if (_section != ThemeSection.controls &&
            _section != ThemeSection.variables)
          ThemeEditorFields(
            draft: _draft,
            strings: s,
            data: _renderer,
            section: _section,
            onChange: _change,
            pickImage: widget.library.assets == null ? null : _pick,
            removeImage: () => _refresh(() {
              _picture = null;
              _draft.images = {..._draft.images}..remove('background');
            }),
          ),
      ],
    );
  }

  void _togglePreview() {
    FocusScope.of(context).unfocus();
    setState(() => _showPreview = !_showPreview);
  }

  Widget _body(BuildContext context, BoxConstraints bounds) {
    final wide = bounds.maxWidth >= MediaQuery.textScalerOf(context).scale(740);
    final padding = EdgeInsets.all(wide ? 24 : 16);
    return Row(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        if (!_showPreview || wide)
          Expanded(
            child: CustomScrollView(
              key: const PageStorageKey('theme-edit-scroll'),
              controller: _scroll,
              slivers: [
                SliverPadding(
                  padding: padding,
                  sliver: SliverToBoxAdapter(child: _controls()),
                ),
                if (_section == ThemeSection.controls)
                  SliverPadding(
                    padding: padding.copyWith(top: 0),
                    sliver: ThemeControlFields(
                      group: _controlGroup,
                      onGroupChanged: (value) =>
                          setState(() => _controlGroup = value),
                      draft: _draft,
                      renderer: _renderer,
                      strings: s,
                      onChange: _change,
                    ),
                  ),
                if (_section == ThemeSection.variables)
                  SliverPadding(
                    padding: padding.copyWith(top: 0),
                    sliver: ThemeVariables(
                      draft: _draft,
                      renderer: _renderer,
                      strings: s,
                      onChange: (draft) => _refresh(() => _draft = draft),
                      onInvalid: () =>
                          setState(() => _error = s.themeVariableInvalid),
                    ),
                  ),
              ],
            ),
          ),
        if (_showPreview && wide) const VerticalDivider(width: 1),
        if (_showPreview)
          Expanded(
            child: SingleChildScrollView(
              key: const PageStorageKey('theme-sample-scroll'),
              primary: false,
              padding: padding,
              child: ThemePreview(
                data: _renderer.forScript(
                  MaterialLocalizations.of(context).scriptCategory,
                ),
                control: _section == ThemeSection.controls
                    ? _controlGroup
                    : null,
                strings: s,
                name: _name.text,
                picture: _picture,
              ),
            ),
          ),
      ],
    );
  }

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final narrow = MediaQuery.sizeOf(context).width < 600;
    final keyboard = MediaQuery.viewInsetsOf(context).bottom > 0;
    return PopScope(
      canPop: !_busy,
      child: Dialog(
        insetPadding: EdgeInsets.all(narrow ? 8 : 24),
        constraints: BoxConstraints(
          maxWidth: _showPreview ? 960 : 640,
          maxHeight: 740,
        ),
        backgroundColor: theme.colorScheme.surface,
        clipBehavior: Clip.antiAlias,
        child: LayoutBuilder(
          builder: (context, bounds) {
            final short = bounds.maxHeight < kMinInteractiveDimension * 6;
            return Column(
              crossAxisAlignment: CrossAxisAlignment.stretch,
              children: [
                ThemeEditorToolbar(
                  strings: s,
                  brightness: _brightness,
                  preview: _showPreview,
                  short: short,
                  onToggle: _locked ? null : _togglePreview,
                  onMode: _locked
                      ? null
                      : (mode) => _refresh(() => _brightness = mode),
                  onReset: _locked ? null : _reset,
                  onClose: _busy ? null : () => Navigator.pop(context),
                ),
                Expanded(
                  child: ExcludeFocus(
                    excluding: _locked,
                    child: AbsorbPointer(
                      absorbing: _locked,
                      child: LayoutBuilder(builder: _body),
                    ),
                  ),
                ),
                if (!keyboard) const Divider(height: 1),
                if (!keyboard)
                  ConstrainedBox(
                    constraints: BoxConstraints(
                      maxHeight: bounds.maxHeight * .36,
                    ),
                    child: SingleChildScrollView(
                      primary: false,
                      padding: const EdgeInsets.all(12),
                      child: Column(
                        crossAxisAlignment: CrossAxisAlignment.stretch,
                        spacing: 8,
                        children: [
                          if (_error case final text?)
                            Semantics(
                              liveRegion: true,
                              child: Text(
                                text,
                                style: TextStyle(
                                  color: theme.colorScheme.error,
                                ),
                              ),
                            ),
                          Wrap(
                            alignment: WrapAlignment.end,
                            runSpacing: 6,
                            spacing: 8,
                            crossAxisAlignment: WrapCrossAlignment.center,
                            children: [
                              if (_unconfirmed == null && _original.id != 0)
                                TextButton(
                                  key: const ValueKey('theme-save-copy'),
                                  onPressed: _busy
                                      ? null
                                      : () => _save(copy: true),
                                  child: Text(s.themeSaveCopy),
                                ),
                              if (_unconfirmed != null)
                                FilledButton.icon(
                                  key: const ValueKey('theme-reconcile'),
                                  onPressed: _busy ? null : _reload,
                                  icon: const Icon(Icons.refresh_rounded),
                                  label: Text(s.themeReload),
                                )
                              else
                                FilledButton(
                                  key: const ValueKey('theme-save'),
                                  onPressed: _busy ? null : _save,
                                  child: Text(s.themeSaveApply),
                                ),
                            ],
                          ),
                        ],
                      ),
                    ),
                  ),
              ],
            );
          },
        ),
      ),
    );
  }
}
