import 'package:material_ui/material_ui.dart';

import '../../display_text.dart';

class PluginAvatar extends StatelessWidget {
  const PluginAvatar({
    super.key,
    required this.label,
    required this.radius,
    this.image,
    this.group = false,
  });

  final String label;
  final double radius;
  final ImageProvider? image;
  final bool group;

  @override
  Widget build(BuildContext context) {
    final colors = Theme.of(context).colorScheme;
    final fallback = group
        ? Icon(Icons.group_outlined, size: radius)
        : Text(
            titleInitial(label),
            style: TextStyle(
              fontSize: radius * 0.85,
              fontWeight: FontWeight.w600,
            ),
          );
    return ExcludeSemantics(
      child: CircleAvatar(
        radius: radius,
        backgroundColor: colors.secondaryContainer,
        foregroundColor: colors.onSecondaryContainer,
        child: image == null
            ? fallback
            : ClipOval(
                child: Image(
                  image: image!,
                  width: 2 * radius,
                  height: 2 * radius,
                  fit: BoxFit.cover,
                  errorBuilder: (_, _, _) => fallback,
                ),
              ),
      ),
    );
  }
}
