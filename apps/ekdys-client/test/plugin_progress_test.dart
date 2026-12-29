import 'package:ekdys_client/bridge/plugin_progress.dart';
import 'package:flutter_test/flutter_test.dart';

void main() {
  Map<String, dynamic> frame(String stage, [int? received, int? total]) => {
    'sequence': 1,
    'status': 'plugin_progress',
    'stage': stage,
    'received': ?received,
    'total': ?total,
  };

  test(
    'long downloads accept every advancing sample and only one stage start',
    () {
      PluginProgress? current;
      void accept(Map<String, dynamic> next) {
        current = parsePluginProgress(next, 'plugin_install_network', current);
      }

      accept(frame('resources'));
      expect(() => accept(frame('resources')), throwsFormatException);
      for (var i = 1; i <= 100; i++) {
        accept(frame('resources', i, 100));
      }
      for (final invalid in [
        frame('resources'),
        frame('resources', 100, 100),
        frame('resources', 99, 100),
        frame('resources', 101, 101),
        frame('source', 1, 1),
      ]) {
        expect(() => accept(invalid), throwsFormatException);
      }
      accept(frame('verifying'));
      accept(frame('installing'));
      expect(current?.stage, PluginStage.installing);
    },
  );

  test(
    'locally displayed initial stage does not consume its first wire frame',
    () {
      for (final operation in ['plugin_enable', 'plugin_update']) {
        final first = parsePluginProgress(frame('verifying'), operation, null);
        expect(first.stage, PluginStage.verifying);
        expect(
          () => parsePluginProgress(frame('verifying'), operation, first),
          throwsFormatException,
        );
      }
      expect(
        () => parsePluginProgress(
          frame('installing'),
          'server_plugin_check_update',
          null,
        ),
        throwsFormatException,
      );
      expect(
        () => parsePluginProgress(
          frame('archive', 0, 1),
          'plugin_install_network',
          null,
        ),
        throwsFormatException,
      );
    },
  );
}
