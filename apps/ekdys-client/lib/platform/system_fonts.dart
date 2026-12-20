import 'package:flutter/foundation.dart';

/// Keep locale-specific font selection out of theme definitions.
List<String>? get systemFontFallback => switch (defaultTargetPlatform) {
  TargetPlatform.windows => const ['Microsoft YaHei UI', 'Microsoft YaHei'],
  _ => null,
};
