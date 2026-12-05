final _sha256Hex = RegExp(r'^[0-9a-f]{64}$');

bool isSha256Hex(String value) =>
    value.length == 64 && _sha256Hex.hasMatch(value);
