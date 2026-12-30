import 'dart:async';
import 'dart:convert';
import 'dart:typed_data';

import '../bounded_json.dart';
import '../platform/request_transport.dart';

const httpsRequestOperation = 'client.https.request';

const maxHttpsCredentialBytes = 1024;

bool validHttpsCredential(List<int> value) =>
    value.isNotEmpty &&
    value.length <= maxHttpsCredentialBytes &&
    value.every((b) => b >= 33 && b <= 126);

typedef HttpsTarget = ({
  String package,
  String scope,
  String recipient,
  String label,
});
typedef HttpsCredentialPrompt = Future<Uint8List?> Function(
  HttpsTarget profile,
  Duration remaining,
  Future<void> cancelled,
  String requestRecipient,
);
typedef _CredentialBinding = ({
  String package,
  String scope,
  String origin,
  String path,
  String authentication,
});
final _authentication = RegExp(r'^(?:bearer|x-[a-z0-9][a-z0-9-]{0,61})$');
final _requestPath = RegExp(
  r'^/[a-zA-Z0-9._~:/-]*(?:\{object\}[a-zA-Z0-9._~:/-]*)?$',
);
final _targetLabel = RegExp(r'^[A-Za-z0-9][A-Za-z0-9._-]{0,95}$');
final _requestError = RegExp(r'^[a-z_]{1,64}$');

bool _containsKey(String text, Uint8List key) {
  for (var offset = 0; offset <= text.length - key.length; offset++) {
    var match = 0;
    while (match < key.length &&
        text.codeUnitAt(offset + match) == key[match]) {
      match++;
    }
    if (match == key.length) return true;
  }
  return false;
}

class ExcerptDestination {
  ExcerptDestination(this.profile);
  final HttpsTarget profile;
}

/// A user-selected range bound to the exact recipient approved in this workspace.
class LocalExcerpt {
  const LocalExcerpt(this.recipient, this.name, this.firstLine, this.text);
  final ExcerptDestination recipient;
  final String name, text;
  final int firstLine;
  static const maxBytes = 8192, maxLines = 100;
  int get lastLine => firstLine + '\n'.allMatches(text).length;
  bool get valid =>
      firstLine >= 1 &&
      lastLine <= 1048577 &&
      lastLine - firstLine < maxLines &&
      text.trim().isNotEmpty &&
      utf8.encode(text).length <= maxBytes &&
      !RegExp(r'[\x00-\x08\x0b-\x1f\x7f-\x9f]').hasMatch(text);
}

/// A workspace owns its credential and at most one call to the installed CLI.
/// The script does not receive executable paths or credentials.
class HttpsRequestSession {
  _CredentialBinding? _binding;
  String? _readRecipient;
  HttpsTarget? _selected;
  Uint8List? _key;
  ExcerptDestination? _excerptRecipient;
  ExcerptDestination? get excerptRecipient => _excerptRecipient;
  HttpsRequestCall? _active;
  bool get active => _active != null;

  HttpsRequestCall begin(Duration Function() remaining) {
    _active?.cancel();
    return _active = HttpsRequestCall._(this, remaining);
  }

  void cancel() => _active?.cancel();
  Future<void>? closeActive() => _active?.close();

  void clear() {
    cancel();
    _key?.fillRange(0, _key!.length, 0);
    _key = null;
    _excerptRecipient = null;
    _binding = null;
    _readRecipient = null;
    _selected = null;
  }
}

enum _Phase { initial, preparing, authorized, performing, confirmed, finished }

final class HttpsRequestCall {
  HttpsRequestCall._(this.owner, this._remaining);
  final HttpsRequestSession owner;
  final Duration Function() _remaining;
  final _cancelled = Completer<void>();
  Future<RequestTransport?>? _opening;
  RequestTransport? _transport;
  Future<void>? _closing;
  _Phase _phase = _Phase.initial;
  String? _mode;
  HttpsTarget? _profile;
  _CredentialBinding? _binding;
  Uint8List? _candidate;
  bool _committed = false;
  bool _excerpts = false;
  LocalExcerpt? _excerpt;

  // Leave time for the host's authorization and final receipt on the same clock.
  static const _prepareReserve = Duration(milliseconds: 350);
  static const _resultReserve = Duration(milliseconds: 200);
  Duration get _prepareTime => _remaining() - _prepareReserve;
  bool get current => !_cancelled.isCompleted;
  Map<String, dynamic> get interrupted => {
    'status': _committed ? 'unknown' : 'cancelled',
  };

  void cancel() {
    if (!current) return;
    _cancelled.complete();
    _candidate?.fillRange(0, _candidate!.length, 0);
    _candidate = null;
    _excerpt = null;
    _transport?.cancel();
  }

