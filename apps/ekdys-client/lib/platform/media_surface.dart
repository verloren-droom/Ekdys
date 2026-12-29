import 'dart:async';
import 'dart:io';
import 'dart:math' show min;

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../cli_error.dart';
import '../diagnostics.dart';
import '../local_media.dart';
import '../media_playback.dart';
import '../media_source.dart';
import 'media_player.dart';

/// Flutter retains a queue for each incoming channel. Keep a single listener
/// and revoke each borrow independently, including reads still in flight.
class _MediaSources {
  _MediaSources() {
    ServicesBinding.instance.defaultBinaryMessenger.setMessageHandler(
      '$mediaChannelName/source',
      _handle,
    );
  }

  static const _codec = StandardMethodCodec();
  final _active = <int, MediaSource>{};
  int _sequence = 0;

  int attach(MediaSource content) {
    final id = ++_sequence;
    _active[id] = content;
    return id;
  }

  void detach(int id) => _active.remove(id);

  Future<ByteData?> _handle(ByteData? message) async {
    if (message == null) return null;
    final call = _codec.decodeMethodCall(message);
    if (call.method != 'read') return null;
    if (call.arguments case [
      final int id,
      final int offset,
      final int length,
    ]) {
      final source = _active[id];
      if (source != null &&
          source.isOpen &&
          offset >= 0 &&
          offset < source.size &&
          length > 0) {
        bool current() => identical(_active[id], source) && source.isOpen;
        // Decoders can request the entire remainder or a buffer past EOF.
        // Serve at most one block, without adding two untrusted integers.
        final available = min(
          source.size - offset,
          source.blockSize - offset % source.blockSize,
        );
        final count = min(length, available);
        Uint8List? bytes;
        try {
          bytes = await source.readAt(offset, count);
          if (current()) {
            if (bytes.isEmpty || bytes.length > count) {
              throw const FormatException('media_block_invalid');
            }
            return _codec.encodeSuccessEnvelope(bytes);
          }
        } catch (error, stack) {
          if (current() && !_cancelled(error)) {
            reportFailure('media_read_failed', stack);
          }
        } finally {
          // StandardMethodCodec copies into its own envelope synchronously.
          bytes?.fillRange(0, bytes.length, 0);
        }
      }
    }
    return _codec.encodeSuccessEnvelope(null);
  }

  static bool _cancelled(Object error) => switch (error) {
    CliOperationError(code: 'gui_request_cancelled') ||
    StateError(message: 'gui_request_cancelled') => true,
    _ => false,
  };
}

/// Owns the native player and borrows the caller's media source.
class MediaSurface extends StatefulWidget {
  const MediaSurface({
    super.key,
    required this.media,
    required this.onConnected,
    this.onSuspended,
  });

  final LocalMedia media;
  final ValueChanged<MediaPlayback?> onConnected;
  final VoidCallback? onSuspended;

  @override
  State<MediaSurface> createState() => _MediaSurfaceState();
}

class _MediaSurfaceState extends State<MediaSurface>
    with WidgetsBindingObserver {
  static final _sources = _MediaSources();
  static final _desktop = Platform.isLinux || Platform.isWindows;
  int? _id;
  NativeMediaPlayer? _player;
  int? _texture;
  bool _hidden = false;

  @override
  void initState() {
    super.initState();
    WidgetsBinding.instance.addObserver(this);
    _hidden = _isHidden(WidgetsBinding.instance.lifecycleState);
    if (!_hidden) _open();
  }

  @override
  void didUpdateWidget(MediaSurface oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.media, widget.media)) {
      _retire();
      if (!_hidden) _open();
    }
  }

  bool _isHidden(AppLifecycleState? state) =>
      state == AppLifecycleState.paused ||
      state == AppLifecycleState.hidden ||
      state == AppLifecycleState.detached;

  @override
  void didChangeAppLifecycleState(AppLifecycleState state) {
    // A brief return to inactive may go straight back to hidden.
    if (_hidden && state == AppLifecycleState.inactive) return;
    final hidden = _isHidden(state);
    if (_hidden == hidden) return;
    _hidden = hidden;
    if (hidden) {
      // A suspended engine may not draw a frame to dispose the platform view.
      _retire();
      widget.onSuspended?.call();
    } else {
      _open();
    }
    setState(() {});
  }

  void _open() {
    final media = widget.media;
    if (!media.content.isOpen) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted && !_hidden && identical(media, widget.media)) {
          widget.onConnected(null);
        }
      });
      return;
    }
    final id = _sources.attach(media.content);
    _id = id;
    if (_desktop) unawaited(_openDesktopPlayer(id, media));
  }

  Future<void> _openDesktopPlayer(int id, LocalMedia media) async {
    final video = media.aspectRatio != null;
    final player = NativeMediaPlayer(id);
    try {
      final texture = await player.createTexture(
        size: media.content.size,
        blockBytes: media.content.blockSize,
        audio: media.hasAudio,
        video: video,
      );
      _connected(id, player, texture: video ? texture : null);
    } on PlaybackFailure catch (failure, stack) {
      if (_id != id) return;
      _retire();
      widget.onConnected(null);
      if (failure.diagnostic case final code?) reportFailure(code, stack);
    }
  }

  void _connected(int id, NativeMediaPlayer player, {int? texture}) {
    // A platform view may finish creation while hidden, with no disposal
    // frame until the window returns. Release its decoder immediately.
    if (_id != id || !widget.media.content.isOpen) {
      unawaited(player.close());
      if (_id == id) {
        _retire();
        widget.onConnected(null);
      }
      return;
    }
    _player = player;
    if (texture != null) setState(() => _texture = texture);
    widget.onConnected(player);
  }

  void _retire() {
    if (_id case final id?) _sources.detach(id);
    _id = null;
    _texture = null;
    final player = _player;
    _player = null;
    if (player != null) unawaited(player.close());
  }

  @override
  void dispose() {
    WidgetsBinding.instance.removeObserver(this);
    _retire();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final id = _id;
    if (id == null) return const SizedBox.shrink();
    if (_desktop) {
      final texture = _texture;
      return texture == null
          ? const SizedBox.shrink()
          : Texture(textureId: texture);
    }
    void connected(int viewId) => _connected(id, NativeMediaPlayer(viewId));

    const codec = StandardMessageCodec();
    final params = {
      'id': id,
      'size': widget.media.content.size,
      'format': widget.media.aspectRatio == null ? 'audio' : 'video',
    };
    final key = ValueKey(id);
    if (Platform.isIOS) {
      return UiKitView(
        key: key,
        viewType: mediaChannelName,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: connected,
      );
    }
    if (Platform.isMacOS) {
      return AppKitView(
        key: key,
        viewType: mediaChannelName,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: connected,
      );
    }
    if (Platform.isAndroid) {
      return AndroidView(
        key: key,
        viewType: mediaChannelName,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: connected,
      );
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (id == _id) widget.onConnected(null);
    });
    return const SizedBox.shrink();
  }
}
