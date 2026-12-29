import 'bounded_json.dart';
import 'media_source.dart';

enum LocalMediaFormat { audio, video }

/// Display metadata. The owner retains the source and may revoke it at any time.
final class LocalMedia {
  const LocalMedia(this.content, {required this.hasAudio, this.aspectRatio});

  final MediaSource content;
  final bool hasAudio;
  final double? aspectRatio;

  factory LocalMedia.fromReply(
    MediaSource content,
    LocalMediaFormat format,
    Map<String, dynamic> reply, {
    int? widgetId,
    int? revision,
  }) {
    final video = format == LocalMediaFormat.video;
    final audio = reply['audio'];
    if (!exactFields(reply, {
          'sequence',
          'status',
          'audio',
          if (widgetId != null) ...{'widgetId', 'revision'},
          if (video) ...{'width', 'height'},
        }) ||
        reply['status'] != 'media_info' ||
        reply['widgetId'] != widgetId ||
        reply['revision'] != revision ||
        audio is! bool ||
        (!video && !audio)) {
      throw const FormatException('gui_response_invalid');
    }
    if (!video) return LocalMedia(content, hasAudio: true);
    final width = reply['width'];
    final height = reply['height'];
    if (width is! int ||
        width <= 0 ||
        width > 0xffff ||
        height is! int ||
        height <= 0 ||
        height > 0xffff) {
      throw const FormatException('gui_response_invalid');
    }
    return LocalMedia(content, hasAudio: audio, aspectRatio: width / height);
  }
}

LocalMediaFormat? localMediaFormat(String name) =>
    switch (name.split('.').last.toLowerCase()) {
      'm4a' => LocalMediaFormat.audio,
      'mp4' => LocalMediaFormat.video,
      _ => null,
    };

typedef MediaOpening = ({BlockMediaSource source, Future<LocalMedia> info});
