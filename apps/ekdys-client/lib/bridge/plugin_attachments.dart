import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart' show ChangeNotifier;

import '../bounded_json.dart';
import '../display_text.dart';

const attachmentPartChars = 1536;
const attachmentPartBytes = attachmentPartChars ~/ 4 * 3;
const smallPluginAttachmentBytes = attachmentPartBytes * 4;
const maxPluginAttachmentBytes = 512 * 1024;
const maxPluginAttachmentCount = 4;
const pluginAttachmentDeadline = Duration(minutes: 2);

typedef AttachmentSendProgress = ({
  int file,
  int count,
  int acknowledged,
  int total,
  bool publishing,
});

typedef AttachmentTransferProgress = ({
  int bytes,
  int bytesPerSecond,
  bool paused,
  bool publishing,
});

/// Pauses between acknowledged fragments without replaying a mutating request.
final class AttachmentTransferControl extends ChangeNotifier {
  final _elapsed = Stopwatch()..start();
  Completer<void>? _paused;
  bool _cancelled = false;
  int _bytes = 0;
  int _bytesPerSecond = 0;
  Duration _sample = Duration.zero;
  bool _publishing = false;

  AttachmentTransferProgress get progress => (
    bytes: _bytes,
    bytesPerSecond: _bytesPerSecond,
    paused: _paused != null,
    publishing: _publishing,
  );

  void togglePause() {
    if (_cancelled || _publishing) return;
    if (_paused case final paused?) {
      _paused = null;
      _sample = _elapsed.elapsed;
      paused.complete();
    } else {
      _paused = Completer<void>();
    }
    _bytesPerSecond = 0;
    notifyListeners();
  }

  void cancel() {
    _cancelled = true;
    _paused?.complete();
    _paused = null;
  }

  bool get cancelled => _cancelled;

  void report(int bytes, {bool publishing = false}) {
    if (_cancelled) return;
    final now = _elapsed.elapsed;
    final delta = (now - _sample).inMicroseconds;
    if (bytes > _bytes && delta > 0 && _paused == null) {
      _bytesPerSecond = ((bytes - _bytes) * 1000000 / delta).round();
      _sample = now;
    }
    _bytes = bytes;
    _publishing = publishing;
    notifyListeners();
  }

  Future<bool> ready(Stopwatch elapsed, bool Function() current) async {
    while (current() && !_cancelled) {
      final remaining = pluginAttachmentDeadline - elapsed.elapsed;
      if (remaining <= Duration.zero) return false;
      final paused = _paused;
      if (paused == null) return true;
      try {
        await paused.future.timeout(remaining);
      } on TimeoutException {
        return false;
      }
    }
    return false;
  }
}

typedef PluginAttachments = ({
  bool pageUpload,
  String send,
  String read,
  String label,
  int maxBytes,
  int maxCount,
  List<String> formats,
});

PluginAttachments parsePluginAttachments(
  Object? value,
  String Function(Object?) id,
) {
  if (value is! Map<String, dynamic> ||
      !exactFields(value, {
        'send',
        'read',
        'label',
        'maxBytes',
        'maxCount',
        'formats',
        if (value.containsKey('pageUpload')) 'pageUpload',
      }) ||
      (value.containsKey('pageUpload') && value['pageUpload'] is! bool) ||
      value['maxCount'] is! int ||
      (value['maxCount'] as int) < 1 ||
      (value['maxCount'] as int) > maxPluginAttachmentCount ||
      value['maxBytes'] is! int ||
      (value['maxBytes'] as int) < 1 ||
      (value['maxBytes'] as int) > maxPluginAttachmentBytes) {
    throw const FormatException('gui_view_invalid');
  }
  final formats = value['formats'];
  final extension = RegExp(r'^[a-z0-9]{1,8}$');
  if (formats is! List ||
      formats.length > 8 ||
      formats.toSet().length != formats.length ||
      formats.any((entry) => entry is! String || !extension.hasMatch(entry))) {
    throw const FormatException('gui_view_invalid');
  }
  return (
    pageUpload: value['pageUpload'] == true,
    formats: List<String>.unmodifiable(formats),
    send: id(value['send']),
    read: id(value['read']),
    label: displayTitle(boundedText(value['label'], 128)),
    maxBytes: value['maxBytes'] as int,
    maxCount: value['maxCount'] as int,
  );
}

final _attachmentSha256 = RegExp(r'^[a-f0-9]{64}$');
bool isAttachmentSha256(String value) => _attachmentSha256.hasMatch(value);
String checkedAttachmentName(Object? value) {
  final name = boundedText(value, 64);
  if (name.startsWith('.') ||
      name.trim() != name ||
      RegExp(r'[\\/:*?"<>|]').hasMatch(name)) {
    throw const FormatException('gui_items_invalid');
  }
  return displayTitle(name);
}

String pluginAttachmentSha256(Uint8List bytes) =>
    sha256.convert(bytes).toString();

typedef PluginAttachmentKey = ({
  String navigation,
  String conversation,
  String message,
  String digest,
});

/// Short, memory-only cache owned by one account workspace generation.
final class PluginAttachmentCache {
  static const _maxEntries = 16;
  final _attachments = <PluginAttachmentKey, Uint8List>{};

  bool contains(PluginAttachmentKey key) => _attachments.containsKey(key);

  Uint8List? reuse(PluginAttachmentKey key, Uint8List firstPart) {
    final bytes = _attachments[key];
    if (bytes == null) return null;
    if (firstPart.length > bytes.length) {
      discard(key);
      return null;
    }
    for (var index = 0; index < firstPart.length; index++) {
      if (firstPart[index] != bytes[index]) {
        discard(key);
        return null;
      }
    }
    _attachments.remove(key);
    _attachments[key] = bytes;
    return Uint8List.fromList(bytes);
  }

  void store(PluginAttachmentKey key, Uint8List bytes) {
    if (bytes.isEmpty || bytes.length > maxPluginAttachmentBytes) {
      throw const FormatException('gui_view_invalid');
    }
    discard(key);
    if (_attachments.length == _maxEntries) {
      discard(_attachments.keys.first);
    }
    _attachments[key] = Uint8List.fromList(bytes);
  }

  void discard(PluginAttachmentKey key) {
    final removed = _attachments.remove(key);
    if (removed == null) return;
    removed.fillRange(0, removed.length, 0);
  }

  void clear() {
    for (final bytes in _attachments.values) {
      bytes.fillRange(0, bytes.length, 0);
    }
    _attachments.clear();
  }
}

Uint8List decodePluginAttachmentPart(Object? value) {
  if (value is! String || value.isEmpty || value.length > attachmentPartChars) {
    throw const FormatException('gui_view_invalid');
  }
  final bytes = base64Decode(value);
  if (base64Encode(bytes) != value) {
    bytes.fillRange(0, bytes.length, 0);
    throw const FormatException('gui_view_invalid');
  }
  return bytes;
}
