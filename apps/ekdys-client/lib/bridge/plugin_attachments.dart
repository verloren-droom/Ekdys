import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import 'package:crypto/crypto.dart';
import 'package:flutter/foundation.dart' show ChangeNotifier;

import '../attachment_content.dart';
import '../bounded_json.dart';
import '../display_text.dart';

export '../attachment_content.dart'
    show AttachmentContent, attachmentPartBytes, attachmentPageParts;

const attachmentPartChars = attachmentPartBytes ~/ 3 * 4;
const smallPluginAttachmentBytes = attachmentPartBytes * 4;
const maxExactInteger = 9007199254740991;

bool validAttachmentLength(Object? bytes) =>
    bytes is int && bytes > 0 && bytes <= maxExactInteger;
const maxPluginAttachmentCount = 4;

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
    if (_cancelled) return;
    _cancelled = true;
    _paused?.complete();
    _paused = null;
    notifyListeners();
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

  Future<bool> ready(bool Function() current) async {
    while (current() && !_cancelled) {
      final paused = _paused;
      if (paused == null) return true;
      await paused.future;
    }
    return false;
  }

  @override
  void dispose() {
    cancel();
    super.dispose();
  }
}

typedef PluginAttachments = ({
  bool pageTransfer,
  String send,
  String read,
  String label,
  int? maxBytes,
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
        if (value.containsKey('pageTransfer')) 'pageTransfer',
      }) ||
      (value.containsKey('pageTransfer') && value['pageTransfer'] is! bool) ||
      value['maxCount'] is! int ||
      (value['maxCount'] as int) < 1 ||
      (value['maxCount'] as int) > maxPluginAttachmentCount ||
      (value['maxBytes'] != null &&
          !validAttachmentLength(value['maxBytes']))) {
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
    pageTransfer: value['pageTransfer'] == true,
    formats: List<String>.unmodifiable(formats),
    send: id(value['send']),
    read: id(value['read']),
    label: displayTitle(boundedText(value['label'], 128)),
    maxBytes: value['maxBytes'] as int?,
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
  static const _capacity = 8 * 1024 * 1024;
  int _used = 0;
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
    if (bytes.isEmpty) {
      throw const FormatException('gui_view_invalid');
    }
    discard(key);
    if (bytes.length > _capacity) return;
    while (_used + bytes.length > _capacity) {
      discard(_attachments.keys.first);
    }
    _attachments[key] = Uint8List.fromList(bytes);
    _used += bytes.length;
  }

  void discard(PluginAttachmentKey key) {
    final removed = _attachments.remove(key);
    if (removed == null) return;
    _used -= removed.length;
    removed.fillRange(0, removed.length, 0);
  }

  void clear() {
    for (final bytes in _attachments.values) {
      bytes.fillRange(0, bytes.length, 0);
    }
    _attachments.clear();
    _used = 0;
  }
}

Uint8List decodePluginAttachmentPart(Object? value) {
  if (value is! String ||
      value.isEmpty ||
      value.length > attachmentPartChars * attachmentPageParts) {
    throw const FormatException('gui_view_invalid');
  }
  final bytes = base64Decode(value);
  if (base64Encode(bytes) != value) {
    bytes.fillRange(0, bytes.length, 0);
    throw const FormatException('gui_view_invalid');
  }
  return bytes;
}
