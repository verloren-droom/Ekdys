final class CliOperationError implements Exception {
  const CliOperationError(this.code);
  final String code;
}

final _cliErrorCode = RegExp(r'^[a-z][a-z0-9_]{0,63}$');

String cliErrorCode(Object? value) {
  if (value is! String || !_cliErrorCode.hasMatch(value)) {
    throw const FormatException('gui_error_invalid');
  }
  return value;
}
