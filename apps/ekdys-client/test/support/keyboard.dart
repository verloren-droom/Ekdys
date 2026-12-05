import 'package:flutter/services.dart';
import 'package:flutter_test/flutter_test.dart';

void mockKeyboardPresence(bool connected) {
  const channel = EventChannel('app.ekdys/keyboard');
  final messenger =
      TestDefaultBinaryMessengerBinding.instance.defaultBinaryMessenger;
  messenger.setMockStreamHandler(
    channel,
    MockStreamHandler.inline(
      onListen: (_, events) => events.success(connected),
    ),
  );
  addTearDown(() => messenger.setMockStreamHandler(channel, null));
}
