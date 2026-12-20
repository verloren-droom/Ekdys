import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../theme/theme_reader.dart';
import 'theme_color_picker.dart';

/// One input dialog for font names and numeric variables. No change is
/// published until the owner accepts the value.
Future<String?> editThemeValue(
  BuildContext context, {
  required Key fieldKey,
  required String title,
  required ClientStrings strings,
  required String initial,
  required String? Function(String) validate,
  bool number = false,
  String? hint,
}) {
  final form = GlobalKey<FormState>();
  var draft = initial;
  return showDialog<String>(
    context: context,
    builder: (context) => AlertDialog(
      scrollable: true,
      insetPadding: const EdgeInsets.all(16),
      title: Text(title),
      content: Form(
        key: form,
        child: TextFormField(
          key: fieldKey,
          autofocus: true,
          initialValue: initial,
          autocorrect: false,
          enableSuggestions: false,
          keyboardType: number
              ? const TextInputType.numberWithOptions(
                  signed: true,
                  decimal: true,
                )
              : TextInputType.text,
          decoration: InputDecoration(
            hintText: number ? null : strings.themeAuto,
            helperText: hint,
            helperMaxLines: 4,
            errorMaxLines: 4,
          ),
          onChanged: (value) => draft = value.trim(),
          validator: (text) => validate(text?.trim() ?? ''),
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(strings.cancel),
        ),
        if (!number)
          TextButton(
            onPressed: () => Navigator.pop(context, ''),
            child: Text(strings.themeAuto),
          ),
        FilledButton(
          key: const ValueKey('theme-value-confirm'),
          onPressed: () {
            if (form.currentState!.validate()) {
              Navigator.pop(context, draft);
            }
          },
          child: Text(strings.save),
        ),
      ],
    ),
  );
}

class ThemeResetButton extends StatelessWidget {
  const ThemeResetButton({
    super.key,
    required this.path,
    required this.strings,
    required this.onPressed,
  });

  final String path;
  final ClientStrings strings;
  final VoidCallback? onPressed;

  @override
  Widget build(BuildContext context) => IconButton(
    key: ValueKey('theme-reset-$path'),
    tooltip: strings.themeResetField,
    icon: const Icon(Icons.undo_rounded, size: 18),
    onPressed: onPressed,
  );
}

class ThemeColorField extends StatelessWidget {
  const ThemeColorField({
    super.key,
    required this.title,
    required this.current,
    required this.strings,
    required this.onPicked,
    this.fallback,
  });

  final String title;
  final Color? current;
  final Color? fallback;
  final ClientStrings strings;
  final ValueChanged<Color> onPicked;

  @override
  Widget build(BuildContext context) => InkWell(
    onTap: () async {
      final color = await showDialog<Color>(
        context: context,
        builder: (_) => ThemeColorPicker(
          strings: strings,
          initial: current ?? fallback ?? Theme.of(context).colorScheme.primary,
          label: title,
        ),
      );
      if (color != null && context.mounted && color != current) onPicked(color);
    },
    borderRadius: BorderRadius.circular(12),
    child: Padding(
      padding: const EdgeInsets.symmetric(vertical: 10),
      child: Row(
        spacing: 12,
        children: [
          Container(
            height: 28,
            width: 28,
            decoration: BoxDecoration(
              color: current,
              borderRadius: BorderRadius.circular(9),
              border: Border.all(
                color: Theme.of(context).colorScheme.outlineVariant,
              ),
            ),
            child: current == null
                ? const Icon(Icons.auto_awesome_outlined, size: 16)
                : null,
          ),
          Expanded(
            child: Wrap(
              alignment: WrapAlignment.spaceBetween,
              spacing: 8,
              crossAxisAlignment: WrapCrossAlignment.center,
              children: [
                Text(title),
                Text(
                  current == null ? strings.themeAuto : colorHex(current!),
                  style: Theme.of(context).textTheme.labelMedium,
                ),
              ],
            ),
          ),
        ],
      ),
    ),
  );
}
