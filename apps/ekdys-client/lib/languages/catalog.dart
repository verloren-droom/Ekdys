import 'dart:convert';

import 'package:flutter/services.dart';
import 'package:flutter/widgets.dart';

import '../display_text.dart';

final _languageCode = RegExp(r'^[a-z]{2,3}(-[A-Z][a-z]{3})?(-[A-Z]{2})?$');
final _messageKey = RegExp(r'^[a-z][a-zA-Z0-9]{0,63}$');

final class ClientLanguage {
  const ClientLanguage(this.locale, this.name, this.messages);
  final Locale locale;
  final String name;
  final Map<String, String> messages;

  factory ClientLanguage.parse(String source, String code) {
    if (utf8.encode(source).length > 65536) {
      throw const FormatException('language_size');
    }
    final value = jsonDecode(source);
    if (value is! Map<String, dynamic> ||
        value.length != 3 ||
        value['locale'] != code ||
        value['name'] is! String ||
        value['messages'] is! Map<String, dynamic>) {
      throw const FormatException('language_package');
    }
    final messages = value['messages'] as Map<String, dynamic>;
    if (messages.length > 1024) {
      throw const FormatException('language_messages');
    }
    final parsed = <String, String>{};
    for (final entry in messages.entries) {
      if (!_messageKey.hasMatch(entry.key) ||
          entry.value is! String ||
          (entry.value as String).length > 2048) {
        throw const FormatException('language_message');
      }
      parsed[entry.key] = displayTitle(
        entry.value as String,
        maxCharacters: 2048,
      );
    }
    if (!_languageCode.hasMatch(code)) {
      throw const FormatException('language_locale');
    }
    final parts = code.split('-');
    return ClientLanguage(
      Locale.fromSubtags(
        languageCode: parts.first,
        scriptCode: parts.length > 1 && parts[1].length == 4 ? parts[1] : null,
        countryCode: parts.length > 1 && parts.last.length == 2
            ? parts.last
            : null,
      ),
      displayTitle(value['name'] as String, maxCharacters: 60),
      Map.unmodifiable(parsed),
    );
  }
}

late final List<ClientLanguage> clientLanguages;
late final ClientLanguage fallbackLanguage;
Future<void>? _loading;

/// Bundled, reviewed translations only; never received from themes or plugins.
Future<void> loadClientLanguages() => _loading ??= _load();

Future<void> _load() async {
  const path = 'assets/languages';
  final index = jsonDecode(
    await rootBundle.loadString('$path/index.json', cache: false),
  );
  if (index is! Map<String, dynamic> ||
      index.length != 2 ||
      index['fallback'] is! String ||
      index['languages'] is! List ||
      (index['languages'] as List).isEmpty ||
      (index['languages'] as List).length > 64) {
    throw const FormatException('language_index');
  }
  final codes = <String>{};
  for (final code in index['languages'] as List) {
    if (code is! String || !_languageCode.hasMatch(code) || !codes.add(code)) {
      throw const FormatException('language_index');
    }
  }
  final languages = await Future.wait([
    for (final code in codes)
      rootBundle
          .loadString('$path/$code.json', cache: false)
          .then((source) => ClientLanguage.parse(source, code)),
  ]);
  final fallback = languages.firstWhere(
    (language) => language.locale.toLanguageTag() == index['fallback'],
  );
  for (final language in languages) {
    if (language.messages.keys.any(
      (key) => !fallback.messages.containsKey(key),
    )) {
      throw const FormatException('language_unknown_key');
    }
  }
  clientLanguages = List.unmodifiable(languages);
  fallbackLanguage = fallback;
}
