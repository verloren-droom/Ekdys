import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'attachment_content.dart';
import 'local_media.dart';

/// Flutter retains a queue for every incoming channel name, even after its
/// listener is removed. Keep a single listener and revoke individual reads.
class _MediaSources {
  _MediaSources() {
    const MethodChannel('app.ekdys/media/source').setMethodCallHandler(_handle);
  }

  final _active = <int, AttachmentContent>{};
  int _sequence = 0;

  int attach(AttachmentContent content) {
    final id = ++_sequence;
    _active[id] = content;
    return id;
  }

  void detach(int id) => _active.remove(id);

  Future<Uint8List?> _handle(MethodCall call) async {
    if (call.method != 'read') throw MissingPluginException();
    if (call.arguments case [
      final int id,
      final int offset,
      final int length,
    ]) {
      final source = _active[id];
      if (source == null) return null;
      final bytes = await source.readAt(offset, length);
      if (identical(_active[id], source)) return bytes;
      bytes.fillRange(0, bytes.length, 0);
    }
    return null;
  }
}

/// Borrows the attachment for exactly one preview.
class MediaSurface extends StatefulWidget {
  const MediaSurface({
    super.key,
    required this.media,
    required this.onConnected,
  });

  final LocalMedia media;
  final ValueChanged<MethodChannel?> onConnected;

  @override
  State<MediaSurface> createState() => _MediaSurfaceState();
}

class _MediaSurfaceState extends State<MediaSurface> {
  static const _type = 'app.ekdys/media';

  static final _sources = _MediaSources();
  late final int _id;
  MethodChannel? _desktopPlayer;
  int? _texture;

  @override
  void initState() {
    super.initState();
    _id = _sources.attach(widget.media.content);
    if (Platform.isLinux || Platform.isWindows) {
      unawaited(_openDesktopPlayer());
    }
  }

  Future<void> _openDesktopPlayer() async {
    final media = widget.media;
    final video = media.aspectRatio != null;
    final player = MethodChannel('$_type/$_id');
    int? texture;
    try {
      texture = await const MethodChannel(_type).invokeMethod<int>('create', {
        'id': _id,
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
    if (texture == null) {
      _sources.detach(_id);
      if (mounted) widget.onConnected(null);
      return;
    }
    if (!mounted) {
      await _closeDesktopPlayer(player);
      return;
    }
    _desktopPlayer = player;
    if (video) setState(() => _texture = texture);
    widget.onConnected(player);
  }

  static Future<void> _closeDesktopPlayer(MethodChannel player) async {
    try {
      await player.invokeMethod<void>('dispose');
    } on MissingPluginException {
      // Engine teardown can retire the native player before the view.
    }
  }

  @override
  void dispose() {
    _sources.detach(_id);
    if (_desktopPlayer case final player?) {
      unawaited(_closeDesktopPlayer(player));
    }
    super.dispose();
  }

  void _connected(int id) {
    if (mounted) widget.onConnected(MethodChannel('$_type/$id'));
  }

  @override
  Widget build(BuildContext context) {
    if (Platform.isLinux || Platform.isWindows) {
      final texture = _texture;
      return texture == null
          ? const SizedBox.shrink()
          : Texture(textureId: texture);
    }
    const codec = StandardMessageCodec();
    final params = {
      'id': _id,
      'size': widget.media.content.size,
      'format': widget.media.aspectRatio == null ? 'audio' : 'video',
    };
    if (Platform.isIOS) {
      return UiKitView(
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    if (Platform.isMacOS) {
      return AppKitView(
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    if (Platform.isAndroid) {
      return AndroidView(
        viewType: _type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    WidgetsBinding.instance.addPostFrameCallback((_) {
      if (mounted) widget.onConnected(null);
    });
    return const SizedBox.shrink();
  }
}