  Future<void> close() => _closing ??= _close();

  Future<void> _close() async {
    cancel();
    try {
      final RequestTransport? transport;
      try {
        transport = await _opening;
      } on Exception {
        // The launcher owns failed and late starts. prepare reports the error.
        return;
      }
      await transport?.close();
    } finally {
      if (identical(owner._active, this)) owner._active = null;
    }
  }

  Map<String, dynamic> _timeout() {
    cancel();
    return {'status': _committed ? 'unknown' : 'timeout'};
  }

  Future<Map<String, dynamic>> _run(
    Duration budget,
    Future<Map<String, dynamic>> Function() work,
  ) async {
    if (!current) return interrupted;
    // Check before invoking work. Future.timeout alone starts a synchronous write.
    if (budget.inMilliseconds <= 0) return _timeout();
    try {
      final result = await Future.any([
        work(),
        _cancelled.future.then((_) => interrupted),
      ]).timeout(budget);
      return current ? result : interrupted;
    } on TimeoutException {
      return _timeout();
    } on Exception {
      if (!current) return interrupted;
      if (_phase == _Phase.preparing) {
        return {'status': 'failed', 'code': 'https_prepare_failed'};
      }
      return {'status': _committed ? 'unknown' : 'failed'};
    }
  }

  Future<Map<String, dynamic>> prepare(
    RequestLauncher? launch,
    String package,
    String argument,
    String? value,
    HttpsCredentialPrompt? prompt, [
    LocalExcerpt? excerpt,
  ]) async {
    if (_phase != _Phase.initial) throw StateError('https_request_started');
    _phase = _Phase.preparing;
    final result = await _run(
      _prepareTime,
      () => _prepare(launch, package, argument, value, prompt, excerpt),
    );
    if (result['status'] == 'authorized') _phase = _Phase.authorized;
    return result;
  }

  Future<Map<String, dynamic>> _prepare(
    RequestLauncher? launch,
    String package,
    String argument,
    String? value,
    HttpsCredentialPrompt? prompt,
    LocalExcerpt? excerpt,
  ) async {
    if (launch == null || !RegExp(r'^[a-f0-9]{64}$').hasMatch(package)) {
      return {'status': 'unavailable'};
    }
    if (excerpt != null &&
        (!excerpt.valid ||
            !identical(owner.excerptRecipient, excerpt.recipient))) {
      return {'status': 'cancelled'};
    }
    _excerpt = excerpt;
    _opening = launch(() => current && _prepareTime.inMilliseconds > 0, cancel);
    final transport = _transport = await _opening;
    if (!current) return interrupted;
    if (_prepareTime.inMilliseconds <= 0) throw TimeoutException('prepare');
    if (transport == null) return {'status': 'unavailable'};
    final preview = await transport.preview({
      'argument': argument,
      'value': ?value,
      if (excerpt != null) 'excerpt': true,
      'timeoutMs': _remaining().inMilliseconds,
    });
    if (!current) return interrupted;
    if (_prepareTime.inMilliseconds <= 0) throw TimeoutException('prepare');
    final mode = _mode = preview['mode'] as String?;
    _excerpts = preview['excerpts'] == true;
    if (!((mode == 'configure' || mode == 'read' || mode == 'select') &&
                value == null ||
            mode == 'send' && value != null && value.trim().isNotEmpty) ||
        !exactFields(preview, {
          'mode',
          'scope',
          'recipient',
          'label',
          'binding',
          'authentication',
          if (mode == 'configure') 'credentialCheck',
          if (_excerpts) 'excerpts',
        }) ||
        (mode == 'read' && _excerpts) ||
        (mode == 'configure' && preview['credentialCheck'] != true)) {
      throw const FormatException('https_preview_invalid');
    }
    final scope = boundedText(preview['scope'], 96);
    final recipient = boundedText(preview['recipient'], 512);
    final uri = Uri.tryParse(recipient);
    final label = boundedText(preview['label'], 128);
    final requestPath = boundedText(preview['binding'], 512);
    final authentication = boundedText(preview['authentication'], 64);
    if (scope.isEmpty ||
        label.isEmpty ||
        uri == null ||
        !uri.isScheme('https') ||
        uri.host.isEmpty ||
        uri.userInfo.isNotEmpty ||
        uri.hasQuery ||
        uri.hasFragment ||
        recipient != '${uri.origin}${uri.path}' ||
        !_authentication.hasMatch(authentication) ||
        !_requestPath.hasMatch(requestPath) ||
        requestPath.contains('//') ||
        requestPath.split('/').any((part) => part == '.' || part == '..')) {
      throw const FormatException('https_preview_invalid');
    }
    final profile = _profile = (
      package: package,
      scope: scope,
      recipient: recipient,
      label: label,
    );
    final binding = _binding = (
      package: package,
      scope: scope,
      origin: uri.origin,
      path: requestPath,
      authentication: authentication,
    );
    if (excerpt != null &&
        (mode != 'send' ||
            !_excerpts ||
            excerpt.recipient.profile != profile)) {
      return {'status': 'cancelled'};
    }
    if (mode != 'configure') {
      final matchesTarget = mode == 'read'
          ? owner._readRecipient == recipient
          : _targetLabel.hasMatch(label) &&
                uri.path == requestPath.replaceFirst('{object}', label) &&
                (mode == 'select' || owner._selected == profile);
      return owner._binding == binding && owner._key != null && matchesTarget
          ? {'status': 'authorized'}
          : {'status': 'failed', 'code': 'https_credential_needed'};
    }
    final candidate = await prompt?.call(
      profile,
      _prepareTime,
      _cancelled.future,
      '${uri.origin}$requestPath',
    );
    if (candidate == null) return {'status': 'cancelled'};
    if (!current || _prepareTime.inMilliseconds <= 0) {
      candidate.fillRange(0, candidate.length, 0);
      if (current) throw TimeoutException('prepare');
      return interrupted;
    }
    if (!validHttpsCredential(candidate)) {
      candidate.fillRange(0, candidate.length, 0);
      return {'status': 'cancelled'};
    }
    _candidate = candidate;
    return {'status': 'authorized'};
  }

