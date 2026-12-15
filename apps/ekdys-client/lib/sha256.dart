import 'package:crypto/crypto.dart';

final _sha256Hex = RegExp(r'^[0-9a-f]{64}$');

bool isSha256Hex(String value) =>
    value.length == 64 && _sha256Hex.hasMatch(value);

final class Sha256Accumulator {
  final _digest = _DigestSink();
  late final _hash = sha256.startChunkedConversion(_digest);

  void add(List<int> bytes) => _hash.add(bytes);

  String finish() {
    _hash.close();
    return _digest.value.toString();
  }
}

class _DigestSink implements Sink<Digest> {
  Digest? value;
  @override
  void add(Digest data) => value = data;
  @override
  void close() {}
}
