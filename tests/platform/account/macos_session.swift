// Synthetic fixture only. The real GUI obtains these values in native sheets.
import Foundation

@main
struct AccountGuiProbe {
  static func main() {
    do {
      let arguments = CommandLine.arguments
      guard arguments.count == 3, AccountChannel.protectInput() else { exit(2) }
      let cli = URL(fileURLWithPath: arguments[1])
      let mode = arguments[2]
      #if EKDYS_CHAT_ACCEPTANCE
      if try runChatAcceptance(cli, mode: mode) { return }
      #endif
      var input = try FileHandle.standardInput.readToEnd() ?? Data()
      defer { input.resetBytes(in: 0..<input.count) }
      guard let request = try JSONSerialization.jsonObject(with: input) as? [String: String],
            let user = request["user"], let raw = request["profile"],
            let profile = try JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: String],
            let authority = profile["account_authority"], let deployment = profile["account_deployment"],
            let digest = request["connectionSha256"] else { exit(2) }
      let identity = ["id": user, "authority": authority, "deployment": deployment]
      let active = try AccountSession(cli: cli, publicBinding: digest)
      defer { active.cancel(); active.join() }
      let login = try active.exchange.accountRequest(
        request.filter { $0.key != "expectedMailbox" }, sequence: 0, state: "logged-in", identity: identity
      )
      if mode == "replace-password" || mode == "renew-after-password-change" {
        guard let old = request["password"] else { throw AccountSessionError.invalid }
        let chosen = "A-chosen-password-\(UUID().uuidString)"
        let sequence: Int
        if mode == "replace-password" {
          let wrong = String(repeating: old.hasPrefix("0") ? "1" : "0", count: 64)
          let rejected = try active.exchange.replacePassword(wrong, newPassword: chosen, sequence: 1, identity: identity)
          guard rejected.password == nil else { throw AccountSessionError.invalid }
          _ = try active.exchange.accountRequest(["operation": "whoami", "sequence": 2],
                                 sequence: 2, state: "logged-in", identity: identity)
          sequence = 3
        } else {
          sequence = 1
        }
        let receipt = try active.exchange.replacePassword(old, newPassword: chosen, sequence: sequence, identity: identity)
        guard let password = receipt.password, password != old,
              receipt.user == user, active.join() else { throw AccountSessionError.invalid }
        if mode == "renew-after-password-change" { print("ordinary-directory-revised") }
        return
      }
      let defaultNickname = "User-" + String(user.dropFirst(5).prefix(8))
      let frame = Data([0, 100]) + Data(repeating: 0x65, count: 64 * 64 * 4)
      let pixels = frame + frame
      let stored = try active.exchange.accountRequest(["operation": "profile", "sequence": 1],
                                             sequence: 1, state: "profile", identity: identity)
      guard stored.mailbox == request["expectedMailbox"] else { exit(3) }
      var sequence = 2
      if arguments[2] == "upload" {
        guard stored.pixels == nil, stored.nickname == defaultNickname else { exit(3) }
        let submission = try active.exchange.accountRequest(["operation": "setavatar", "sequence": sequence],
                                      sequence: sequence, state: "avatar-submitted",
                                      identity: identity, pixels: pixels)
        guard submission.published == true else { exit(3) }
        sequence += 1
        let saved = try active.exchange.accountRequest(
          ["operation": "setnickname", "sequence": sequence, "nickname": "示例用户"],
          sequence: sequence, state: "nickname", identity: identity
        )
        guard saved.accepted == true else { exit(3) }
        sequence += 1
      } else {
        guard stored.pixels == pixels, stored.nickname == "示例用户" else { exit(3) }
        let cleared = try active.exchange.accountRequest(
          ["operation": "setnickname", "sequence": sequence, "nickname": ""],
          sequence: sequence, state: "nickname", identity: identity
        )
        guard let clearedName = cleared.accepted else { exit(3) }
        sequence += 1
        let profile = try active.exchange.accountRequest(
          ["operation": "profile", "sequence": sequence],
          sequence: sequence, state: "profile", identity: identity
        )
        guard profile.nickname == (clearedName ? defaultNickname : "示例用户"), profile.pixels == pixels,
              clearedName || (profile.moderation?["nicknameWait"] as? Int ?? 0) > 0 else { exit(3) }
        sequence += 1
      }
      let announcement = try active.exchange.accountRequest(
        ["operation": "announcement", "sequence": sequence, "poll": [:]],
        sequence: sequence, state: "announcement", identity: identity
      ).announcement
      guard announcement?["active"] as? Bool == false else { exit(3) }
      sequence += 1
      if arguments[2] == "upload" {
        guard let notice = announcement?["notice"] as? [String: Any],
              notice["style"] as? String == "dialog",
              notice["title"] as? String == "Native account test notice",
              notice["text"] as? String == "Native account test notice",
              (notice["publishedAt"] as? Int ?? 0) > 0,
              let id = notice["id"] as? String, id.utf8.count == 32 else { exit(3) }
        let confirmation = try active.exchange.accountRequest(
          ["operation": "announcement", "sequence": sequence, "poll": ["ack": id, "showing": id]],
          sequence: sequence, state: "announcement", identity: identity
        ).announcement
        guard confirmation?["active"] as? Bool == true, confirmation?["notice"] is NSNull else { exit(3) }
        sequence += 1
      } else {
        guard announcement?["notice"] is NSNull else { exit(3) }
      }
      let history = try active.exchange.accountRequest(
        ["operation": "announcement", "sequence": sequence, "poll": ["history": ["rule": NSNull()]]],
        sequence: sequence, state: "announcement", identity: identity
      ).announcement?["history"] as? [String: Any]
      guard let entries = history?["entries"] as? [[String: Any]], entries.count == 1,
            entries[0]["title"] as? String == "Native account test notice",
            (entries[0]["publishedAt"] as? Int ?? 0) > 0 else { exit(3) }
      sequence += 1
      let whoami = try active.exchange.accountRequest(["operation": "whoami", "sequence": sequence],
                                      sequence: sequence, state: "logged-in", identity: identity)
      sequence += 1
      let logout = try active.exchange.accountRequest(["operation": "logout", "sequence": sequence],
                                      sequence: sequence, state: "logged-out", identity: identity)
      guard [login.traffic, whoami.traffic, logout.traffic].allSatisfy({
        ($0["uploaded"] ?? 0) > 0 && ($0["downloaded"] ?? 0) > 0 && ($0["elapsedMicros"] ?? 0) > 0
      }), active.join() else { exit(3) }
    } catch {
      exit(1)
    }
  }

}
