import 'dart:io';

typedef PreviewTransport = ({
  Stream<List<int>> input,
  Future<void> Function(String) send,
  void Function(String) report,
});

/// Only a dedicated SDK preview process owns standard I/O and its exit status.
Future<Never> runPreviewProcess(
  Future<int> Function(PreviewTransport) run,
) async {
  final result = await run((
    input: stdin,
    send: (line) async {
      stdout.writeln(line);
      await stdout.flush();
    },
    report: stderr.writeln,
  ));
  try {
    await stderr.flush();
  } on IOException {
    exit(1);
  }
  exit(result);
}
