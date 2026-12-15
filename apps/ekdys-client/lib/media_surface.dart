import 'dart:io';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import 'local_media.dart';

/// The platform view owns its decoder and retires its channel on disposal.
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

  static int _sequence = 0;
  late final _source = MethodChannel('$_type/source/${++_sequence}');

  @override
  void initState() {
    super.initState();
    _source.setMethodCallHandler((call) async {
      if (call.method != 'read') throw MissingPluginException();
      if (call.arguments case [final int offset, final int length]) {
        final bytes = await widget.media.content.readAt(offset, length);
        if (mounted) return bytes;
        bytes.fillRange(0, bytes.length, 0);
      }
      return null;
    });
  }

  @override
  void dispose() {
    _source.setMethodCallHandler(null);
    super.dispose();
  }

  void _connected(int id) {
    if (mounted) widget.onConnected(MethodChannel('$_type/$id'));
  }

  @override
  Widget build(BuildContext context) {
    const codec = StandardMessageCodec();
    final params = {
      'source': _source.name,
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
