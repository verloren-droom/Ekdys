/// The same canonical tags and lookup order are used by SDK and host.
final _locale = RegExp(
  r'^([a-z]{2,3})(?:-([A-Z][a-z]{3}))?(?:-([A-Z]{2}|[0-9]{3}))?$',
);

bool isLocaleTag(String tag) => _locale.hasMatch(tag);

T? matchLocale<T extends Object>(String tag, Map<String, T> translations) {
  if (translations.isEmpty) return null;
  final match = _locale.firstMatch(tag);
  if (match == null) return null;
  final exact = translations[tag];
  if (exact != null) return exact;
  final language = match[1]!;
  final script = match[2];
  final region = match[3];
  if (script != null && region != null) {
    return translations['$language-$script'] ??
        translations['$language-$region'] ??
        translations[language];
  }
  return translations[language];
}
