import 'dart:async';

import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_view.dart';
import '../../cli_error.dart';
import '../../diagnostics.dart';
import '../../local_media.dart';
import '../../media_source.dart';
import '../../strings.dart';
import 'plugin_media_preview.dart';

/// An ordinary widget declares a resource. Only an expanded player owns a cursor.
class PluginResourcePlayer extends StatefulWidget {
  const PluginResourcePlayer({
    required super.key,
    required this.media,
    required this.open,
    required this.strings,
  });

  final PluginMedia media;
  final MediaOpening Function() open;
  final ClientStrings strings;

  @override
  State<PluginResourcePlayer> createState() => _PluginResourcePlayerState();
}

enum _Failure { unsupported, unavailable }

class _PluginResourcePlayerState extends State<PluginResourcePlayer> {
  BlockMediaSource? _source;
  LocalMedia? _media;
  _Failure? _failure;
  late final AppLifecycleListener _lifecycle;

  @override
  void initState() {
    super.initState();
    _lifecycle = AppLifecycleListener(onHide: _hide);
  }

  void _hide() {
    if (_source == null) return;
    if (_media == null) {
      setState(_collapse);
    } else {
      // The surface retains the paused position and recreates its decoder.
      _source!.discard();
    }
  }

  void _collapse() {
    unawaited(_source?.close());
    _source = null;
    _media = null;
    _failure = null;
  }

  Future<void> _toggle() async {
    if (_source != null || _failure != null) {
      setState(_collapse);
      return;
    }
    BlockMediaSource? source;
    try {
      final opening = widget.open();
      source = opening.source;
      setState(() => _source = source);
      final media = await opening.info;
      if (mounted && identical(source, _source) && source.isOpen) {
        setState(() => _media = media);
      }
    } catch (error, stack) {
      if (!mounted || !identical(source, _source)) return;
      final unsupported =
          error is CliOperationError && error.code == 'media_unsupported';
      final cancelled =
          error is CliOperationError && error.code == 'gui_request_cancelled';
      setState(() {
        _collapse();
        if (!cancelled) {
          _failure = unsupported ? _Failure.unsupported : _Failure.unavailable;
        }
      });
      if (!unsupported && !cancelled) {
        reportFailure(
          error is CliOperationError ? error.code : 'media_read_failed',
          stack,
        );
      }
    }
  }

  @override
  void dispose() {
    _lifecycle.dispose();
    _collapse();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final expanded = _source != null || _failure != null;
    final strings = widget.strings;
    return Card(
      margin: const EdgeInsets.only(top: 8),
      clipBehavior: Clip.antiAlias,
      child: Column(
        mainAxisSize: MainAxisSize.min,
        children: [
          ListTile(
            onTap: _toggle,
            leading: Icon(
              widget.media.format == LocalMediaFormat.audio
                  ? Icons.music_note_outlined
                  : Icons.movie_outlined,
            ),
            title: Text(
              widget.media.resource,
              maxLines: 1,
              overflow: TextOverflow.ellipsis,
            ),
            trailing: Icon(expanded ? Icons.expand_less : Icons.expand_more),
          ),
          if (expanded)
            PluginMediaPreview(
              media: _media,
              format: widget.media.format,
              strings: strings,
              loading: _source != null && _media == null,
              failure: switch (_failure) {
                _Failure.unsupported => strings.attachmentPreviewUnsupported,
                _Failure.unavailable => strings.attachmentUnavailable,
                null => null,
              },
            ),
        ],
      ),
    );
  }
}
