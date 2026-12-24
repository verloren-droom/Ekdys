import 'dart:io';

import 'package:flutter_test/flutter_test.dart';

void main() {
  test('only platform adapters depend on native APIs and system plugins', () {
    final nativeImport = RegExp(
      r'''^\s*(?:import|export)\s+['"](?:dart:(?:io|ffi)['"]|package:(?:file_selector|path_provider|shared_preferences|url_launcher)/|[^'"]*platform/host_channel\.dart['"])''',
      multiLine: true,
    );
    // Keyboard controls and input formatters legitimately use flutter/services.
    final nativeChannel = RegExp(
      r'\b(?:MethodChannel|EventChannel|BasicMessageChannel|PlatformException|MissingPluginException)\b',
    );
    final violations = <String>[];
    for (final file in Directory(
      'lib',
    ).listSync(recursive: true, followLinks: false).whereType<File>()) {
      final path = file.path.replaceAll(r'\', '/');
      if (!path.endsWith('.dart') || path.startsWith('lib/platform/')) continue;
      final source = file.readAsStringSync();
      if (nativeImport.hasMatch(source) || nativeChannel.hasMatch(source)) {
        violations.add(path);
      }
    }
    expect(
      violations,
      isEmpty,
      reason: 'Move system access behind lib/platform.',
    );
  });
}
