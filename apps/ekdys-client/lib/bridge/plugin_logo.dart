import 'dart:async';

import 'package:flutter/foundation.dart';

/// Each owner keeps stable handles only for its current verified packages.
final class PluginLogos<K extends Object> {
  final _entries = <K, _PluginLogo>{};

  ValueListenable<Uint8List?> source(
    K key,
    Future<Uint8List?> Function(bool Function() wanted) read,
  ) => _entries.putIfAbsent(key, () => _PluginLogo(read));

  void retainWhere(bool Function(K key) keep) {
    for (final key in _entries.keys.where((key) => !keep(key)).toList()) {
      _entries.remove(key)?.retire();
    }
  }

  void clear() => retainWhere((_) => false);
}

/// A shared read, started only if the image is still mounted after the frame.
/// The owner retires it when the verified package or session changes.
final class _PluginLogo extends ChangeNotifier
    implements ValueListenable<Uint8List?> {
  _PluginLogo(this._read);

  Uint8List? _value;
  @override
  Uint8List? get value => _value;

  final Future<Uint8List?> Function(bool Function() wanted) _read;
  bool _retired = false;
  bool _loading = false;

  bool get _wanted => !_retired && hasListeners;

  @override
  void addListener(VoidCallback listener) {
    final first = !hasListeners;
    super.addListener(listener);
    if (first && !_loading && !_retired) {
      _loading = true;
      unawaited(Future<void>.delayed(Duration.zero, _load));
    }
  }

  Future<void> _load() async {
    try {
      if (!_wanted) return;
      final bytes = await _read(() => _wanted);
      if (_wanted && bytes != null) {
        _value = bytes;
        notifyListeners();
      }
    } on Exception {
      // A missing or invalid optional image uses the localized initial.
    } on StateError {
      // A closing CLI can cancel this frame while a view is being removed.
    } finally {
      _loading = false;
    }
  }

  @override
  void removeListener(VoidCallback listener) {
    super.removeListener(listener);
    if (!hasListeners) _value = null;
  }

  void retire() {
    _retired = true;
    if (_value != null) {
      _value = null;
      notifyListeners();
    }
  }
}

/// The host displays only a bounded static PNG from a verified package.
Uint8List? decodePluginLogo(Object? encoded) {
  if (encoded == null) return null;
  if (encoded is! String ||
      encoded.length > 3584 ||
      encoded.length.isOdd ||
      !RegExp(r'^[0-9a-f]+$').hasMatch(encoded)) {
    throw const FormatException('plugin_logo_invalid');
  }
  final bytes = Uint8List.fromList([
    for (var i = 0; i < encoded.length; i += 2)
      int.parse(encoded.substring(i, i + 2), radix: 16),
  ]);
  if (bytes.length < 45) return null;
  final data = ByteData.sublistView(bytes);
  if (data.getUint32(0) != 0x89504e47 ||
      data.getUint32(4) != 0x0d0a1a0a ||
      data.getUint32(8) != 13 ||
      data.getUint32(12) != 0x49484452) {
    return null;
  }
  final width = data.getUint32(16), height = data.getUint32(20);
  if (width < 1 || height < 1 || width > 128 || height > 128) return null;
  for (var i = 8; i + 12 <= bytes.length;) {
    final size = data.getUint32(i);
    final type = data.getUint32(i + 4);
    if (size > bytes.length - i - 12 || (i != 8 && type == 0x49484452)) {
      return null;
    }
    // Allow only the static PNG chunks needed to display the preview. Exclude
    // animation, embedded profiles and compressed ancillary metadata.
    if (!const {
      0x49484452,
      0x504c5445,
      0x74524e53,
      0x49444154,
      0x49454e44,
    }.contains(type)) {
      return null;
    }
    i += size + 12;
    if (type == 0x49454e44) {
      return size == 0 && i == bytes.length ? bytes : null;
    }
  }
  return null;
}
