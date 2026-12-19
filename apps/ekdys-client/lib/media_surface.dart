import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'attachment_content.dart';
import 'local_media.dart';

/// Flutter retains a queue for each incoming channel. Keep a single listener
/// and revoke each borrow independently, including reads still in flight.
class _MediaSources {
  _MediaSources() {
    ServicesBinding.instance.defaultBinaryMessenger.setMessageHandler(
      'app.ekdys/media/source',
      _handle,
    );
  }

  static const _codec = StandardMethodCodec();
  final _active = <int, AttachmentContent>{};
  int _sequence = 0;

  int attach(AttachmentContent content) {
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
      if (source != null) {
        Uint8List? bytes;
        try {
          bytes = await source.readAt(offset, length);
          if (identical(_active[id], source) && source.isOpen) {
            return _codec.encodeSuccessEnvelope(bytes);
          }
        } on Exception {
          // The decoder only needs to know that the requested range is unavailable.
        } finally {
          // StandardMethodCodec copies into its own envelope synchronously.
          bytes?.fillRange(0, bytes.length, 0);
        }
      }
    }
    return _codec.encodeSuccessEnvelope(null);
  }
}

/// Owns the native player. The attachment itself belongs to the caller.
class MediaSurface extends StatefulWidget {
  const MediaSurface({
    super.key,
    required this.media,
    required this.onConnected,
    this.onSuspended,
  });

  final LocalMedia media;
  final ValueChanged<MethodChannel?> onConnected;
  final VoidCallback? onSuspended;

  @override
  State<MediaSurface> createState() => _MediaSurfaceState();
}

class _MediaSurfaceState extends State<MediaSurface>
    with WidgetsBindingObserver {
  static const _type = 'app.ekdys/media';
  static final _sources = _MediaSources();
  static final _desktop = Platform.isLinux || Platform.isWindows;
  int? _id;
  MethodChannel? _player;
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
    final id = _sources.attach(widget.media.content);
    _id = id;
    if (_desktop) unawaited(_openDesktopPlayer(id, widget.media));
  }

  Future<void> _openDesktopPlayer(int id, LocalMedia media) async {
    final video = media.aspectRatio != null;
    final player = MethodChannel('$_type/$id');
    int? texture;
    try {
      texture = await const MethodChannel(_type).invokeMethod<int>('create', {
        'id': id,
        'size': media.content.size,
        'blockBytes': AttachmentContent.blockBytes,
        'audio': media.hasAudio,
        'video': video,
      });
    } on MissingPluginException {
      // Built without the system playback backend.
    } on PlatformException {
      // The host could not start this decoder.
    }
    if (_id != id) {
      if (texture != null) await _close(player);
      return;
    }
    if (texture == null) {
      _retire();
      widget.onConnected(null);
      return;
    }
    _player = player;
    if (video) setState(() => _texture = texture);
    widget.onConnected(player);
  }

  static Future<void> _close(MethodChannel player) async {
    try {
      await player.invokeMethod<void>('dispose');
    } on MissingPluginException {
      // The platform view or the engine already removed its handler.
    } on PlatformException {
      // The source is already revoked. Do not log native diagnostics or names.
      FlutterError.reportError(
        FlutterErrorDetails(exception: StateError('media_cleanup_failed')),
      );
    }
  }

  void _retire() {
    if (_id case final id?) _sources.detach(id);
    _id = null;
    _texture = null;
    final player = _player;
    _player = null;
    if (player != null) unawaited(_close(player));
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
    void connected(int viewId) {
      if (id != _id) return;
      final player = MethodChannel('$_type/$viewId');
      _player = player;
      widget.onConnected(player);
    }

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
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: connected,
      );
    }
    if (Platform.isMacOS) {
      return AppKitView(
        key: key,
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: connected,
      );
    }
    if (Platform.isAndroid) {
      return AndroidView(
        key: key,
        viewType: _type,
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
