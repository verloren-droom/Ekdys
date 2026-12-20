import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../media_playback.dart';

const mediaChannelName = 'app.ekdys/media';

/// Owns the native handle. Only the presentation surface can dispose it.
/// The caller receives the narrower MediaPlayback interface.
final class NativeMediaPlayer implements MediaPlayback {
  NativeMediaPlayer(int id, {this.timeout = const Duration(seconds: 2)})
    : _channel = MethodChannel('$mediaChannelName/$id');

  final MethodChannel _channel;
  final Duration timeout;
  bool _closed = false;

  @override
  Future<PlaybackState?> request(
    PlaybackCommand command, [
    int? position,
  ]) async {
    if (_closed ||
        (command == PlaybackCommand.seek) != (position != null) ||
        (position != null && position < 0)) {
      throw const PlaybackFailure();
    }
    final Object? reply;
    try {
      reply = await _channel
          .invokeMethod<Object>(command.name, position)
          .timeout(timeout);
    } on PlatformException {
      throw const PlaybackFailure();
    } on MissingPluginException {
      throw const PlaybackFailure();
    } on TimeoutException {
      throw const PlaybackFailure();
    }
    if (_closed) throw const PlaybackFailure();
    return switch (reply) {
      {'status': 'loading'} => null,
      {
        'status': 'ready',
        'duration': final int duration,
        'position': final int current,
        'playing': final bool playing,
      }
          when duration > 0 && current >= 0 && current <= duration =>
        (duration: duration, position: current, playing: playing),
      {'status': 'failed', 'code': final int code} => throw PlaybackFailure(
        code,
      ),
      _ => throw const PlaybackFailure(),
    };
  }

  Future<void> close() async {
    if (_closed) return;
    _closed = true;
    try {
      await _channel.invokeMethod<void>('dispose');
    } on MissingPluginException {
      // The platform view already removed its handler.
    } on PlatformException {
      FlutterError.reportError(
        FlutterErrorDetails(exception: StateError('media_cleanup_failed')),
      );
    }
  }

  @visibleForTesting
  String get channelName => _channel.name;
}
