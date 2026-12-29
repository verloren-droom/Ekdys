import 'dart:async';
import 'dart:io';

import 'package:ekdys_client/account/account_capability.dart';
import 'package:ekdys_client/bridge/device_access.dart';
import 'package:ekdys_client/desktop_tray.dart';
import 'package:ekdys_client/platform/account_platform.dart';
import 'package:ekdys_client/platform/device.dart';
import 'package:ekdys_client/platform/screen_privacy.dart';
import 'package:ekdys_client/platform/system_notifications.dart';
import 'package:ekdys_client/strings.dart';
import 'package:flutter/widgets.dart';

const _request = '1234567890abcdef1234567890abcdef';

Future<void> verifyDesktopNotifications() async {
  final capabilities = await AccountPlatform.capabilities();
  if (!capabilities.containsAll({
    AccountCapability.accountWorkspace,
    AccountCapability.traySync,
  })) {
    throw StateError('Missing desktop account synchronization');
  }
  if (!await DevicePlatform.available('client.clipboard.read')) {
    throw StateError('Missing desktop clipboard adapter');
  }
  final clipboard = await DevicePlatform.request(
    _request,
    'client.clipboard.read',
    1000,
    authorize: true,
    passive: true,
  );
  if (clipboard?['status'] != 'unavailable' || clipboard?.length != 1) {
    throw StateError('Unexpected passive clipboard authorization');
  }
  // Only the Xvfb fixture provides the panel and notification service.
  if (!Platform.isLinux || Platform.environment['EKDYS_TEST_TRAY'] != '1') {
    return;
  }
  if (await ScreenPrivacy.restore(true) != null) {
    throw StateError('Unexpected capture protection on Xvfb');
  }
  final connected = Completer<void>();
  final disconnected = Completer<void>();
  late final DesktopTray tray;
  tray = DesktopTray(
    beforeQuit: () async {},
    onOpen: (_) {},
    onAvailabilityChanged: () {
      final change = tray.available ? connected : disconnected;
      if (!change.isCompleted) change.complete();
    },
  );
  final strings = ClientStrings.resolve(const Locale('en'));
  tray.update(strings, keyboardPresent: false);
  await connected.future;
  stdout.writeln('Connected to the desktop panel');
  final notifications = SystemNotifications();
  final ready = await Future.wait([
    DevicePlatform.available(notificationOperation),
    notifications.requestPermission(),
    notifications.canPost(ClientNotification.announcement),
  ]);
  if (ready.contains(false)) {
    throw StateError('Notification queries did not share recovery: $ready');
  }
  Future<void> cycle(Future<void> Function() hidden) async {
    final closed = Completer<void>();
    final restored = Completer<void>();
    final listener = AppLifecycleListener(
      onHide: closed.complete,
      onShow: restored.complete,
    );
    try {
      stdout.writeln('Close to tray');
      await stdout.flush();
      await closed.future;
      await hidden();
      await restored.future;
      // A show event precedes the first frame drawn for the restored views.
      await WidgetsBinding.instance.endOfFrame;
    } finally {
      listener.dispose();
    }
  }

  final access = DeviceAccess();
  Future<void> verify(
    String request,
    String status, {
    required bool authorize,
    bool passive = true,
  }) async {
    final reply = await access.perform(
      request,
      notificationOperation,
      3000,
      authorize: authorize,
      passive: passive,
      notification: authorize ? null : ['Ekdys', 'Check <inbox>'],
    );
    if (reply['status'] != status) {
      throw StateError('Expected $status, received $reply');
    }
  }

  await cycle(() async {
    await verify(_request, 'unavailable', authorize: true, passive: false);
    await verify(_request, 'authorized', authorize: true);
    await verify(_request, 'ok', authorize: false);
    stdout.writeln('Click notification');
    await stdout.flush();
  });
  await cycle(() async {
    const next = '2234567890abcdef1234567890abcdef';
    await verify(next, 'authorized', authorize: true);
    await verify(next, 'unknown', authorize: false);
    if (await access.available(notificationOperation)) {
      throw StateError('Notification service remained available after exit');
    }
    stdout.writeln('Disconnect panel');
    await stdout.flush();
    await disconnected.future;
  });
  if (tray.available) throw StateError('Disconnected tray remained active');
  await tray.close();
  stdout.writeln('Verified tray delivery, click and panel loss');
  await stdout.flush();
  // Keep both windows alive until the driver has checked their X11 mapping.
  if ((await stdin.first).single != 0x31) {
    throw StateError('Missing confirmation from the desktop fixture');
  }
}
