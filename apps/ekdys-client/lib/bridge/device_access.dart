import 'dart:async';
import 'dart:convert';

import '../local_attachment.dart';
import '../platform/device.dart';
import '../platform/foreground_file_picker.dart';
import '../platform/selected_file.dart' show SelectionFailure;

const readTextFileOperation = 'client.file.read';
const notificationOperation = 'client.notification.show';

bool mayCommitDeviceOperation(String capability) =>
    capability == 'client.clipboard.write' ||
    capability == notificationOperation;

const nativeDeviceOperations = {
  'client.clipboard.read',
  'client.clipboard.write',
  'client.camera.capture',
  'client.microphone.record',
  'client.bluetooth.scan',
  'client.nfc.read',
  'client.haptics.pulse',
  'client.location.approximate',
  notificationOperation,
};

const deviceOperations = {...nativeDeviceOperations, readTextFileOperation};

/// One in-flight device operation per workspace. The platform only sees the
/// owning request ID, including when two windows cancel at the same time.
final class DeviceAccess {
  _PendingDevice? _active;
  static const _fileBytes = 1024;

  Future<void>? get draining => _active?.finished.future;
  Future<void>? get selectingFile => _active?.picker == null ? null : draining;
  Future<bool>? cancel({bool foregroundOnly = false}) {
    final active = _active;
    if (active == null || (foregroundOnly && active.passive)) return null;
    return active.cancel();
  }

  Future<bool> available(String capability) async {
    if (_active != null) return false;
    if (capability == readTextFileOperation) return true;
    return nativeDeviceOperations.contains(capability) &&
        await DevicePlatform.available(capability);
  }

  Future<Map<String, dynamic>> perform(
    String request,
    String capability,
    int timeoutMs, {
    bool authorize = false,
    bool passive = false,
    String? text,
    List<String>? notification,
  }) async {
    if (timeoutMs <= 0) return {'status': 'timeout'};
    if (_active != null ||
        !deviceOperations.contains(capability) ||
        (passive && capability != notificationOperation)) {
      return {'status': 'unavailable'};
    }
    final file = capability == readTextFileOperation;
    if (file && authorize) return {'status': 'authorized'};
    final call = _active = _PendingDevice(request, file, passive);
    final timeout = Duration(milliseconds: timeoutMs);
    final mayCommit = !authorize && mayCommitDeviceOperation(capability);
    try {
      if (call.picker case final picker?) {
        final content = await picker.read(
          timeout: timeout,
          maxBytes: _fileBytes,
          formats: textFileFormats,
          consume: _text,
        );
        return content == null || call.cancelled
            ? {'status': 'cancelled'}
            : {'status': 'ok', 'text': content};
      }
      final reply = await Future.any([
        DevicePlatform.request(
          request,
          capability,
          timeoutMs,
          authorize: authorize,
          passive: passive,
          text: text,
          notification: notification,
        ),
        call.interrupted.future,
      ]).timeout(timeout);
      if (call.cancelled) {
        return {'status': mayCommit ? 'unknown' : 'cancelled'};
      }
      if (reply == null || !_validReceipt(capability, reply, authorize)) {
        return {'status': mayCommit ? 'unknown' : 'failed'};
      }
      return reply;
    } on TimeoutException {
      await call.cancel();
      return {'status': mayCommit ? 'unknown' : 'timeout'};
    } on SelectionFailure catch (error) {
      return {'status': error.name};
    } on FormatException {
      return {'status': 'failed'};
    } finally {
      if (call.stopping case final cleanup?) await cleanup;
      _active = null;
      call.finished.complete();
    }
  }

  static String _text(LocalAttachment file) {
    final name = file.name;
    final bytes = file.bytes;
    if (name == null ||
        bytes == null ||
        bytes.isEmpty ||
        bytes.length > _fileBytes ||
        !textFileFormats.contains(attachmentExtension(name))) {
      throw const FormatException('attachment_file_invalid');
    }
    final text = attachmentText(bytes);
    if (text.isEmpty) throw const FormatException('attachment_file_invalid');
    if (attachmentExtension(name) == 'json') jsonDecode(text);
    return text;
  }
}

final class _PendingDevice {
  _PendingDevice(this.request, bool file, this.passive)
    : picker = file ? ForegroundFilePicker() : null;

  final String request;
  final bool passive;
  final ForegroundFilePicker? picker;
  final finished = Completer<void>();
  final interrupted = Completer<Map<String, dynamic>?>();
  bool get cancelled => interrupted.isCompleted;
  Future<bool>? stopping;

  Future<bool> cancel() => stopping ??= _cancel();

  Future<bool> _cancel() async {
    interrupted.complete(null);
    if (picker case final selection?) {
      selection.cancel();
      return true;
    }
    return DevicePlatform.cancel(request);
  }
}

/// Check the phase and wire fields before forwarding to the CLI. The host
/// applies its own capability limits and media validation before delivery.
bool _validReceipt(
  String capability,
  Map<String, dynamic> reply,
  bool authorize,
) {
  switch (reply['status']) {
    case 'denied' || 'cancelled' || 'unavailable' || 'timeout' || 'failed':
      return reply.length == 1;
    case 'authorized':
      return authorize && reply.length == 1;
    case 'unknown':
      return !authorize &&
          mayCommitDeviceOperation(capability) &&
          reply.length == 1;
    case 'ok' when !authorize:
      return switch (capability) {
        'client.clipboard.read' =>
          reply.length == 2 &&
              reply.containsKey('text') &&
              reply['text'] is String?,
        'client.nfc.read' => reply.length == 2 && reply['text'] is String,
        'client.camera.capture' => reply.length == 2 && reply['jpeg'] is String,
        'client.microphone.record' =>
          reply.length == 2 && reply['pcm'] is String,
        'client.bluetooth.scan' => reply.length == 2 && reply['nearby'] is bool,
        'client.location.approximate' =>
          reply.length == 3 &&
              reply['latitudeTenths'] is int &&
              reply['longitudeTenths'] is int,
        'client.clipboard.write' ||
        'client.haptics.pulse' ||
        notificationOperation => reply.length == 1,
        _ => false,
      };
    default:
      return false;
  }
}
