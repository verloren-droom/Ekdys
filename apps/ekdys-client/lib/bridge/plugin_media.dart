part of 'client_bridge.dart';

/// The view owns one cursor. Even an early collapse can cancel the initial
/// inspection. No request carries a path or a caller-selected resource name.
extension PluginMediaBridge on ClientBridge {
  MediaOpening openMedia(PluginView observed) {
    final id = _widgetId;
    final media = observed.media;
    final workspace = _workspace;
    final generation = _generation;
    bool current() =>
        !_disposed &&
        !_hidden &&
        generation == _generation &&
        id == _widgetId &&
        identical(view, observed) &&
        status == BridgeStatus.active &&
        (workspace == null || workspace.account.session == workspace.session);
    if (id == null || media == null || !current()) {
      throw const CliOperationError('gui_widget_stale');
    }

    late final BlockMediaSource source;
    Future<Map<String, dynamic>> read([Map<String, int>? range]) async {
      final foreground = _foregroundGeneration;
      bool wanted() => source.isOpen && foreground == _foregroundGeneration;
      final fields = {
        'widgetId': id,
        'revision': observed.revision,
        'range': ?range,
      };
      try {
        final reply = workspace == null
            ? await runtime.readMedia(fields, wanted)
            : await workspace.account.workspace(
                workspace.session,
                {'operation': 'media_read', ...fields},
                automatic: true,
                beforeSend: () {
                  if (!wanted()) {
                    throw const CliOperationError('gui_request_cancelled');
                  }
                },
              );
        if (reply == null || !wanted()) {
          throw const CliOperationError('gui_request_cancelled');
        }
        return ClientBridge._accepted(reply);
      } on CliOperationError catch (failure) {
        if (wanted() &&
            (failure.code.startsWith('gui_permission_') ||
                failure.code == 'gui_widget_stale' ||
                failure.code == 'gui_widget_unavailable' ||
                failure.code == 'package_resource_mismatch')) {
          await stop();
          if (_generation == generation + 1 && !_disposed) _fail(failure.code);
        }
        rethrow;
      }
    }

    Future<LocalMedia> inspect() async {
      final reply = await read();
      return LocalMedia.fromReply(
        source,
        media.format,
        reply,
        widgetId: id,
        revision: observed.revision,
      );
    }

    unawaited(_mediaSource?.close());
    source = BlockMediaSource(
      size: media.bytes,
      blockSize: transferPageBytes,
      current: current,
      load: (offset, length) async {
        final response = await read({'offset': offset, 'length': length});
        if (!exactFields(response, {
              'sequence',
              'status',
              'widgetId',
              'revision',
              'value',
            }) ||
            response['status'] != 'media_data' ||
            response['widgetId'] != id ||
            response['revision'] != observed.revision) {
          throw const FormatException('gui_response_invalid');
        }
        return decodeTransferPage(response['value']);
      },
    );
    _mediaSource = source;
    return (source: source, info: inspect());
  }
}
