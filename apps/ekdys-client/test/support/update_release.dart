import 'dart:convert';

import 'package:crypto/crypto.dart';
import 'package:ekdys_client/updates/client_updates.dart';
import 'package:ekdys_client/updates/update_transfer.dart';

ClientUpdates fixtureClientUpdates({
  required Future<String> Function() fetch,
  ClientUpdateTransfer? transfer,
  String Function(String)? editManifest,
}) {
  final documents = <int, String>{};
  return ClientUpdates(
    transfer: transfer,
    fetch: () async {
      final releases = jsonDecode(await fetch()) as List<dynamic>;
      documents.clear();
      for (final (index, release) in releases.indexed) {
        final item = release as Map<String, dynamic>;
        final assets = item['assets'] as List<dynamic>;
        final id = 10000 + index;
        final manifest = jsonEncode({
          'version': (item['tag_name'] as String).substring(1),
          'flutter_revision': 'a' * 40,
          'assets': [
            for (final asset in assets.cast<Map<String, dynamic>>())
              {
                'artifact': asset['name'],
                'bytes': asset['size'],
                'sha256': (asset['digest'] as String).substring(7),
                'platform': 'test',
                'source_revision': 'a' * 40,
              },
            if (assets.isEmpty)
              {
                'artifact': 'unavailable-on-this-platform.dmg',
                'bytes': 1,
                'sha256': 'a' * 64,
                'platform': 'test',
                'source_revision': 'a' * 40,
              },
          ],
        });
        final configured = editManifest?.call(manifest) ?? manifest;
        final bytes = utf8.encode(configured);
        documents[id] = configured;
        assets.add({
          'name': 'latest.json',
          'id': id,
          'size': bytes.length,
          'state': 'uploaded',
          'digest': 'sha256:${sha256.convert(bytes)}',
        });
      }
      return jsonEncode(releases);
    },
    fetchManifest: (asset) async => documents[asset.id]!,
  );
}
