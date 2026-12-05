import Foundation

enum TagText {
  static func decode(_ payload: Data) -> String? {
    guard let flags = payload.first, flags < 64 else { return nil }
    let offset = 1 + Int(flags)
    guard (1...256).contains(payload.count - offset),
          let text = String(data: payload.dropFirst(offset), encoding: .utf8),
          !text.unicodeScalars.contains(where: { $0.properties.generalCategory == .control })
    else { return nil }
    return text
  }
}

#if !targetEnvironment(simulator)
import CoreNFC

final class DeviceTagReader: NSObject, NFCNDEFReaderSessionDelegate {
  static var available: Bool { NFCNDEFReaderSession.readingAvailable }
  private let result: (String, [String: Any]) -> Void
  private var session: NFCNDEFReaderSession?

  init(result: @escaping (String, [String: Any]) -> Void) { self.result = result }

  func start() {
    let reader = NFCNDEFReaderSession(delegate: self, queue: .main, invalidateAfterFirstRead: false)
    session = reader
    reader.begin()
  }

  func stop() {
    let reader = session
    session = nil
    reader?.invalidate()
  }

  func readerSession(_ reader: NFCNDEFReaderSession, didDetectNDEFs messages: [NFCNDEFMessage]) {
    guard session === reader else { return }
    for message in messages {
      if let record = message.records.first(where: { $0.typeNameFormat == .nfcWellKnown && $0.type == Data([0x54]) }) {
        guard let text = TagText.decode(record.payload) else { result("unavailable", [:]); return }
        result("ok", ["text": text])
        return
      }
    }
    result("unavailable", [:])
  }

  func readerSession(_ reader: NFCNDEFReaderSession, didInvalidateWithError error: Error) {
    guard session === reader else { return }
    session = nil
    switch (error as? NFCReaderError)?.code {
    case .readerSessionInvalidationErrorUserCanceled: result("cancelled", [:])
    case .readerSessionInvalidationErrorSessionTimeout: result("timeout", [:])
    case .readerErrorSecurityViolation: result("denied", [:])
    default: result("unavailable", [:])
    }
  }
}
#endif