  Future<Map<String, dynamic>> perform(Duration authorized) async {
    if (!current) return interrupted;
    if (_phase != _Phase.authorized) throw StateError('https_not_authorized');
    _phase = _Phase.performing;
    final remaining = _remaining();
    final budget = authorized < remaining ? authorized : remaining;
    final result = await _run(budget - _resultReserve, _perform);
    if (result['status'] == 'ok') _phase = _Phase.confirmed;
    return result;
  }

  Future<Map<String, dynamic>> _perform() async {
    final transport = _transport!;
    if (_mode == 'select') {
      await transport.waitForSuccess();
      return {'status': 'ok'};
    }
    final bound = owner._binding == _binding;
    final bytes = switch (_mode) {
      'configure' => _candidate,
      'read' when bound && owner._readRecipient == _profile?.recipient =>
        owner._key,
      'send' when bound && owner._selected == _profile => owner._key,
      _ => null,
    };
    if ((_excerpt != null &&
            !identical(owner.excerptRecipient, _excerpt!.recipient)) ||
        bytes == null) {
      return {'status': 'failed', 'code': 'https_credential_needed'};
    }
    final input = ByteData(4)..setUint32(0, bytes.length);
    final blocks = [input.buffer.asUint8List(), bytes];
    Uint8List? content;
    if (_excerpt case final excerpt?) {
      content = utf8.encode(excerpt.text);
      final meta = ByteData(8)
        ..setUint32(0, excerpt.firstLine)
        ..setUint32(4, content.length);
      blocks.addAll([meta.buffer.asUint8List(), content]);
    }
    final Map<String, dynamic> result;
    try {
      _committed = _mode == 'send';
      result = await transport.submit(blocks);
    } finally {
      content?.fillRange(0, content.length, 0);
    }
    if (!current) return interrupted;
    return switch (result) {
      {'status': 'ok', 'text': final String text}
          when result.length == 2 &&
              text.trim().isNotEmpty &&
              utf8.encode(text).length <= 4096 &&
              !_containsKey(text, bytes) =>
        result,
      {'status': 'failed', 'code': final String code}
          when result.length == 2 &&
              _requestError.hasMatch(code) &&
              !_containsKey(code, bytes) =>
        result,
      _ when _committed => interrupted,
      _ => {'status': 'failed', 'code': 'https_confirmation_invalid'},
    };
  }

  /// Finalize local state only after the CLI has accepted the current action.
  void accept() {
    if (!current || _phase != _Phase.confirmed) return;
    _phase = _Phase.finished;
    if (_mode == 'configure' && _candidate != null) {
      owner._key?.fillRange(0, owner._key!.length, 0);
      owner._key = _candidate;
      _candidate = null;
      owner._binding = _binding;
      owner._readRecipient = _profile!.recipient;
      owner._selected = null;
      owner._excerptRecipient = null;
    } else if (_mode == 'select' && owner._binding == _binding) {
      if (owner._selected != _profile) owner._excerptRecipient = null;
      owner._selected = _profile;
      owner._excerptRecipient = _excerpts
          ? owner._excerptRecipient ?? ExcerptDestination(_profile!)
          : null;
    }
  }
}
