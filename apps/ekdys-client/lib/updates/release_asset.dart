const clientRepository = 'verloren-droom/Ekdys';
const maxClientDownloadBytes = 128 * 1024 * 1024;

class ReleaseAsset {
  const ReleaseAsset({
    required this.id,
    required this.name,
    required this.bytes,
    required this.sha256,
  });

  final int id;
  final String name;
  final int bytes;
  final String sha256;
  bool get requiresManualLaunch =>
      name.endsWith('-windows-x64-preview-setup.exe');
}

String formatUpdateBytes(int bytes, int total, {bool includeUnit = true}) {
  final (divisor, unit) = total >= 1048576
      ? (1048576, 'MiB')
      : total >= 1024
      ? (1024, 'KiB')
      : (1, 'B');
  final amount = (bytes / divisor).toStringAsFixed(divisor == 1 ? 0 : 1);
  return includeUnit ? '$amount $unit' : amount;
}
