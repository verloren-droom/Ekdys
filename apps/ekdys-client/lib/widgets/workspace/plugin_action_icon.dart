import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';

extension PluginActionGlyph on PluginActionIcon {
  IconData get glyph => switch (this) {
    PluginActionIcon.add => Icons.add_rounded,
    PluginActionIcon.personAdd => Icons.person_add_alt_1_outlined,
    PluginActionIcon.groupAdd => Icons.group_add_outlined,
    PluginActionIcon.inbox => Icons.inbox_outlined,
    PluginActionIcon.refresh => Icons.refresh,
    PluginActionIcon.more => Icons.more_horiz,
    PluginActionIcon.search => Icons.search,
    PluginActionIcon.history => Icons.history,
    PluginActionIcon.latest => Icons.vertical_align_bottom,
    PluginActionIcon.bell => Icons.notifications_none_rounded,
    PluginActionIcon.terminal => Icons.terminal_rounded,
    PluginActionIcon.tune => Icons.tune_rounded,
    PluginActionIcon.key => Icons.key_rounded,
    PluginActionIcon.globe => Icons.language_rounded,
    PluginActionIcon.bellOff => Icons.notifications_off_outlined,
  };
}
