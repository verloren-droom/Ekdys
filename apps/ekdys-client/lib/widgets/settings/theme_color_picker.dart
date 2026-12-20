import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_reader.dart';

const themeSwatches = [
  Color(0xff5266eb),
  Color(0xff7737b3),
  Color(0xffb73c71),
  Color(0xffbb4933),
  Color(0xffae7127),
  Color(0xff237657),
  Color(0xff147584),
  Color(0xff325475),
];

class ThemeSwatch extends StatelessWidget {
  const ThemeSwatch({
    super.key,
    required this.color,
    required this.onPressed,
    this.selected = false,
    this.label,
  });

  final Color color;
  final bool selected;
  final VoidCallback onPressed;
  final String? label;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    return Semantics(
      selected: selected,
      child: IconButton(
        tooltip: label ?? colorHex(color),
        onPressed: onPressed,
        icon: DecoratedBox(
          decoration: BoxDecoration(
            shape: BoxShape.circle,
            color: color,
            border: Border.all(color: colors.outlineVariant),
          ),
          child: SizedBox.square(
            dimension: 30,
            child: selected
                ? Icon(
                    Icons.check_rounded,
                    size: 18,
                    color: contrastingInk(color),
                  )
                : null,
          ),
        ),
      ),
    );
  }
}

class ThemeColorPicker extends StatefulWidget {
  const ThemeColorPicker({
    super.key,
    required this.strings,
    required this.initial,
    required this.label,
  });

  final ClientStrings strings;
  final Color initial;
  final String label;

  @override
  State<ThemeColorPicker> createState() => _ThemeColorPickerState();
}

class _ThemeColorPickerState extends State<ThemeColorPicker> {
  late HSVColor _color = HSVColor.fromColor(widget.initial);
  late final _hex = TextEditingController(text: colorHex(widget.initial));
  bool _invalid = false;

  @override
  void dispose() {
    _hex.dispose();
    super.dispose();
  }

  void _update(HSVColor color) {
    setState(() {
      _color = color;
      _invalid = false;
      _hex.text = colorHex(color.toColor());
    });
  }

  void _parse(String input) {
    final hex = input.trim();
    setState(() {
      try {
        _color = HSVColor.fromColor(
          themeColor(hex.startsWith('#') ? hex : '#$hex'),
        );
        _invalid = false;
      } on FormatException {
        _invalid = true;
      }
    });
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    Widget slider(
      String label,
      double value,
      HSVColor Function(double) update, {
      double max = 1,
    }) => Column(
      crossAxisAlignment: CrossAxisAlignment.start,
      children: [
        Text(label),
        Semantics(
          label: label,
          child: Slider(
            value: value,
            max: max,
            onChanged: (v) => _update(update(v)),
          ),
        ),
      ],
    );
    return AlertDialog(
      insetPadding: const EdgeInsets.all(16),
      scrollable: true,
      title: Text(widget.label),
      content: SizedBox(
        width: 360,
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.stretch,
          mainAxisSize: MainAxisSize.min,
          spacing: 12,
          children: [
            Container(
              height: 64,
              decoration: BoxDecoration(
                color: _color.toColor(),
                borderRadius: BorderRadius.circular(14),
                border: Border.all(
                  color: Theme.of(context).colorScheme.outlineVariant,
                ),
              ),
            ),
            TextField(
              key: const ValueKey('theme-color-hex'),
              controller: _hex,
              autocorrect: false,
              enableSuggestions: false,
              onChanged: _parse,
              decoration: InputDecoration(
                labelText: s.themeHex,
                errorText: _invalid ? s.themeInvalidColor : null,
              ),
            ),
            slider(s.themeHue, _color.hue, _color.withHue, max: 360),
            slider(s.themeSaturation, _color.saturation, _color.withSaturation),
            slider(s.themeValue, _color.value, _color.withValue),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(
          key: const ValueKey('theme-color-confirm'),
          onPressed: _invalid
              ? null
              : () => Navigator.pop(context, _color.toColor()),
          child: Text(s.themePickColor),
        ),
      ],
    );
  }
}
