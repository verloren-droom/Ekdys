import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_config.dart';
import '../../theme/theme_reader.dart';
import 'theme_value_field.dart';

/// Variable names come from the selected theme. Build only the visible rows.
class ThemeVariables extends StatelessWidget {
  const ThemeVariables({
    super.key,
    required this.draft,
    required this.renderer,
    required this.strings,
    required this.onChange,
    required this.onInvalid,
  });

  final ThemeDraft draft;
  final ThemeRenderer renderer;
  final ClientStrings strings;
  final ValueChanged<ThemeDraft> onChange;
  final VoidCallback onInvalid;

  @override
  Widget build(BuildContext context) {
    final values = renderer.appearance.variables.entries.toList(
      growable: false,
    );
    return SliverList.builder(
      itemCount: values.length,
      itemBuilder: (context, index) {
        final MapEntry(:key, :value) = values[index];
        final fieldKey = ValueKey('theme-variable-$key');
        if (value is String) {
          return ThemeColorField(
            key: fieldKey,
            title: key,
            strings: strings,
            current: themeColor(value),
            onPicked: (color) {
              try {
                onChange(
                  draft.withVariable(key, colorHex(color), renderer.brightness),
                );
              } on FormatException {
                onInvalid();
              }
            },
          );
        }
        return ListTile(
          key: fieldKey,
          contentPadding: EdgeInsets.zero,
          title: Text(key),
          subtitle: Text('$value'),
          trailing: const Icon(Icons.edit_outlined),
          onTap: () async {
            ThemeDraft? candidate;
            final result = await editThemeValue(
              context,
              fieldKey: const ValueKey('theme-variable-input'),
              title: key,
              strings: strings,
              initial: '$value',
              number: true,
              validate: (text) {
                final number = num.tryParse(text.replaceAll(',', '.'));
                if (number == null || !number.isFinite) {
                  return strings.themeVariableInvalid;
                }
                try {
                  candidate = draft.withVariable(
                    key,
                    number,
                    renderer.brightness,
                  );
                  return null;
                } on FormatException {
                  return strings.themeVariableInvalid;
                }
              },
            );
            if (context.mounted && result != null && result != '$value') {
              onChange(candidate!);
            }
          },
        );
      },
    );
  }
}
