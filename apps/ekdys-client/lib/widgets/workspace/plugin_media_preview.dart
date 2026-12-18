import 'dart:async';
import 'dart:math' as math;

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../local_media.dart';
import '../../media_surface.dart';
import '../../strings.dart';

typedef _Playback = ({int duration, int position, bool playing});
typedef _PlaybackRequest = ({String command, int? position});

class PluginMediaPreview extends StatefulWidget {
  const PluginMediaPreview({
    super.key,
    required this.media,
    required this.format,
    required this.strings,
    required this.loading,
    this.failure,
  });

  final LocalMedia? media;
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
  double _trackWidth = 0;
  Duration _retry = Duration.zero;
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
    _poll = null;
    _player = null;
    _retry = Duration.zero;
    _playback = null;
    _scrub = null;
    _pending = false;
    _queued = null;
    _failed = false;
  }

  @override
  void didUpdateWidget(PluginMediaPreview oldWidget) {
    super.didUpdateWidget(oldWidget);
    if (!identical(oldWidget.media, widget.media)) {
      _resetPlayer();
    }
  }

  void _connected(MethodChannel? channel) {
    if (channel == null) {
      setState(() => _failed = true);
      return;
    }
    _player = channel;
    unawaited(_request('state'));
  }

  Duration _nextUpdate(_Playback? state) {
    const second = Duration.millisecondsPerSecond;
    final rate = View.of(context).display.refreshRate;
    final frame = rate > 0 ? (second / rate).ceil() : second;
    if (state == null || state == _playback) {
      // Back off during preparation or a stalled clock. A decoder error is
      // reported by the host and a user command always interrupts the wait.
      _retry = Duration(
        milliseconds: math.min(
          second,
          math.max(frame, _retry.inMilliseconds * 2),
        ),
      );
      if (state == null) return _retry;
    } else {
      _retry = Duration.zero;
    }
    // As in Media3, poll when the thumb can move a logical pixel, the clock
    // changes or playback ends. Never request updates faster than the display.
    final pixel = _trackWidth > 0
        ? (state.duration / _trackWidth).ceil()
        : second;
    final clock = second - state.position % second;
    final remaining = state.duration - state.position;
    final change = math.min(pixel, math.min(clock, remaining));
    return Duration(
      milliseconds: math.max(_retry.inMilliseconds, math.max(frame, change)),
    );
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
      if (!mounted || !identical(player, _player)) return;
      switch (status) {
        case {
              'status': 'ready',
              'duration': final int duration,
              'position': final int position,
              'playing': final bool playing,
            }
            when duration > 0 && position >= 0 && position <= duration:
          next = (duration: duration, position: position, playing: playing);
        case {'status': 'loading'}:
          break;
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
    if (!mounted || !identical(player, _player)) return;
    _pending = false;
    final delay = _nextUpdate(next);
    if (failed || next != _playback) {
      setState(() {
        _playback = next;
        if (next == null) _scrub = null;
        _failed = failed;
      });
    }
    final queued = _queued;
    _queued = null;
    if (failed) return;
    if (queued != null && next != null) {
      unawaited(_request(queued.command, queued.position));
    } else if (next == null || next.playing) {
      _poll = Timer(delay, () {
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

  String _time(int milliseconds) {
    String padded(int value) => value.toString().padLeft(2, '0');
    final seconds = milliseconds ~/ 1000;
    final minutes = seconds ~/ 60;
    final prefix = minutes < 60
        ? minutes.toString()
        : '${minutes ~/ 60}:${padded(minutes % 60)}';
    return '$prefix:${padded(seconds % 60)}';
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
        ((widget.media != null && _visible) &&
            playback == null &&
            failure == null);
    final playing = playback?.playing == true;
    final position = (_scrub?.round() ?? playback?.position ?? 0).clamp(
      0,
      playback?.duration ?? 0,
    );
    final media = widget.media;
    final surface = media != null && _visible && failure == null
        ? MediaSurface(
            key: ObjectKey(media),
            media: media,
            onConnected: _connected,
          )
        : null;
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
                ConstrainedBox(
                  constraints: BoxConstraints(
                    maxHeight: MediaQuery.sizeOf(context).height,
                  ),
                  child: AspectRatio(
                    aspectRatio: media?.aspectRatio ?? 16 / 9,
                    child: Stack(
                      fit: StackFit.expand,
                      children: [
                        ?surface,
                        if (pendingOrError != null)
                          Center(child: pendingOrError),
                      ],
                    ),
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
                      child: LayoutBuilder(
                        builder: (context, constraints) {
                          _trackWidth = constraints.maxWidth;
                          return Slider(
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
                          );
                        },
                      ),
                    ),
                    Flexible(
                      child: FittedBox(
                        fit: BoxFit.scaleDown,
                        child: Text(
                          '${_time(position)} / ${_time(playback?.duration ?? 0)}',
                          style: Theme.of(context).textTheme.labelSmall
                              ?.copyWith(color: foreground),
                        ),
                      ),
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
