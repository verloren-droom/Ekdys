import 'dart:convert';
import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../local_attachment.dart';
import '../platform/attachment_picker.dart';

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

class DeviceAccess {
  static const _channel = MethodChannel('app.ekdys/device');

  _FileSelection? _selection;

  Future<void>? get selectingFile => _selection?.finished;

  Future<bool> available(String capability) async {
    if (capability == readTextFileOperation) return _selection == null;
    try {
      return await _channel
              .invokeMethod<bool>('available', capability)
              .timeout(const Duration(seconds: 2), onTimeout: () => false) ==
          true;
    } on PlatformException {
      return false;
    } on MissingPluginException {
      return false;
    }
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
    if (capability == readTextFileOperation) {
      if (passive || _selection != null) return {'status': 'unavailable'};
      if (authorize) return {'status': 'authorized'};
      final selection = _FileSelection(request);
      _selection = selection;
      try {
        return await selection.read(Duration(milliseconds: timeoutMs));
      } finally {
        _selection = null;
        selection.close();
      }
    }
    try {
      final result = await _channel
          .invokeMapMethod<String, dynamic>(
            authorize ? 'authorize' : 'perform',
            {
              'request': request,
              'capability': capability,
              'timeoutMs': timeoutMs,
              if (passive) 'passive': true,
              'text': ?text,
              'notification': ?notification,
            },
          )
          .timeout(
            Duration(milliseconds: timeoutMs),
            onTimeout: () async {
              await cancel(request);
              return {
                'status': !authorize && mayCommitDeviceOperation(capability)
                    ? 'unknown'
                    : 'timeout',
              };
            },
          );
      return result ?? {'status': 'failed'};
    } on MissingPluginException {
      return {'status': 'unavailable'};
    } on PlatformException {
      return {
        'status': !authorize && mayCommitDeviceOperation(capability)
            ? 'unknown'
            : 'failed',
      };
    }
  }

  Future<bool> cancel(String request) async {
    final selection = _selection;
    if (selection != null && selection.request == request) {
      selection.cancel();
      return true;
    }
    try {
      await _channel
          .invokeMethod<void>('cancel', request)
          .timeout(const Duration(seconds: 2));
    } on PlatformException {
      return false;
    } on TimeoutException {
      return false;
    } on MissingPluginException {
      // No native request could have started on this platform.
    }
    return true;
  }
}

/// The system picker may temporarily hide the application. Keep only the
/// selected bytes until the owning foreground request can receive them.
final class _FileSelection {
  _FileSelection(this.request);

  static const _maxBytes = 1024;
  final String request;
  final _result = Completer<Map<String, dynamic>>();
  final _finished = Completer<void>();
  Future<void> get finished => _finished.future;
  AppLifecycleListener? _lifecycle;
  LocalAttachment? _file;

  void cancel() => _finish({'status': 'cancelled'});

  void _finish(Map<String, dynamic> result) {
    if (!_result.isCompleted) _result.complete(result);
  }

  void close() {
    _lifecycle?.dispose();
    _file?.clear();
    _finished.complete();
  }

  Future<Map<String, dynamic>> read(Duration remaining) async {
    final timer = Timer(remaining, () => _finish({'status': 'timeout'}));
    try {
      unawaited(_pick());
      return await _result.future;
    } finally {
      timer.cancel();
    }
  }

  Future<void> _pick() async {
    try {
      final files = await selectAttachmentFiles(
        maxBytes: _maxBytes,
        maxCount: 1,
        formats: textFileFormats,
        current: () => !_result.isCompleted,
      );
      if (files.isEmpty) return cancel();
      final file = files.single;
      if (_result.isCompleted) return await file.clear();
      _file = file;
      final state = WidgetsBinding.instance.lifecycleState;
      if (state == null || state == AppLifecycleState.resumed) {
        _deliver(file);
      } else if (state == AppLifecycleState.detached) {
        cancel();
      } else {
        _lifecycle = AppLifecycleListener(
          onResume: () => _deliver(file),
          onDetach: cancel,
        );
      }
    } on MissingPluginException {
      _finish({'status': 'unavailable'});
    } on TimeoutException {
      _finish({'status': 'timeout'});
    } on Exception {
      _finish({'status': 'failed'});
    }
  }

  void _deliver(LocalAttachment file) {
    if (_result.isCompleted) return;
    final name = file.name;
    final bytes = file.bytes;
    if (name == null ||
        bytes == null ||
        bytes.length > _maxBytes ||
        !textFileFormats.contains(attachmentExtension(name))) {
      _finish({'status': 'failed'});
      return;
    }
    try {
      final text = attachmentText(bytes);
      if (attachmentExtension(name) == 'json') jsonDecode(text);
      if (text.isEmpty) throw const FormatException();
      _finish({'status': 'ok', 'text': text});
    } on FormatException {
      _finish({'status': 'failed'});
    }
  }
}
