/// Account operations expose only a stable code and validated receipt fields.
final class AccountFailure implements Exception {
  const AccountFailure({required this.code, this.retryAfter, this.completed});

  final String code;
  final Duration? retryAfter;
  final int? completed;
}
