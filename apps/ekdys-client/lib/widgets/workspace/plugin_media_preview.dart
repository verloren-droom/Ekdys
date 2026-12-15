import 'dart:async';
import 'dart:io';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../local_media.dart';
import '../../strings.dart';

bool get supportsLocalMediaPlayback =>
    Platform.isMacOS || Platform.isIOS || Platform.isAndroid;

typedef _Playback = ({int duration, int position, bool playing});
typedef _PlaybackRequest = ({String command, int? position});

class PluginMediaPreview extends StatefulWidget {
  const PluginMediaPreview({
    super.key,
    required this.bytes,
    required this.format,
    required this.strings,
    required this.loading,
    this.failure,
  });

  final Uint8List? bytes;
  final LocalMediaFormat format;
  final ClientStrings strings;
  final bool loading;
  final String? failure;

  @override
  State<PluginMediaPreview> createState() => _PluginMediaPreviewState();
}

class _PluginMediaPreviewState extends State<PluginMediaPreview> {
  MethodChannel? _player;
  Timer? _poll;
  Stopwatch? _preparing;
  _Playback? _playback;
  double? _scrub;
  bool _pending = false;
  _PlaybackRequest? _queued;
  bool _failed = false;
  bool _visible = true;
  late final AppLifecycleListener _lifecycle;

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(
      onHide: () => _show(false),
      onPause: () => _show(false),
      onResume: () => _show(true),
    );
  }

  void _show(bool visible) {
    if (_visible == visible) return;
    setState(() {
      _visible = visible;
      _resetPlayer();
    });
  }

  void _resetPlayer() {
    _poll?.cancel();
    _player = null;
    _preparing = null;
    _playback = null;
    _scrub = null;
    _pending = false;
    _queued = null;
    _failed = false;
  }

  @override
  void didUpdateWidget(PluginMediaPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (oldWidget.bytes != null && !identical(oldWidget.bytes, widget.bytes)) {
      _resetPlayer();
    }
  }

  void _connected(int id) {
    if (!mounted || !_visible || widget.bytes == null) return;
    _player = MethodChannel('app.ekdys/media/$id');
    _preparing = Stopwatch()..start();
    unawaited(_request('state'));
  }

  Future<void> _request(String command, [int? position]) async {
    final player = _player;
    if (player == null) return;
    if (_pending) {
      if (command != 'state') _queued = (command: command, position: position);
      return;
    }
    _poll?.cancel();
    _pending = true;
    _Playback? next;
    var failed = false;
    try {
      final status = await player
          .invokeMapMethod<String, Object?>(command, position)
          .timeout(const Duration(seconds: 2));
      if (!mounted || player != _player) return;
      switch (status) {
        case {
              'status': 'ready',
              'duration': final int duration,
              'position': final int position,
              'playing': final bool playing,
            }
            when duration > 0 &&
                duration <= 30000 &&
                position >= 0 &&
                position <= duration:
          next = (duration: duration, position: position, playing: playing);
        case {'status': 'loading'}:
          failed = _preparing!.elapsed >= const Duration(seconds: 8);
        default:
          failed = true;
      }
    } on PlatformException {
      failed = true;
    } on MissingPluginException {
      failed = true;
    } on TimeoutException {
      failed = true;
    }
    if (!mounted || player != _player) return;
    _pending = false;
    setState(() {
      _playback = next;
      if (next == null) _scrub = null;
      _failed = failed;
    });
    final queued = _queued;
    _queued = null;
    if (failed) return;
    if (queued != null && next != null) {
      unawaited(_request(queued.command, queued.position));
    } else if (next == null || next.playing) {
      _poll = Timer(const Duration(milliseconds: 250), () {
        unawaited(_request('state'));
      });
    }
  }

  @override
  void dispose() {
    _resetPlayer();
    _lifecycle.dispose();
    super.dispose();
  }

  Widget? _surface() {
    final bytes = widget.bytes;
    if (bytes == null || !_visible || _failed) return null;
    final params = {'format': widget.format.name, 'bytes': bytes};
    const type = 'app.ekdys/media';
    const codec = StandardMessageCodec();
    if (Platform.isIOS) {
      return UiKitView(
        key: ObjectKey(bytes),
        viewType: type,
        creationParams: params,
        creationParamsCodec: codec,
        onPlatformViewCreated: _connected,
      );
    }
    return Platform.isMacOS
        ? AppKitView(
            key: ObjectKey(bytes),
            viewType: type,
            creationParams: params,
            creationParamsCodec: codec,
            onPlatformViewCreated: _connected,
          )
        : AndroidView(
            key: ObjectKey(bytes),
            viewType: type,
            creationParams: params,
            creationParamsCodec: codec,
            onPlatformViewCreated: _connected,
          );
  }

  String _time(int milliseconds) {
    final seconds = milliseconds ~/ 1000;
    return '${seconds ~/ 60}:${(seconds % 60).toString().padLeft(2, '0')}';
  }

  @override
  Widget build(BuildContext context) {
    final video = widget.format == LocalMediaFormat.video;
    final colors = Theme.of(context).colorScheme;
    final foreground = video ? Colors.white : colors.onSurface;
    final playback = _playback;
    final failure =
        widget.failure ??
        (_failed ? widget.strings.attachmentPreviewUnsupported : null);
    final waiting =
        widget.loading ||
        ((widget.bytes != null && _visible) &&
            playback == null &&
            failure == null);
    final playing = playback?.playing == true;
    final position = (_scrub?.round() ?? playback?.position ?? 0).clamp(
      0,
      playback?.duration ?? 0,
    );
    final surface = _surface();
    final pendingOrError = switch (failure) {
      final text? => Padding(
        padding: const EdgeInsets.all(12),
        child: Text(
          text,
          textAlign: TextAlign.center,
          style: TextStyle(color: foreground),
        ),
      ),
      null when waiting => SizedBox.square(
        dimension: 24,
        child: CircularProgressIndicator(strokeWidth: 2, color: foreground),
      ),
      _ => null,
    };
    return ColoredBox(
      color: video ? const Color(0xff17181b) : colors.surfaceContainerHigh,
      child: Stack(
        children: [
          if (!video && surface != null)
            PositionedDirectional(
              start: 0,
              top: 0,
              width: 1,
              height: 1,
              child: surface,
            ),
          Column(
            mainAxisSize: MainAxisSize.min,
            children: [
              if (video)
                AspectRatio(
                  aspectRatio: 16 / 9,
                  child: Stack(
                    fit: StackFit.expand,
                    children: [
                      ?surface,
                      if (pendingOrError != null) Center(child: pendingOrError),
                    ],
                  ),
                )
              else if (failure != null)
                pendingOrError!,
              Padding(
                padding: const EdgeInsetsDirectional.fromSTEB(4, 0, 12, 0),
                child: Row(
                  spacing: 4,
                  children: [
                    IconButton(
                      key: const ValueKey('toggle-media-playback'),
                      tooltip: playing
                          ? widget.strings.pauseAttachment
                          : widget.strings.playAttachment,
                      onPressed: playback == null
                          ? null
                          : () =>
                                unawaited(_request(playing ? 'pause' : 'play')),
                      color: foreground,
                      disabledColor: foreground.withValues(alpha: 0.4),
                      icon: Icon(
                        playing
                            ? Icons.pause_rounded
                            : Icons.play_arrow_rounded,
                      ),
                    ),
                    Expanded(
                      child: Slider(
                        padding: const EdgeInsets.all(8),
                        value: position.toDouble(),
                        max: playback?.duration.toDouble() ?? 1,
                        activeColor: video ? Colors.white : colors.primary,
                        inactiveColor: foreground.withValues(alpha: 0.24),
                        onChanged: playback == null
                            ? null
                            : (value) => setState(() => _scrub = value),
                        onChangeEnd: (value) {
                          setState(() => _scrub = null);
                          unawaited(_request('seek', value.round()));
                        },
                      ),
                    ),
                    Text(
                      '${_time(position)} / ${_time(playback?.duration ?? 0)}',
                      style: Theme.of(context).textTheme.labelSmall
                          ?.copyWith(color: foreground),
                    ),
                  ],
                ),
              ),
            ],
          ),
        ],
      ),
    );
  }
}
