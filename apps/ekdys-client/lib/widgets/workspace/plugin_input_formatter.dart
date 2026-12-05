import 'package:flutter/services.dart';

import '../../bridge/plugin_view.dart';

/// Applies the plugin's UTF-8 budget when an edit or IME composition commits.
final class PluginInputFormatter extends TextInputFormatter {
  PluginInputFormatter(this.input);

  final PluginTextInput Function() input;
  TextEditingValue? _beforeComposition;

  @override
  TextEditingValue formatEditUpdate(
    TextEditingValue oldValue,
    TextEditingValue newValue,
  ) {
    if (!newValue.composing.isCollapsed) {
      if (oldValue.composing.isCollapsed) _beforeComposition = oldValue;
      return newValue;
    }

    final previous = oldValue.composing.isCollapsed
        ? oldValue
        : _beforeComposition ?? TextEditingValue.empty;
    _beforeComposition = null;
    return input().allowsEdit(newValue.text) ? newValue : previous;
  }
}
