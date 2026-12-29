import 'dart:async';

import 'package:flutter/foundation.dart';
import 'package:flutter/services.dart';

import '../diagnostics.dart';
import '../media_playback.dart';

const mediaChannelName = 'app.ekdys/media';

/// Owns the native handle. Only the presentation surface can dispose it.
/// The caller receives the narrower MediaPlayback interface.
final class NativeMediaPlayer implements MediaPlayback {
  NativeMediaPlayer(this._id, {this.timeout = const Duration(seconds: 2)})
    : _channel = MethodChannel('$mediaChannelName/$_id');

  static const _invalid = PlaybackFailure(diagnostic: 'media_response_invalid');
  final int _id;
  final MethodChannel _channel;
  final Duration timeout;
  Future<void>? _closing;

  Future<Object?> _invoke(
    MethodChannel channel,
    String method,
    Object? args,
  ) async {
    final reply = channel.invokeMethod<Object>(method, args);
    try {
      return await reply.timeout(timeout);
    } on FormatException catch (_, stack) {
      if (method == 'create') unawaited(close());
      Error.throwWithStackTrace(_invalid, stack);
    } on MissingPluginException catch (_, stack) {
      Error.throwWithStackTrace(const PlaybackFailure(), stack);
    } on PlatformException catch (error, stack) {
      Error.throwWithStackTrace(
        error.code == 'media_unavailable'
            ? const PlaybackFailure()
            : const PlaybackFailure(diagnostic: 'media_channel_failed'),
        stack,
      );
    } on TimeoutException catch (_, stack) {
      // Even a malformed late reply may belong to an installed decoder.
      // An explicit host rejection, however, never grants us a handle.
      if (method == 'create') {
        reply
            .onError<FormatException>((_, _) => null)
            .then((_) => close())
            .ignore();
      }
      Error.throwWithStackTrace(
        const PlaybackFailure(diagnostic: 'media_playback_timeout'),
        stack,
      );
    }
  }

  Future<int> createTexture({
    required int size,
    required int blockBytes,
    required bool audio,
    required bool video,
  }) async {
    final texture = await _invoke(
      const MethodChannel(mediaChannelName),
      'create',
      {
        'id': _id,
        'size': size,
        'blockBytes': blockBytes,
        'audio': audio,
        'video': video,
      },
    );
    if (texture is int && texture >= 0) return texture;
    unawaited(close());
    throw _invalid;
  }

  @override
  Future<PlaybackState?> request(
    PlaybackCommand command, [
    int? position,
  ]) async {
    if (_closing != null ||
        (command == PlaybackCommand.seek) != (position != null) ||
        (position != null && position < 0)) {
      throw const PlaybackFailure();
    }
    final reply = await _invoke(_channel, command.name, position);
    if (_closing != null) throw const PlaybackFailure();
    return switch (reply) {
      {'status': 'loading'} when reply.length == 1 => null,
      {
        'status': 'ready',
        'duration': final int duration,
        'position': final int current,
        'playing': final bool playing,
      }
          when reply.length == 4 &&
              duration > 0 &&
              current >= 0 &&
              current <= duration =>
        (duration: duration, position: current, playing: playing),
      {'status': 'failed', 'code': final int code} when reply.length == 2 =>
        throw PlaybackFailure(code: code),
      {'status': 'failed'} when reply.length == 1 =>
        throw const PlaybackFailure(),
      _ => throw _invalid,
    };
  }

  Future<void> close() {
    if (_closing case final pending?) return pending;
    final done = Completer<void>();
    _closing = done.future;
    done.complete(_dispose());
    return done.future;
  }

  Future<void> _dispose() async {
    try {
      await _channel.invokeMethod<void>('dispose').timeout(timeout);
    } on MissingPluginException {
      // The platform view already removed its handler.
    } on Exception catch (_, stack) {
      reportFailure('media_cleanup_failed', stack);
    }
  }

  @visibleForTesting
  String get channelName => _channel.name;
}
