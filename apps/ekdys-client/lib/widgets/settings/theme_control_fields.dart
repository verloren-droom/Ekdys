import 'package:material_ui/material_ui.dart';

import '../../strings.dart';
import '../../theme/theme.dart';
import '../../theme/theme_config.dart';
import '../../theme/theme_reader.dart';
import 'theme_value_field.dart';

/// The import schema owns the groups, allowed fields and numeric ranges.
/// Only the selected control and its visible rows are built.
class ThemeControlFields extends StatelessWidget {
  const ThemeControlFields({
    super.key,
    required this.group,
    required this.onGroupChanged,
    required this.draft,
    required this.renderer,
    required this.strings,
    required this.onChange,
  });

  final String group;
  final ValueChanged<String> onGroupChanged;
  final ThemeDraft draft;
  final ThemeRenderer renderer;
  final ClientStrings strings;
  final void Function(String, Object?) onChange;

  Widget _selector() => PopupMenuButton<String>(
    key: const ValueKey('theme-control-group'),
    tooltip: strings.themeControlGroup,
    initialValue: group,
    onSelected: onGroupChanged,
    itemBuilder: (_) => [
      for (final name in themeControlFields.keys)
        PopupMenuItem(
          key: ValueKey('theme-group-$name'),
          value: name,
          child: Text(themeControlLabel(strings, name)),
        ),
    ],
    child: InputDecorator(
      decoration: InputDecoration(labelText: strings.themeControlGroup),
      child: Row(
        children: [
          Expanded(child: Text(themeControlLabel(strings, group))),
          const Icon(Icons.keyboard_arrow_down_rounded),
        ],
      ),
    ),
  );

  @override
  Widget build(BuildContext context) {
    final fields = themeControlFields[group]!.toList(growable: false);
    final style = renderer.appearance.controls.effective(group);
    return SliverList.builder(
      itemCount: fields.length + 1,
      itemBuilder: (context, index) {
        if (index == 0) return _selector();
        final field = fields[index - 1];
        final title = themeControlLabel(strings, field);
        final path = '${renderer.brightness.name}.controls.$group.$field';
        final range = themeControlRanges[field];
        final value = range == null
            ? ThemeColorField(
                key: ValueKey('theme-color-$path'),
                title: title,
                strings: strings,
                current: style.color(field),
                fallback: renderer.colorScheme.primary,
                onPicked: (color) => onChange(path, colorHex(color)),
              )
            : _number(context, path, title, style.number(field), range);
        return Row(
          children: [
            Expanded(child: value),
            ThemeResetButton(
              path: path,
              strings: strings,
              onPressed: draft.value(path) == null
                  ? null
                  : () => onChange(path, null),
            ),
          ],
        );
      },
    );
  }

  Widget _number(
    BuildContext context,
    String path,
    String title,
    double? current,
    (double, double) range,
  ) {
    final display = current == null
        ? ''
        : current == current.roundToDouble()
        ? current.toInt().toString()
        : current.toString();
    return ListTile(
      key: ValueKey('theme-number-$path'),
      contentPadding: EdgeInsets.zero,
      title: Text(title),
      subtitle: Text(current == null ? strings.themeAuto : display),
      trailing: const Icon(Icons.edit_outlined, size: 18),
      onTap: () async {
        final message = strings.themeNumberRange(
          minimum: range.$1.toInt(),
          maximum: range.$2.toInt(),
        );
        num? candidate;
        final result = await editThemeValue(
          context,
          strings: strings,
          title: title,
          fieldKey: const ValueKey('theme-control-input'),
          number: true,
          hint: message,
          initial: display,
          validate: (text) {
            final value = num.tryParse(text.replaceAll(',', '.'));
            if (value == null ||
                !value.isFinite ||
                value < range.$1 ||
                value > range.$2) {
              return message;
            }
            candidate = value;
            return null;
          },
        );
        if (context.mounted && result != null && candidate != current) {
          onChange(path, candidate);
        }
      },
    );
  }
}

