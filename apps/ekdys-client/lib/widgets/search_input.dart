import 'package:material_ui/material_ui.dart';

class SearchInput extends StatelessWidget {
  const SearchInput({
    super.key,
    required this.label,
    this.controller,
    this.onChanged,
    this.onSearch,
    this.enabled = true,
  });

  final String label;
  final TextEditingController? controller;
  final ValueChanged<String>? onChanged;
  final VoidCallback? onSearch;
  final bool enabled;

  @override
  Widget build(BuildContext context) => TextField(
    controller: controller,
    enabled: enabled,
    onChanged: onChanged,
    onSubmitted: onSearch == null ? null : (_) => onSearch!(),
    textInputAction: TextInputAction.search,
    autocorrect: false,
    enableSuggestions: false,
    decoration: InputDecoration(
      hintText: label,
      prefixIcon: onSearch == null
          ? const Icon(Icons.search, size: 20)
          : IconButton(
              tooltip: label,
              onPressed: enabled ? onSearch : null,
              icon: const Icon(Icons.search, size: 20),
            ),
    ),
  );
}
