/// Reuse saved positions when a control is temporarily absent from the view.
List<T> orderedItems<T>(
  List<T> items,
  List<String> saved,
  String Function(T) itemId,
) {
  if (saved.isEmpty) return items;
  final remaining = {for (final item in items) itemId(item): item};
  return [for (final id in saved) ?remaining.remove(id), ...remaining.values];
}

List<String>? moveItem(
  List<String> saved,
  List<String> current,
  String source,
  String target, {
  bool? after,
}) {
  if (source == target ||
      !current.contains(source) ||
      !current.contains(target)) {
    return null;
  }
  final order = {...saved, ...current}.toList();
  final position = order.indexOf(target);
  order.remove(source);
  order.insert(
    after == null ? position : order.indexOf(target) + (after ? 1 : 0),
    source,
  );
  return order;
}
