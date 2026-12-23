import 'dart:async';
import 'dart:convert';
import 'dart:io';
import 'dart:typed_data';

import '../bounded_json.dart';
import '../platform/cli_process_start.dart';
import 'frames.dart';

const httpsRequestOperation = 'client.https.request';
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

  Future<Process> launch(String executable) =>
      startCliProcess(executable, const ['request']);

  HttpsRequestCall begin() {
    _active?.cancel();
    return _active = HttpsRequestCall._(this);
  }

  void cancel() => _active?.cancel();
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

class HttpsRequestCall {
  HttpsRequestCall._(this.owner);
  final HttpsRequestSession owner;
  final _cancelled = Completer<void>();
  Future<void>? _opening;
  Future<void>? _stderrClosed;
  Process? _process;
  FrameReader? _reader;
  String? _mode;
  HttpsTarget? _profile;
  _CredentialBinding? _binding;
  Uint8List? _candidate;
  bool _committed = false;
  bool _excerpts = false;
  LocalExcerpt? _excerpt;

  bool get current => !_cancelled.isCompleted;
  bool get mayHaveSent => _committed;

  void cancel() {
    if (!current) return;
    _cancelled.complete();
    _candidate?.fillRange(0, _candidate!.length, 0);
    _candidate = null;
    _process?.kill(ProcessSignal.sigkill);
  }

  Future<void> _open(String executable) async {
    final child = await launchCliCommand(owner.launch(executable));
    if (!current) {
      await discardCliCommand(child);
      return;
    }
    _process = child;
    child.stdin.done.ignore();
    _stderrClosed = child.stderr.drain<void>().catchError((Object _) {
      cancel();
    });
    _reader = FrameReader(child.stdout);
  }

  Future<void> close() async {
    cancel();
    try {
      try {
        await _opening;
      } on ProcessException {
        // prepare reports launch errors.
      } on TimeoutException {
        // The launch still owns any late process.
      }
      final child = _process;
      if (child != null) {
        await (
          child.stdin.close().catchError((Object _) {}),
          _reader!.close(),
          _stderrClosed!,
          child.exitCode,
        ).wait.timeout(const Duration(seconds: 2));
      }
    } finally {
      if (identical(owner._active, this)) owner._active = null;
    }
  }

  Future<Map<String, dynamic>> prepare(
    String? executable,
    String package,
    String argument,
    String? value,
    Duration remaining,
    HttpsCredentialPrompt? prompt, [
    LocalExcerpt? excerpt,
  ]) async {
    if (!RegExp(r'^[a-f0-9]{64}$').hasMatch(package) ||
        executable == null ||
        !File(executable).isAbsolute) {
      return {'status': 'unavailable'};
    }
    if (excerpt != null &&
        (!excerpt.valid ||
            !identical(owner.excerptRecipient, excerpt.recipient))) {
      return {'status': 'cancelled'};
    }
    _excerpt = excerpt;
    // The executable is the one used by the current authenticated CLI connection.
    if (await FileSystemEntity.type(executable, followLinks: false) !=
            FileSystemEntityType.file ||
        !current) {
      return {'status': 'unavailable'};
    }
    _opening = _open(executable);
    await _opening;
    if (!current) return {'status': 'cancelled'};
    final process = _process!;
    final reader = _reader!;
    process.stdin.add(
      encodeFrame({
        'argument': argument,
        'value': ?value,
        if (excerpt != null) 'excerpt': true,
        'timeoutMs': remaining.inMilliseconds,
      }, maxBytes: 8192),
    );
    await process.stdin.flush();
    final preview = await reader.read();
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
    if (!current) return {'status': 'cancelled'};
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
    if (!current) return {'status': 'cancelled'};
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
      remaining,
      _cancelled.future,
      '${uri.origin}$requestPath',
    );
    if (candidate == null) return {'status': 'cancelled'};
    if (!current ||
        candidate.isEmpty ||
        candidate.length > 1024 ||
        candidate.any((b) => b < 33 || b > 126)) {
      candidate.fillRange(0, candidate.length, 0);
      return {'status': 'cancelled'};
    }
    _candidate = candidate;
    return {'status': 'authorized'};
  }

  Future<Map<String, dynamic>> perform() async {
    if (!current) return {'status': 'cancelled'};
    if (_mode == 'select') {
      return await _process!.exitCode == 0
          ? {'status': 'ok'}
          : {'status': 'failed'};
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
        bytes == null ||
        _reader == null) {
      return {'status': 'failed', 'code': 'https_credential_needed'};
    }
    final input = ByteData(4)..setUint32(0, bytes.length);
    final process = _process!;
    _committed = _mode == 'send';
    process.stdin.add(input.buffer.asUint8List());
    process.stdin.add(bytes);
    if (_excerpt case final excerpt?) {
      final content = utf8.encode(excerpt.text);
      final meta = ByteData(8)
        ..setUint32(0, excerpt.firstLine)
        ..setUint32(4, content.length);
      process.stdin.add(meta.buffer.asUint8List());
      process.stdin.add(content);
    }
    await process.stdin.close();
    final result = await _reader!.read();
    if (await process.exitCode != 0) {
      return {'status': _committed ? 'unknown' : 'failed'};
    }
    if ((_mode == 'configure' || _mode == 'read') && result['status'] == 'ok') {
      final text = result['text'];
      if (!current ||
          !exactFields(result, {'status', 'text'}) ||
          text is! String ||
          utf8.encode(text).length > 4096 ||
          _containsKey(text, bytes)) {
        return {'status': 'failed', 'code': 'https_confirmation_invalid'};
      }
    }
    return result;
  }

  /// Finalize local state only after the CLI has accepted the current action.
  void accept() {
    if (!current) return;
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
