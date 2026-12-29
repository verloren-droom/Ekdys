import '../bounded_json.dart';
import '../sha256.dart';
import 'https_request.dart';

/// Public fields of a single host-authorized action. Only the first frame may
/// carry user input or a quoted message.
final class DeviceRequest {
  DeviceRequest._(
    this.id,
    this._action,
    this._limit,
    this._elapsed,
    this.package,
  );

  final String id;
  final Map<String, dynamic> _action;
  final Duration _limit;
  final Stopwatch _elapsed;
  final String? package;

  static final _requestId = RegExp(r'^[a-f0-9]{32}$');
  static const _invalid = FormatException('device_request_invalid');

  factory DeviceRequest.read(
    Map<String, dynamic> action,
    Map<String, dynamic> response,
    String capability,
    String? text,
    Stopwatch elapsed,
  ) {
    final request = response['request'];
    final limit = response['timeoutMs'];
    final https = capability == httpsRequestOperation;
    final package = response['package'];
    if (https &&
        (text == null || package is! String || !isSha256Hex(package))) {
      throw _invalid;
    }
    if (request is! String ||
        !_requestId.hasMatch(request) ||
        limit is! int ||
        limit < 0 ||
        limit > 45000 ||
        response['text'] != text ||
        response['widgetId'] != action['widgetId'] ||
        response['revision'] != action['revision'] ||
        response['capability'] != capability ||
        !exactFields(response, {
          'sequence',
          'status',
          'widgetId',
          'revision',
          'request',
          'capability',
          'timeoutMs',
          if (text != null) 'text',
          if (https) 'package',
        })) {
      throw _invalid;
    }
    return DeviceRequest._(
      request,
      {
        'widgetId': action['widgetId'],
        'revision': action['revision'],
        'action': action['action'],
        if (action['background'] == true) 'background': true,
      },
      Duration(milliseconds: limit),
      elapsed,
      package as String?,
    );
  }

  Duration remaining() => _limit - _elapsed.elapsed;

  Map<String, dynamic> reply(Map<String, dynamic> result) => {
    ..._action,
    'device': {'request': id, 'result': result},
  };

  /// The execution grant can shorten the operation, never renew its deadline.
  Duration executionTime(Map<String, dynamic> ready, Duration exchange) {
    final time = ready['timeoutMs'];
    if (ready['request'] != id ||
        ready['widgetId'] != _action['widgetId'] ||
        ready['revision'] != _action['revision'] ||
        time is! int ||
        time < 0 ||
        time > _limit.inMilliseconds ||
        !exactFields(ready, {
          'sequence',
          'status',
          'widgetId',
          'revision',
          'request',
          'timeoutMs',
        })) {
      throw _invalid;
    }
    final grant = Duration(milliseconds: time) - exchange;
    final left = remaining();
    return grant < left ? grant : left;
  }
}
