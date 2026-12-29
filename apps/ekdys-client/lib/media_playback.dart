/// Position and duration use milliseconds on every host.
typedef PlaybackState = ({int duration, int position, bool playing});

enum PlaybackCommand { state, play, pause, seek }

final class PlaybackFailure implements Exception {
  const PlaybackFailure({this.code, this.diagnostic});

  /// Native numeric code for host checks. Diagnostics use only local codes.
  final int? code;
  final String? diagnostic;
}

/// Borrowed from a visible media surface. A null state means preparation is
/// still in progress. Released or failed players reject further requests.
abstract interface class MediaPlayback {
  Future<PlaybackState?> request(PlaybackCommand command, [int? position]);
}
