import Foundation

enum BundledCLI {
  static func locate(requireWorker: Bool = false) -> URL? {
    guard let directory = Bundle.main.executableURL?.deletingLastPathComponent() else { return nil }
    let cli = directory.appendingPathComponent("ekdys-cli")
    let files = FileManager.default
    guard files.isExecutableFile(atPath: cli.path) else { return nil }
    if requireWorker && !files.isExecutableFile(atPath: directory.appendingPathComponent("ekdys-worker").path) {
      return nil
    }
    return cli
  }

  // Both channels use the same minimal environment and private approval pipe.
  // The caller owns the pipe endpoints and the child until it is reaped.
  static func process(_ executable: URL, arguments: [String], approvals: FileHandle?) -> Process {
    let process = Process()
    process.executableURL = executable
    process.environment = ["LANG": "en_US.UTF-8", "TMPDIR": FileManager.default.temporaryDirectory.path]
    process.arguments = arguments + (approvals == nil ? [] : ["--protected-approvals"])
    process.standardError = approvals ?? FileHandle.nullDevice
    return process
  }
}
