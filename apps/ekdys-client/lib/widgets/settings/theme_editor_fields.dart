import 'package:material_ui/material_ui.dart';

import '../../display_text.dart';
import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_config.dart';
import '../../theme/theme_reader.dart';
import 'theme_color_picker.dart';
import 'theme_value_field.dart';

enum ThemeSection {
  colors,
  layout,
  type,
  backdrop,
  motion,
  controls,
  variables,
}

class ThemeEditorFields extends StatelessWidget {
  const ThemeEditorFields({
    super.key,
    required this.draft,
    required this.strings,
    required this.data,
    required this.section,
    required this.onChange,
    required this.pickImage,
    required this.removeImage,
  });

  final ThemeDraft draft;
  final ClientStrings strings;
  final ThemeRenderer data;
  final ThemeSection section;
  final void Function(String, Object?) onChange;
  final VoidCallback? pickImage;
  final VoidCallback removeImage;

  ThemeAppearance get appearance => data.appearance;

  Widget _reset(String path) => ThemeResetButton(
    path: path,
    strings: strings,
    onPressed: draft.value(draft.field(path, data.brightness)) == null
        ? null
        : () => onChange(path, null),
  );

  Widget _range(
    String path,
    String label,
    double current,
    double min,
    double max, {
    double step = 1,
    bool percent = false,
    bool milliseconds = false,
  }) {
    final value = percent
        ? '${(current * 100).round()}%'
        : milliseconds
        ? current == 0
              ? strings.themeNoAnimation
              : strings.themeUnitMs(current.round())
        : current.round().toString();
    return Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Row(
          children: [
            Expanded(child: Text(label)),
            Text(value),
            _reset(path),
          ],
        ),
        Semantics(
          label: label,
          child: Slider(
            key: ValueKey('theme-slider-$path'),
            min: min,
            max: max,
            value: current.clamp(min, max),
            divisions: ((max - min) / step).round(),
            label: value,
            onChanged: (next) => onChange(
              path,
              step >= 1 ? next.round() : (next * 100).round() / 100,
            ),
          ),
        ),
      ],
    );
  }

  Widget _color(
    String path,
    String title,
    Color current, {
    ValueChanged<Color>? onPicked,
  }) {
    return Row(
      children: [
        Expanded(
          child: ThemeColorField(
            key: ValueKey('theme-color-$path'),
            strings: strings,
            title: title,
            current: current,
            onPicked: onPicked ?? (color) => onChange(path, colorHex(color)),
          ),
        ),
        if (onPicked == null) _reset(path),
      ],
    );
  }

  List<Widget> _palette(BuildContext context) {
    final colors = data.colorScheme;
    final mode = data.brightness.name;
    final seed = appearance.seedColor;
    final s = strings;
    return [
      _color('seedColor', s.themeSeed, seed),
      Wrap(
        children: [
          for (final color in themeSwatches)
            ThemeSwatch(
              key: ValueKey('theme-swatch-${colorHex(color)}'),
              color: color,
              selected: color == seed,
              onPressed: () => onChange('seedColor', colorHex(color)),
            ),
        ],
      ),
      const Divider(),
      Text(s.themeLightDarkHint, style: Theme.of(context).textTheme.bodySmall),
      for (final (id, label, value) in [
        ('primary', s.themePrimary, colors.primary),
        ('surface', s.themeSurface, colors.surface),
        ('background', s.themePageColor, data.scaffoldBackgroundColor),
        ('navigation', s.themeNavColor, colors.surfaceContainerLow),
        ('text', s.themeTextColor, colors.onSurface),
        (
          'controls.navigation.selectedBackground',
          s.themeSelected,
          appearance.controls['navigation'].color('selectedBackground') ??
              appearance.controls['navigation'].color('background') ??
              colors.surfaceContainerLow,
        ),
        (
          'controls.conversation.incomingBackground',
          s.themeIncomingBubble,
          appearance.controls['conversation'].color('incomingBackground') ??
              colors.surfaceContainerHigh,
        ),
        (
          'controls.conversation.outgoingBackground',
          s.themeBubble,
          appearance.controls['conversation'].color('outgoingBackground') ??
              colors.primaryContainer,
        ),
      ])
        _color('$mode.$id', label, value),
    ];
  }

  List<Widget> _layout() {
    final a = appearance;
    final s = strings;
    return [
      _range(
        'controls.buttons.radius',
        s.themeCorner,
        a.controls['buttons'].number('radius') ?? 10,
        0,
        32,
      ),
      _range(
        'controls.cards.radius',
        s.themeCardCorner,
        a.controls['cards'].number('radius') ?? 16,
        0,
        32,
      ),
      _range(
        'controls.inputs.radius',
        s.themeInputCorner,
        a.controls['inputs'].number('radius') ?? 4,
        0,
        32,
      ),
      _range(
        'navigation.radius',
        s.themeNavigationCorner,
        a.navigation.radius,
        0,
        24,
      ),
      _range(
        'controls.conversation.radius',
        s.themeBubbleCorner,
        a.controls['conversation'].number('radius') ?? 18,
        0,
        32,
      ),
      _range(
        'layout.sectionInset',
        s.themeSectionInset,
        a.layout.sectionInset,
        0,
        36,
      ),
      _range('layout.sectionGap', s.themeGap, a.layout.sectionGap, 0, 32),
      _range(
        'layout.pageInset',
        s.themeInset,
        a.layout.pageInset ?? (draft.layer == 'compact' ? 16 : 24),
        0,
        48,
      ),
      _range('layout.rowHeight', s.themeRowHeight, a.layout.rowHeight, 48, 80),
    ];
  }

  List<Widget> _type() {
    final a = appearance;
    final s = strings;
    return [
      _range(
        'fontScale',
        s.themeTextScale,
        a.fontScale,
        0.85,
        1.4,
        step: .05,
        percent: true,
      ),
      for (final (role, title) in [
        ('title', s.themeTitleScale),
        ('body', s.themeBodyScale),
        ('label', s.themeLabelScale),
        ('headline', s.themeHeadlineScale),
        ('display', s.themeDisplayScale),
      ])
        _range(
          'typography.$role.scale',
          title,
          a.typography.scale(role),
          0.8,
          1.6,
          step: .05,
          percent: true,
        ),
      _FontField(
        key: ValueKey((draft, draft.layer)),
        strings: s,
        family: a.fontFamily,
        onChange: (value) => onChange('fontFamily', value),
      ),
    ];
  }

  List<Widget> _background(BuildContext context) {
    final s = strings;
    final backdrop = appearance.backdrop;
    final stops = backdrop.gradient?.colors;
    final mode = data.brightness.name;
    final path = '$mode.backdrop.gradient';
    final hasImage = draft.images.containsKey('background');
    return [
      Row(
        children: [
          Expanded(child: Text(s.themeGradient)),
          Switch(
            key: const ValueKey('theme-gradient'),
            value: stops != null,
            onChanged: (enabled) => onChange(
              path,
              enabled
                  ? [
                      colorHex(data.scaffoldBackgroundColor),
                      colorHex(data.colorScheme.primaryContainer),
                    ]
                  : false,
            ),
          ),
          _reset(path),
        ],
      ),
      if (stops != null) ...[
        for (var i = 0; i < stops.length; i++)
          Row(
            children: [
              Expanded(
                child: _color(
                  '$path.$i',
                  i == 0
                      ? s.themeGradientStart
                      : i == stops.length - 1
                      ? s.themeGradientEnd
                      : s.themeGradientStop(i),
                  stops[i],
                  onPicked: (value) => onChange(
                    path,
                    draft.gradientStops(data.brightness)..[i] = colorHex(value),
                  ),
                ),
              ),
              if (stops.length > 2)
                IconButton(
                  key: ValueKey('theme-gradient-remove-$i'),
                  tooltip: s.themeGradientRemove,
                  onPressed: () => onChange(
                    path,
                    draft.gradientStops(data.brightness)..removeAt(i),
                  ),
                  icon: const Icon(Icons.remove_circle_outline_rounded),
                ),
            ],
          ),
        if (stops.length < ThemeBackdrop.maxStops)
          Align(
            alignment: AlignmentDirectional.centerStart,
            child: TextButton.icon(
              key: const ValueKey('theme-gradient-add'),
              onPressed: () {
                final i = stops.length - 1;
                final middle = Color.lerp(stops[i - 1], stops[i], .5)!;
                onChange(
                  path,
                  draft.gradientStops(data.brightness)
                    ..insert(i, colorHex(middle)),
                );
              },
              icon: const Icon(Icons.add_rounded),
              label: Text(s.themeGradientAdd),
            ),
          ),
        _range(
          '$mode.backdrop.angle',
          s.themeGradientAngle,
          backdrop.angle,
          -360,
          360,
          step: 5,
        ),
      ],
      const Divider(),
      if (pickImage != null && draft.layer != null)
        Text(s.themeImageScope, style: Theme.of(context).textTheme.bodySmall),
      if (pickImage != null)
        Wrap(
          spacing: 8,
          runSpacing: 8,
          children: [
            OutlinedButton.icon(
              key: const ValueKey('theme-image'),
              icon: const Icon(Icons.image_outlined),
              label: Text(s.themePickImage),
              onPressed: pickImage,
            ),
            if (hasImage)
              TextButton(
                onPressed: removeImage,
                child: Text(s.themeRemoveImage),
              ),
          ],
        )
      else
        Text(s.themeImageUnavailable),
      if (hasImage) ...[
        _range(
          'backdrop.imageOpacity',
          s.themeImageOpacity,
          backdrop.imageOpacity,
          0,
          1,
          step: .01,
          percent: true,
        ),
        Text(s.themeImageFit),
        Wrap(
          spacing: 8,
          children: [
            for (final (fit, label) in [
              (BoxFit.cover, s.themeCover),
              (BoxFit.contain, s.themeContain),
              (BoxFit.fitWidth, s.themeFitWidth),
              (BoxFit.fitHeight, s.themeFitHeight),
            ])
              ChoiceChip(
                label: Text(label),
                selected: backdrop.imageFit == fit,
                onSelected: (_) => onChange('backdrop.imageFit', fit.name),
              ),
            _reset('backdrop.imageFit'),
          ],
        ),
        _range(
          'backdrop.alignX',
          s.themeImageHorizontal,
          backdrop.alignment.x,
          -1,
          1,
          step: .05,
          percent: true,
        ),
        _range(
          'backdrop.alignY',
          s.themeImageVertical,
          backdrop.alignment.y,
          -1,
          1,
          step: .05,
          percent: true,
        ),
      ],
    ];
  }

  @override
  Widget build(BuildContext context) => Column(
    crossAxisAlignment: CrossAxisAlignment.stretch,
    spacing: 8,
    children: switch (section) {
      ThemeSection.colors => _palette(context),
      ThemeSection.variables => [Text(strings.themeVariableHint)],
      ThemeSection.controls => [Text(strings.themeControlHint)],
      ThemeSection.layout => _layout(),
      ThemeSection.type => _type(),
      ThemeSection.backdrop => _background(context),
      ThemeSection.motion => [
        if (MediaQuery.disableAnimationsOf(context))
          Text(strings.themeReduceMotion),
        _range(
          'pageMotion.durationMs',
          strings.themePageDuration,
          appearance.pageMotion.durationMs.toDouble(),
          0,
          300,
          step: 10,
          milliseconds: true,
        ),
        _range(
          'navigation.animationMs',
          strings.themeSidebarDuration,
          appearance.navigation.animationMs.toDouble(),
          0,
          300,
          step: 10,
          milliseconds: true,
        ),
      ],
    },
  );
}

class _FontField extends StatelessWidget {
  const _FontField({
    super.key,
    required this.strings,
    required this.family,
    required this.onChange,
  });

  final ClientStrings strings;
  final String? family;
  final ValueChanged<String?> onChange;

  @override
  Widget build(BuildContext context) => ListTile(
    contentPadding: EdgeInsets.zero,
    title: Text(strings.themeSystemFont),
    subtitle: Text(family ?? strings.themeAuto),
    trailing: const Icon(Icons.edit_outlined),
    onTap: () async {
      final selected = await editThemeValue(
        context,
        strings: strings,
        fieldKey: const ValueKey('theme-font'),
        title: strings.themeSystemFont,
        initial: family ?? '',
        validate: (text) {
          if (text.isEmpty) return null;
          try {
            displayTitle(text, maxCharacters: 80);
            return null;
          } on FormatException {
            return strings.themeFontInvalid;
          }
        },
      );
      if (context.mounted && selected != null && selected != family) {
        onChange(selected.isEmpty ? null : selected);
      }
    },
  );
}