String themeControlLabel(ClientStrings s, String key) => switch (key) {
  'buttons' => s.themeControlButtons,
  'filledButtons' => s.themeControlFilledButtons,
  'outlinedButtons' => s.themeControlOutlinedButtons,
  'textButtons' => s.themeControlTextButtons,
  'navigation' => s.themeControlNavigation,
  'header' => s.themeControlHeader,
  'statusBar' => s.themeControlStatusBar,
  'inputs' => s.themeControlInputs,
  'cards' => s.themeControlCards,
  'menus' => s.themeControlMenus,
  'dialogs' => s.themeControlDialogs,
  'chips' => s.themeControlChips,
  'switches' => s.themeControlSwitches,
  'tooltips' => s.themeControlTooltips,
  'scrollbars' => s.themeControlScrollbars,
  'pluginList' => s.themeControlPluginList,
  'accountProfile' => s.themeControlAccountProfile,
  'conversation' => s.themeControlConversation,
  'announcementDialog' => s.themeControlAnnouncementDialog,
  'announcementToast' => s.themeControlAnnouncementToast,
  'radius' => s.themeControlRadius,
  'background' => s.themeControlBackground,
  'foreground' => s.themeControlForeground,
  'border' => s.themeControlBorder,
  'borderWidth' => s.themeControlBorderWidth,
  'elevation' => s.themeControlElevation,
  'fontSize' => s.themeControlFontSize,
  'height' => s.themeControlHeight,
  'paddingHorizontal' => s.themeControlPaddingHorizontal,
  'paddingVertical' => s.themeControlPaddingVertical,
  'hoverBackground' => s.themeControlHoverBackground,
  'focusBackground' => s.themeControlFocusBackground,
  'pressedBackground' => s.themeControlPressedBackground,
  'hoverForeground' => s.themeControlHoverForeground,
  'focusForeground' => s.themeControlFocusForeground,
  'pressedForeground' => s.themeControlPressedForeground,
  'disabledBackground' => s.themeControlDisabledBackground,
  'disabledForeground' => s.themeControlDisabledForeground,
  'selectedBackground' => s.themeControlSelectedBackground,
  'selectedForeground' => s.themeControlSelectedForeground,
  'titleSize' => s.themeControlTitleSize,
  'bodySize' => s.themeControlBodySize,
  'labelSize' => s.themeControlLabelSize,
  'cursorColor' => s.themeControlCursorColor,
  'selectionColor' => s.themeControlSelectionColor,
  'errorBorder' => s.themeControlErrorBorder,
  'focusedBorder' => s.themeControlFocusedBorder,
  'labelColor' => s.themeControlLabelColor,
  'hintColor' => s.themeControlHintColor,
  'activeTrack' => s.themeControlActiveTrack,
  'activeThumb' => s.themeControlActiveThumb,
  'inactiveTrack' => s.themeControlInactiveTrack,
  'inactiveThumb' => s.themeControlInactiveThumb,
  'thickness' => s.themeControlThickness,
  'thumbColor' => s.themeControlThumbColor,
  'trackColor' => s.themeControlTrackColor,
  'activeBorder' => s.themeControlActiveBorder,
  'spacing' => s.themeControlSpacing,
  'administratorColor' => s.themeControlAdministratorColor,
  'signOutColor' => s.themeControlSignOutColor,
  'incomingBackground' => s.themeControlIncomingBackground,
  'incomingForeground' => s.themeControlIncomingForeground,
  'outgoingBackground' => s.themeControlOutgoingBackground,
  'outgoingForeground' => s.themeControlOutgoingForeground,
  'quoteAccent' => s.themeControlQuoteAccent,
  'quoteBackground' => s.themeControlQuoteBackground,
  'quoteForeground' => s.themeControlQuoteForeground,
  _ => throw ArgumentError.value(key, 'key'),
};
