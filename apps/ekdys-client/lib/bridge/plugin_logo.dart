import 'dart:typed_data';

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
