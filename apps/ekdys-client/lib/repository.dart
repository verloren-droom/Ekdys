const clientRepository = 'verloren-droom/Ekdys';

/// The CLI validates package metadata. The client only needs a safe, visible
/// HTTPS homepage, without the release selector used for update checks.
final class RepositoryHomepage {
  const RepositoryHomepage._(this.uri);

  final Uri uri;

  static final client = RepositoryHomepage._(
    Uri.https('github.com', '/$clientRepository'),
  );

  static final _hostLabel = RegExp(r'^[a-z0-9](?:[a-z0-9-]*[a-z0-9])?$');
  static final _segment = RegExp(r'^[A-Za-z0-9_-][A-Za-z0-9_.-]*$');

  static RepositoryHomepage? fromPlugin(String? repository) {
    const scheme = 'https://';
    if (repository == null || !repository.startsWith(scheme)) return null;
    final homepage = repository.split('#').first;
    // Uri.parse normalizes dot segments and default ports. Check the original
    // authority and path before allowing the OS to open them.
    final parts = homepage.substring(scheme.length).split('/');
    final host = parts.first.split('.');
    if (host.length < 2 ||
        !host.every(_hostLabel.hasMatch) ||
        parts.length < 2 ||
        !parts.skip(1).every(_segment.hasMatch)) {
      return null;
    }
    return RepositoryHomepage._(Uri.parse(homepage));
  }
}
