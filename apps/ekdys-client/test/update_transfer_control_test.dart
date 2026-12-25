import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/updates/release_asset.dart';
import 'package:ekdys_client/updates/update_transfer.dart';
import 'package:ekdys_client/widgets/settings/update_transfer_control.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

class _ControlledDownload extends ClientUpdateTransfer {
  @override
  UpdateTransferStage stage = UpdateTransferStage.downloading;
  @override
  final asset = const ReleaseAsset(
    id: 42,
    name: 'ekdys-0.2.0-macos-arm64.dmg',
    bytes: 10000,
    sha256: '',
  );
  @override
  final ValueNotifier<int> progress = ValueNotifier(0);
  int reads = 0;
  @override
  int get received {
    reads++;
    return progress.value;
  }

  void transition(UpdateTransferStage next) {
    stage = next;
    notifyListeners();
  }

  @override
  void dispose() {
    progress.dispose();
    super.dispose();
  }
}

void main() {
  testWidgets('muting, replacing and removing a control detach pending work', (
    tester,
  ) async {
    final first = _ControlledDownload();
    final second = _ControlledDownload()..progress.value = 1000;
    addTearDown(first.dispose);
    addTearDown(second.dispose);
    Widget host(_ControlledDownload transfer, {bool enabled = true}) =>
        MaterialApp(
          home: Scaffold(
            body: TickerMode(
              enabled: enabled,
              child: UpdateTransferControl(
                transfer: transfer,
                strings: ClientStrings.resolve(const Locale('zh')),
              ),
            ),
          ),
        );
    final toggle = find.byKey(const ValueKey('update-progress-toggle'));
    final bar = find.byType(LinearProgressIndicator);
    await tester.pumpWidget(host(first));
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    first.progress.value = 200;
    first.progress.value = 300;
    await tester.pumpWidget(host(first, enabled: false));
    final muted = first.reads;
    first.progress.value = 400;
    await tester.pump(const Duration(seconds: 2));
    expect(first.reads, muted);

    await tester.pumpWidget(host(first));
    await tester.pumpAndSettle();
    expect(tester.widget<LinearProgressIndicator>(bar).value, 0.04);
    first.progress.value = 500;
    await tester.pumpWidget(host(second));
    expect(find.byKey(const ValueKey('update-progress-details')), findsNothing);
    final replaced = first.reads;
    first.progress.value = 600;
    await tester.pump(const Duration(seconds: 2));
    expect(first.reads, replaced);
    expect(tester.widget<LinearProgressIndicator>(bar).value, 0.1);

    await tester.tap(toggle);
    await tester.pumpAndSettle();
    second.progress.value = 2000;
    second.progress.value = 3000;
    await tester.pumpWidget(const SizedBox.shrink());
    final removed = second.reads;
    second.progress.value = 4000;
    await tester.pump(const Duration(seconds: 2));
    expect(second.reads, removed);
  });

  testWidgets('progress and speed sample only while visible', (tester) async {
    final transfer = _ControlledDownload();
    final scroll = ScrollController();
    addTearDown(transfer.dispose);
    addTearDown(scroll.dispose);
    final lifecycle = tester.binding.handleAppLifecycleStateChanged;
    final toggle = find.byKey(const ValueKey('update-progress-toggle'));
    final bar = find.byType(LinearProgressIndicator);
    double? fraction() => tester.widget<LinearProgressIndicator>(bar).value;
    Future<void> expectIdle() async {
      final reads = transfer.reads;
      await tester.pump(const Duration(minutes: 1));
      expect(transfer.reads, reads);
    }

    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: SingleChildScrollView(
            controller: scroll,
            child: Column(
              children: [
                ListenableBuilder(
                  listenable: transfer,
                  builder: (context, child) => UpdateTransferControl(
                    transfer: transfer,
                    strings: ClientStrings.resolve(const Locale('zh')),
                  ),
                ),
                const SizedBox(height: 1000),
              ],
            ),
          ),
        ),
      ),
    );
    await tester.pumpAndSettle();
    transfer.progress.value = 100;
    await tester.pump();
    expect(fraction(), 0.01);
    for (var i = 101; i <= 1000; i++) {
      transfer.progress.value = i;
    }
    await tester.pump(const Duration(milliseconds: 99));
    expect(fraction(), 0.01);
    await tester.pump(const Duration(milliseconds: 1));
    expect(fraction(), 0.1);
    await expectIdle();

    await tester.tap(toggle);
    await tester.pumpAndSettle();
    transfer.progress.value = 1200;
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('200 B/s'), findsOneWidget);
    lifecycle(AppLifecycleState.inactive);
    lifecycle(AppLifecycleState.hidden);
    final before = transfer.reads;
    transfer.progress.value = 5000;
    await expectIdle();
    expect(transfer.reads, before);
    lifecycle(AppLifecycleState.inactive);
    lifecycle(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(fraction(), 0.5);
    expect(find.text('0 B/s'), findsOneWidget);
    transfer.progress.value = 5300;
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('300 B/s'), findsOneWidget);

    lifecycle(AppLifecycleState.inactive);
    lifecycle(AppLifecycleState.hidden);
    lifecycle(AppLifecycleState.inactive);
    lifecycle(AppLifecycleState.resumed);
    await tester.pumpAndSettle();
    expect(find.text('0 B/s'), findsOneWidget);
    transfer.progress.value = 5500;
    transfer.transition(UpdateTransferStage.paused);
    transfer.transition(UpdateTransferStage.downloading);
    await tester.pumpAndSettle();
    expect(fraction(), 0.55);
    await expectIdle();

    scroll.jumpTo(300);
    await tester.pumpAndSettle();
    final offscreen = transfer.reads;
    transfer.progress.value = 7000;
    await expectIdle();
    expect(transfer.reads, offscreen);
    scroll.jumpTo(0);
    await tester.pumpAndSettle();
    expect(fraction(), 0.7);
    expect(find.text('0 B/s'), findsOneWidget);
    transfer.progress.value = 7500;
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('500 B/s'), findsOneWidget);
    await tester.pump(const Duration(seconds: 1));
    expect(find.text('0 B/s'), findsOneWidget);
    await expectIdle();
    transfer.progress.value = 8000;
    await tester.tap(toggle);
    await tester.pumpAndSettle();
    await expectIdle();
    await tester.pumpWidget(const SizedBox.shrink());
  });
}
