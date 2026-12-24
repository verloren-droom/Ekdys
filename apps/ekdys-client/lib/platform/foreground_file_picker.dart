import 'dart:async';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../local_attachment.dart';
import 'attachment_picker.dart';

enum FilePickerFailure implements Exception { unavailable, failed }

/// Own the selection until the requesting view can consume it in the foreground.
/// The callback borrows the file only for the duration of a synchronous read.
final class ForegroundFilePicker {
  final _ready = Completer<void>();
  LocalAttachment? _file;
  bool _cancelled = false;

  void cancel() {
    _cancelled = true;
    if (!_ready.isCompleted) _ready.complete();
  }

  void _resume() {
    if (_file != null && !_ready.isCompleted) _ready.complete();
  }

  Future<T?> read<T>({
    required Duration timeout,
    required int maxBytes,
    required List<String> formats,
    required T Function(LocalAttachment) consume,
  }) async {
    final lifecycle = AppLifecycleListener(onResume: _resume, onDetach: cancel);
    try {
      unawaited(_pick(formats, maxBytes));
      await _ready.future.timeout(timeout);
      final state = WidgetsBinding.instance.lifecycleState;
      if (_cancelled || (state != null && state != AppLifecycleState.resumed)) {
        return null;
      }
      return consume(_file!);
    } finally {
      cancel();
      lifecycle.dispose();
      await _file?.clear();
      _file = null;
    }
  }

  Future<void> _pick(List<String> formats, int maxBytes) async {
    try {
      final files = await selectAttachmentFiles(
        maxBytes: maxBytes,
        maxCount: 1,
        formats: formats,
        current: () => !_ready.isCompleted,
      );
      if (files.isEmpty) return cancel();
      final file = files.single;
      if (_ready.isCompleted) return await file.clear();
      _file = file;
      switch (WidgetsBinding.instance.lifecycleState) {
        case null || AppLifecycleState.resumed:
          _resume();
        case AppLifecycleState.detached:
          cancel();
        default:
          // The system picker may still own the foreground.
          break;
      }
    } on Exception catch (error) {
      if (_ready.isCompleted) return;
      _ready.completeError(switch (error) {
        MissingPluginException() => FilePickerFailure.unavailable,
        TimeoutException() => error,
        _ => FilePickerFailure.failed,
      });
    }
  }
}
