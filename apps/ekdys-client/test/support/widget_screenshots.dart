import 'dart:io';
import 'dart:ui' as ui;

import 'package:flutter/rendering.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';
import 'package:flutter_test/flutter_test.dart';

const screenshotDirectory = String.fromEnvironment('EKDYS_TEST_IMAGE_OUTPUT');

class ScreenshotTestBinding extends AutomatedTestWidgetsFlutterBinding {
  @override
  bool get disableShadows => false;
}

Future<void> loadScreenshotFonts(WidgetTester tester) async {
  if (screenshotDirectory.isNotEmpty) {
    await tester.runAsync(() async {
      for (final (family, path) in [
        ('Preview', const String.fromEnvironment('EKDYS_TEST_FONT')),
        ('Roboto', const String.fromEnvironment('EKDYS_TEST_UI_FONT')),
        ('MaterialIcons', const String.fromEnvironment('EKDYS_TEST_ICONS')),
        ('monospace', const String.fromEnvironment('EKDYS_TEST_MONO_FONT')),
      ]) {
        if (path.isEmpty) continue;
        await (FontLoader(
          family,
        )..addFont(File(path).readAsBytes().then(ByteData.sublistView))).load();
      }
    });
  }
}

Future<void> captureWidgetScreenshot(
  WidgetTester tester,
  GlobalKey root,
  String name,
) async {
  if (screenshotDirectory.isEmpty) return;
  await tester.runAsync(() async {
    final boundary =
        root.currentContext!.findRenderObject()! as RenderRepaintBoundary;
    final snapshot = await boundary.toImage(pixelRatio: 2);
    try {
      final data = (await snapshot.toByteData(format: ui.ImageByteFormat.png))!;
      await File('$screenshotDirectory/$name.png')
          .writeAsBytes(Uint8List.sublistView(data));
    } finally {
      snapshot.dispose();
    }
  });
}
