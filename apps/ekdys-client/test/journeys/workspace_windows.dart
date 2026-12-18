import 'dart:async';
import 'dart:io';
import 'dart:ui' show FlutterView;

import 'package:ekdys_client/workspace_window.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

// Exercise the installed runner and a real engine without opening a user session.
Future<void> main() async {
  final binding = WidgetsFlutterBinding.ensureInitialized();
  FlutterError.onError = (details) {
    FlutterError.presentError(details);
    exit(1);
  };
  final views = ValueNotifier(<FlutterView>[]);
  final closed = <int>[];
  final windows = WorkspaceWindow((id) {
    closed.add(id);
    views.value = views.value.where((view) => view.viewId != id).toList();
  });
  runApp(
    ValueListenableBuilder(
      valueListenable: views,
      builder: (_, children, child) => ViewAnchor(
        view: ViewCollection(
          views: [
            for (final view in children)
              View(
                key: ValueKey(view.viewId),
                view: view,
                child: const ColoredBox(color: Color(0xff255088)),
              ),
          ],
        ),
        child: child!,
      ),
      child: const ColoredBox(color: Color(0xff343434)),
    ),
  );

  Future<void> waitFor(bool Function() done) async {
    while (!done()) {
      await binding.endOfFrame;
    }
  }

  Future<int> open(String title) async {
    final view = await windows.open(title);
    if (view == null || view == binding.platformDispatcher.implicitView) {
      throw StateError('No separate view for $title');
    }
    views.value = [...views.value, view];
    await binding.endOfFrame;
    await waitFor(() => view.physicalSize.shortestSide > 1);
    return view.viewId;
  }

  Future<void> verify() async {
    await binding.waitUntilFirstFrameRasterized;
    if (!await windows.available()) throw StateError('Missing window support');
    final first = await open('First workspace');
    final second = await open('Second workspace');
    stdout.writeln('Both workspace views opened');
    await windows.focus(first);
    await windows.close(first);
    await waitFor(() => closed.isNotEmpty);
    if (closed.single != first || views.value.single.viewId != second) {
      throw StateError('Closing the first workspace affected the second');
    }
    await windows.close(first);
    await windows.focus(first);
    await windows.focusMain();
    await windows.focus(second);
    await windows.close(second);
    stdout.writeln('Both close requests returned');
    await waitFor(
      () => binding.platformDispatcher.views.length == 1 && closed.length >= 2,
    );
    if (closed.length != 2 || closed.last != second || views.value.isNotEmpty) {
      throw StateError('Unexpected close events $closed');
    }
    stdout.writeln('Both workspace views closed and the main view survived');
    await open('Workspace open at application exit');
    if (binding.platformDispatcher.views.length != 2) {
      throw StateError('Expected one workspace alongside the main view');
    }
  }

  try {
    await verify().timeout(const Duration(seconds: 15));
    windows.dispose();
    stdout.writeln('Quitting with a live workspace');
    await stdout.flush();
    await const MethodChannel('app.ekdys/desktop').invokeMethod<void>('quit');
  } catch (error, stack) {
    stderr.writeln('$error\n$stack');
    exit(1);
  }
}
