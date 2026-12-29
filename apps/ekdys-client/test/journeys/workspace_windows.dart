import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:ui' show FlutterView;

import 'package:ekdys_client/platform/workspace_window.dart';
import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'desktop_notifications.dart';

Future<void> _verifyDocumentReview() async {
  const channel = MethodChannel('app.ekdys/client');
  if (await channel.invokeMethod<String>('reviewedDocumentMode') != 'local') {
    throw StateError('Missing desktop document review');
  }
  final folder = await Directory.systemTemp.createTemp('ekdys-review-');
  try {
    final file = File('${folder.path}/文档.txt');
    const original = 'first\r\n';
    await file.writeAsString(original);
    final snapshot = await channel.invokeListMethod<Object?>(
      'openReviewedDocument',
      [file.path],
    );
    if (snapshot case [final String revision, final Uint8List bytes]
        when revision.isNotEmpty && utf8.decode(bytes) == original) {
      final next = await channel.invokeMethod<String>('saveReviewedDocument', [
        file.path,
        revision,
        utf8.encode('second'),
      ]);
      if (next == null ||
          next == revision ||
          await file.readAsString() != 'second') {
        throw StateError('Missing saved revision');
      }
      await file.writeAsString('external');
      try {
        await channel.invokeMethod<String>('saveReviewedDocument', [
          file.path,
          next,
          utf8.encode('unexpected'),
        ]);
        throw StateError('Replaced an external edit');
      } on PlatformException catch (error) {
        if (error.code != 'document_changed') rethrow;
      }
      if (await file.readAsString() != 'external' ||
          await folder.list().length != 1) {
        throw StateError('Conflict left incorrect contents or pending data');
      }
    } else {
      throw StateError('Missing original revision');
    }
  } finally {
    await folder.delete(recursive: true);
  }
}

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
    await _verifyDocumentReview();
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
    await verifyDesktopNotifications();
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
