import 'package:ekdys_client/navigation/client_page.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/page_layout.dart';
import 'package:flutter/gestures.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(loadClientLanguages);

  for (final device in [PointerDeviceKind.touch, PointerDeviceKind.mouse]) {
    testWidgets('${device.name} can scroll to and open an ancestor', (
      tester,
    ) async {
      tester.view.devicePixelRatio = 1;
      tester.view.physicalSize = const Size(320, 480);
      addTearDown(tester.view.resetPhysicalSize);
      addTearDown(tester.view.resetDevicePixelRatio);
      var page = ClientPage.serverPluginDetails;
      final strings = ClientStrings.resolve(const Locale('en'));
      await tester.pumpWidget(
        MaterialApp(
          home: Scaffold(
            body: StatefulBuilder(
              builder: (context, setState) => Align(
                alignment: Alignment.topCenter,
                child: PageHeader(
                  page: page,
                  strings: strings,
                  onOpen: (next) => setState(() => page = next),
                  padding: const EdgeInsets.all(12),
                ),
              ),
            ),
          ),
        ),
      );
      const title = ValueKey('page-title');
      expect(find.byKey(title).hitTestable(), findsOneWidget);
      expect(find.widgetWithText(TextButton, strings.details), findsNothing);
      final account = find.byKey(const ValueKey('breadcrumb-account'));
      expect(account.hitTestable(), findsNothing);

      final position = tester
          .state<ScrollableState>(find.byType(Scrollable))
          .position;
      final distance = position.maxScrollExtent;
      expect(distance, greaterThan(0));
      final drag = await tester.startGesture(
        tester.getCenter(find.byType(SingleChildScrollView)),
        kind: device,
      );
      for (var step = 0; step < 10; step++) {
        await drag.moveBy(Offset(distance / 8, 0));
        await tester.pump(const Duration(milliseconds: 16));
      }
      await drag.up();
      await tester.pumpAndSettle();
      expect(position.pixels, closeTo(distance, 1));
      expect(account.hitTestable(), findsOneWidget);
      await tester.tap(account);
      await tester.pumpAndSettle();

      expect(page, ClientPage.account);
      expect(tester.widget<Text>(find.byKey(title)).data, strings.user);
      expect(find.byType(SingleChildScrollView), findsNothing);
      expect(tester.takeException(), isNull);
    });
  }
}
