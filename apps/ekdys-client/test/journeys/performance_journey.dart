// Native measurement entrypoint, excluded from the product.
import 'dart:async';
import 'dart:convert';
import 'dart:developer' show Timeline;
import 'dart:io';
import 'dart:ui' show FramePhase, FrameTiming;

import 'package:ekdys_client/app.dart';
import 'package:ekdys_client/bridge/client_bridge.dart';
import 'package:ekdys_client/platform/account_platform.dart';
import 'package:ekdys_client/platform/theme_asset_store.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/theme/theme_package.dart';
import 'package:ekdys_client/widgets/navigation/client_navigation.dart';
import 'package:ekdys_client/widgets/navigation/navigation_entry.dart';
import 'package:flutter/gestures.dart';
import 'package:material_ui/material_ui.dart';
import 'package:path_provider/path_provider.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../support/client_theme.dart';

Future<void> main(List<String> arguments) async {
  WidgetsFlutterBinding.ensureInitialized();
  final frames = <FrameTiming>[];
  WidgetsBinding.instance.addTimingsCallback(frames.addAll);
  final phases = <Map<String, Object>>[];
  final inputs = <Map<String, Object>>[];
  final memory = <Map<String, Object>>[];
  final support = await getApplicationSupportDirectory();
  final themes = await loadTestThemes(
    await SharedPreferencesAsync().getString('appearance.performance-empty'),
    assets: ThemeAssetStore(
      Directory('${support.path}/appearance/performance'),
    ),
  );
  final bridge = ClientBridge();
  final accountCapabilities = await AccountPlatform.capabilities();
  runApp(
    EkdysClient(
      accountCapabilities: accountCapabilities,
      bridge: bridge,
      themes: themes,
    ),
  );
  await WidgetsBinding.instance.waitUntilFirstFrameRasterized;
  stdout.writeln('EKDYS_PERF_READY');
  await stdout.flush();
  if (arguments.contains('--startup-only')) exit(0);

  void sampleMemory(String phase) => memory.add({
    'phase': phase,
    'rss_bytes': ProcessInfo.currentRss,
    'max_rss_bytes': ProcessInfo.maxRss,
  });

  Future<void> phase(String name, Future<void> Function() operation) async {
    final start = Timeline.now;
    await operation();
    phases.add({'name': name, 'start_us': start, 'end_us': Timeline.now});
    sampleMemory(name);
  }

  Future<void> nextFrame() async {
    WidgetsBinding.instance.scheduleFrame();
    await WidgetsBinding.instance.endOfFrame;
  }

  Future<void> tap(String key, {double? dragBy}) async {
    Element? found;
    void visit(Element element) {
      if (element.widget.key == ValueKey(key)) found = element;
      element.visitChildren(visit);
    }

    visit(WidgetsBinding.instance.rootElement!);
    final box = found?.findRenderObject() as RenderBox?;
    if (box == null || !box.hasSize) throw StateError('missing_$key');
    final position = box.localToGlobal(box.size.center(Offset.zero));
    final start = Timeline.now;
    GestureBinding.instance.handlePointerEvent(
      PointerDownEvent(pointer: 1, position: position),
    );
    final end = position + Offset(dragBy ?? 0, 0);
    if (dragBy != null) {
      GestureBinding.instance.handlePointerEvent(
        PointerMoveEvent(
          pointer: 1,
          position: end,
          delta: Offset(dragBy, 0),
          buttons: 1,
        ),
      );
    }
    GestureBinding.instance.handlePointerEvent(
      PointerUpEvent(pointer: 1, position: end),
    );
    await nextFrame();
    inputs.add({'key': key, 'input_to_frame_submit_us': Timeline.now - start});
  }

  try {
    sampleMemory('first_frame');
    await phase(
      'idle_2s',
      () async => Future<void>.delayed(const Duration(seconds: 2)),
    );
    await phase('sidebar_20_resizes', () async {
      for (var i = 0; i < 20; i++) {
        await tap('resize-navigation-edge', dragBy: i.isEven ? 240 : -240);
        await Future<void>.delayed(const Duration(milliseconds: 220));
      }
    });
    await themes.importPackages([
      for (var i = 0; i < 20; i++)
        ThemePackage.json(
          jsonEncode({'name': 'Theme $i', 'seedColor': '#087f5b'}),
        ),
    ]);
    await phase('pages_with_20_saved_themes', () async {
      for (var i = 0; i < 20; i++) {
        await tap(i.isEven ? 'navigation-settings' : 'navigation-plugins');
        await Future<void>.delayed(const Duration(milliseconds: 80));
      }
    });
    // Exercise the retained Flutter tree independently of native window mapping.
    await phase('retained_window_20_resumes', () async {
      final binding = WidgetsBinding.instance;
      for (var i = 0; i < 20; i++) {
        binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
        binding.handleAppLifecycleStateChanged(AppLifecycleState.hidden);
        await Future<void>.delayed(const Duration(milliseconds: 100));
        binding.handleAppLifecycleStateChanged(AppLifecycleState.inactive);
        binding.handleAppLifecycleStateChanged(AppLifecycleState.resumed);
        await nextFrame();
      }
    });
    final scroll = ScrollController();
    final selection = ValueNotifier(-1);
    var builtRows = 0;
    var builtShortcuts = 0;
    final shortcuts = List.generate(10000, (i) {
      builtShortcuts++;
      return NavigationItem(
        id: 'item-$i',
        label: 'Tool $i',
        selected: false,
        onPressed: () => selection.value = i,
      );
    });
    final fixtureStart = Timeline.now;
    runApp(
      MaterialApp(
        theme: clientTheme(Brightness.light),
        home: Scaffold(
          body: Row(
            children: [
              ClientNavigation(
                strings: ClientStrings.resolve(const Locale('en')),
                onAccountAction: () {},
                builtInEntries: const [],
                pluginEntries: shortcuts,
              ),
              Expanded(
                child: Column(
                  children: [
                    ValueListenableBuilder<int>(
                      valueListenable: selection,
                      builder: (_, value, _) => Text('Selection $value'),
                    ),
                    Expanded(
                      child: ListView.builder(
                        controller: scroll,
                        itemExtent: 48,
                        itemCount: 100000,
                        itemBuilder: (_, index) {
                          builtRows++;
                          return ListTile(
                            title: Text('Row $index'),
                            subtitle: const Text('Synthetic virtual list'),
                          );
                        },
                      ),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ),
      ),
    );
    await nextFrame();
    phases.add({
      'name': 'synthetic_fixture_first_frame',
      'start_us': fixtureStart,
      'end_us': Timeline.now,
    });
    await phase('virtual_100000_rows_scroll', () async {
      for (var i = 0; i < 240; i++) {
        scroll.jumpTo((i * 720.0) % scroll.position.maxScrollExtent);
        await nextFrame();
      }
    });
    await phase('shortcut_input_during_large_list', () async {
      for (var i = 0; i < 60; i++) {
        await tap('navigation-item-${i % 5}');
        if (selection.value != i % 5) throw StateError('input_mismatch');
      }
    });
    sampleMemory('after_stress');
    await Future<void>.delayed(const Duration(seconds: 2));
    final report = {
      'passed': true,
      'refresh_rate_hz': WidgetsBinding
          .instance
          .platformDispatcher
          .views
          .first
          .display
          .refreshRate,
      'frames': [
        for (final frame in frames)
          {
            'build_start_us': frame.timestampInMicroseconds(
              FramePhase.buildStart,
            ),
            'build_us': frame.buildDuration.inMicroseconds,
            'raster_us': frame.rasterDuration.inMicroseconds,
            'vsync_overhead_us': frame.vsyncOverhead.inMicroseconds,
            'build_to_raster_queue_us':
                frame.timestampInMicroseconds(FramePhase.rasterStart) -
                frame.timestampInMicroseconds(FramePhase.buildFinish),
            'total_us': frame.totalSpan.inMicroseconds,
          },
      ],
      'phases': phases,
      'inputs': inputs,
      'memory': memory,
      'synthetic_rows': 100000,
      'row_build_calls': builtRows,
      'shortcut_models': builtShortcuts,
      'runtime_workload': 'presentation-only; no package opened',
    };
    stdout.writeln('EKDYS_PERF_RESULT ${jsonEncode(report)}');
    await stdout.flush();
    exit(0);
  } catch (_) {
    stdout.writeln('EKDYS_PERF_RESULT {"passed":false}');
    await stdout.flush();
    exit(1);
  }
}
