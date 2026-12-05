import 'package:flutter/widgets.dart';

/// Artwork for the built-in application components.
class BrandLogo extends StatelessWidget {
  const BrandLogo(this.asset, {super.key, this.size = 24});

  static const client = 'assets/brand/logo.png';
  static const cli = 'assets/brand/cli/logo.png';
  static const server = 'assets/brand/server/logo.png';
  final String asset;
  final double size;

  @override
  Widget build(BuildContext context) =>
      Image.asset(asset, width: size, height: size, excludeFromSemantics: true);
}
