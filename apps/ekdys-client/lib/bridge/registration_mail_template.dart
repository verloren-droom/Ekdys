import 'dart:convert';

import '../display_text.dart';
import 'server_limits.dart';

const registrationMailCode = '{{code}}';
const maxMailSubjectBytes = 96;
const maxMailBodyBytes = 512;

typedef RegistrationMailTemplate = ({String subject, String body});
typedef RegistrationMailTemplateState = ({
  int revision,
  RegistrationMailTemplate active,
  RegistrationMailTemplate defaults,
  bool custom,
});

bool _hasMarker(String value) => value.contains('{{') || value.contains('}}');

bool validMailSubject(String value) {
  if (utf8.encode(value).length > maxMailSubjectBytes || _hasMarker(value)) {
    return false;
  }
  try {
    displayTitle(value);
    return true;
  } on FormatException {
    return false;
  }
}

bool validMailBody(String value) {
  if (utf8.encode(value).length > maxMailBodyBytes) return false;
  final parts = value.split(registrationMailCode);
  return parts.length == 2 &&
      !parts.any(_hasMarker) &&
      !value.runes.any(
        (code) =>
            (code < 32 && code != 10) ||
            (code >= 127 && code <= 159) ||
            (code >= 0x2028 && code <= 0x202e) ||
            (code >= 0x2066 && code <= 0x2069) ||
            (code >= 0xd800 && code <= 0xdfff),
      );
}

RegistrationMailTemplateState parseRegistrationMailTemplate(
  Map<String, Object?> receipt,
) {
  Never invalid() =>
      throw const FormatException('registration_receipt_invalid');
  RegistrationMailTemplate parse(Object? item) {
    if (item case {'subject': final String subject, 'body': final String body}
        when item.length == 2 &&
            validMailSubject(subject) &&
            validMailBody(body)) {
      return (subject: subject, body: body);
    }
    invalid();
  }

  if (receipt
      case {
        'state': 'mail-template',
        'revision': final int revision,
        'template': final Object template,
        'default': final Object defaultTemplate,
        'custom': final bool custom,
      }
      when receipt.length == 5 &&
          revision >= 0 &&
          revision <= maxServerUint32) {
    final active = parse(template);
    final defaults = parse(defaultTemplate);
    if ((!custom && active != defaults) || (revision == 0 && custom)) invalid();
    return (
      revision: revision,
      active: active,
      defaults: defaults,
      custom: custom,
    );
  }
  invalid();
}
