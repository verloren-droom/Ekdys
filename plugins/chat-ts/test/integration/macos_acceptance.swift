import Foundation
import CryptoKit
import CoreGraphics
import ImageIO

extension AccountGuiProbe {
  static func runChatAcceptance(_ cli: URL, mode: String) throws -> Bool {
    if ["image-pair-send", "image-pair-read", "participant-send", "participant-receive", "chat-sender", "chat-receiver", "friend-request", "friend-accept", "group-create", "group-join", "group-management", "group-member-leave", "chat-overlap", "large-view", "lan-receive"].contains(mode) {
      try chatWorkspace(cli, mode: mode)
      return true
    }
    if ["registration", "password-reset", "ordinary", "administrator", "administrator-rejected", "administrator-actions", "administrator-mail-sender", "administrator-approve-registration", "maintenance", "ordinary-recovery", "administrator-recovery"].contains(mode) {
      try acceptance(cli, mode)
      return true
    }
    return false
  }

  /// Use the same account transport, public profile and installed catalog as an installed client.
  static func chatWorkspace(_ cli: URL, mode: String) throws {
    guard let line = readLine(),
          let request = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: String] else { throw AccountSessionError.invalid }
    try chatWorkspace(cli, mode: mode, input: request)
  }

  static func chatWorkspace(_ cli: URL, mode: String, input: [String: String]) throws {
    var request = input
    guard let digest = request.removeValue(forKey: "pluginDigest"),
          let profile = request["profile"], let binding = request["connectionSha256"],
          let fields = try JSONSerialization.jsonObject(with: Data(profile.utf8)) as? [String: String],
          let authority = fields["account_authority"], let deployment = fields["account_deployment"]
    else { throw AccountSessionError.invalid }
    let peerId = request.removeValue(forKey: "peer")
    let peerName = request.removeValue(forKey: "peerNickname")
      ?? peerId.map { "User-" + String($0.dropFirst(5).prefix(8)) }
    let singleParts = request.removeValue(forKey: "singleParts") == "yes"
    let peerPassword = request.removeValue(forKey: "peerPassword")
    let groupId = request.removeValue(forKey: "groupId")
    var createdGroup: String?
    let administrator = fields["account_role"] == "administrator"
    if administrator {
      let token = (UUID().uuidString + UUID().uuidString).replacingOccurrences(of: "-", with: "").lowercased()
      guard let user = request["user"], let password = request.removeValue(forKey: "password") else { throw AccountSessionError.invalid }
      let management = try AccountSession(cli:cli,publicBinding:binding,operation:.management)
      defer { management.cancel(); _ = management.join() }
      let saved = try management.exchange.management(["profile":profile,"connectionSha256":binding,"user":user,"password":password,"action":"status","remember":token],authority:authority,deployment:deployment)
      guard saved["state"] as? String == "ready", management.join() else { throw AccountSessionError.invalid }
      request["resume"] = token
    }
    let session = try AccountSession(cli: cli, publicBinding: binding)
    var closed = false
    var step = "login"
    defer {
      if !closed {
        FileHandle.standardError.write(Data("workspace action failed: \(step)\n".utf8))
        session.cancel()
        _ = session.join()
      }
    }
    var identity = ["authority": authority, "deployment": deployment]
    let otherDigest = request.removeValue(forKey: "otherDigest")
    let login = try session.exchange.accountRequest(request, sequence: 0, state: "logged-in", identity: identity)
    identity["id"] = login.id
    var sequence = 0
    func workspace(_ command: [String: Any]) throws -> [String: Any] {
      sequence += 1
      let reply = try session.exchange.accountRequest(["operation": "workspace", "sequence": sequence, "request": command],
                                              sequence: sequence, state: "workspace", identity: identity)
      guard let value = reply.workspace else { throw AccountSessionError.invalid }
      return value
    }
    step = "open"
    let offered = try workspace(["operation": "open", "sha256": digest])
    guard offered["status"] as? String == "consent", let widget = offered["widgetId"] as? Int else {
      throw AccountSessionError.invalid
    }
    step = "consent"
    var response = try workspace(["operation": "consent", "widgetId": widget,
                                  "selected": ["client.account.invoke", "client.background.run"]])
    func action(_ id: String, _ value: String? = nil) throws {
      guard let revision = response["revision"] as? Int else { throw AccountSessionError.invalid }
      var command: [String: Any] = ["operation": "action", "widgetId": widget, "revision": revision, "action": id]
      if let value { command["value"] = value }
      step = id == "sent-friend-requests"
        ? (administrator ? "administrator-outbox" : "ordinary-outbox")
        : id
      response = try workspace(command)
      guard response["status"] as? String == "view" else {
        if let code = (response["code"] ?? response["status"]) as? String,
           code.range(of: "^[a-z_]{1,60}$", options: .regularExpression) != nil {
          FileHandle.standardError.write(Data("workspace rejected code: \(code)\n".utf8))
        }
        throw AccountSessionError.invalid
      }
    }
    guard response["status"] as? String == "view",
          let connection = response["pluginConnection"] as? [String: Any]
    else { throw AccountSessionError.invalid }
    guard connection["background"] as? Bool == true,
          let traffic = connection["traffic"] as? [String: Any],
          let uploaded = traffic["uploaded"] as? Int, uploaded > 0,
          let downloaded = traffic["downloaded"] as? Int, downloaded > 0
    else { throw AccountSessionError.invalid }
    func currentView() throws -> [String: Any] {
      guard let view = response["view"] as? [String: Any] else { throw AccountSessionError.invalid }
      return view
    }
    if mode == "chat-sender" || mode == "participant-send" {
      step = "release-foreground"
      let released = try workspace(["operation": "release_foreground"])
      guard released.count == 2, released["status"] as? String == "foreground_released",
            released["sequence"] as? Int == sequence else { throw AccountSessionError.invalid }
    }
    step = "background-sync"
    guard let sync = try currentView()["syncAction"] as? String,
          let revision = response["revision"] as? Int else { throw AccountSessionError.invalid }
    response = try workspace(["operation": "action", "widgetId": widget, "revision": revision,
                              "action": sync, "background": true])
    guard response["status"] as? String == "view", response["widgetId"] as? Int == widget,
          (response["pluginConnection"] as? [String: Any])?["background"] as? Bool == true
    else { throw AccountSessionError.invalid }
    func searchResultRow(for actionId: String) throws -> String {
      step = "find-search-result-action"
      guard let navigation = try currentView()["navigation"] as? [String: Any],
            let actions = navigation["entryActions"] as? [[String: Any]],
            let selected = actions.first(where: { $0["id"] as? String == actionId }),
            let rows = selected["items"] as? [String], rows.count == 1,
            let row = rows.first else { throw AccountSessionError.invalid }
      return row
    }
    func searchResultAction(_ id: String) throws {
      try action(id, searchResultRow(for: id))
    }
    @discardableResult
    func openGroup() throws -> String {
      step = "find-group-row"
      guard let navigation = try currentView()["navigation"] as? [String: Any],
            let entries = navigation["items"] as? [[String: Any]],
            let group = entries.first(where: { $0["group"] as? Bool == true })?["id"] as? String
      else { throw AccountSessionError.invalid }
      try action("conversation", group)
      guard let selected = try currentView()["navigation"] as? [String: Any],
            selected["selected"] as? String == group else { throw AccountSessionError.invalid }
      return group
    }
    func createGroup(invitingPeer: Bool = true) throws -> String {
      try action("create-group")
      if invitingPeer { try action("select-member", "f0") }
      try action("group-name", "Ekdys test")
      guard let result = response["view"] as? [String: Any], let rows = result["items"] as? [[String: Any]],
            let details = rows.first?["text"] as? String, let marker = details.range(of: "group:") else { throw AccountSessionError.invalid }
      let id = String(details[marker.upperBound...])
      guard AccountChannel.hex(id, length: 16) != nil else { throw AccountSessionError.invalid }
      try action("save-group")
      try action("close-dialog")
      step = "find-group-row"
      return id
    }
    func joinGroup(_ id: String) throws {
      try action("add-contacts")
      try action("search-category", "groups")
      try action("contact-query", id)
      try searchResultAction("accept-contact")
      try searchResultAction("save-group")
      try action("close-dialog")
    }
    func verifyExit(_ exitAction: String, group: String) throws {
      let before = try currentView()["items"] as? [[String: Any]]
      try action(exitAction)
      try action("cancel-group-edit")
      guard (try currentView()["items"] as? [[String: Any]])?.count == before?.count else {
        throw AccountSessionError.invalid
      }
      try action(exitAction)
      try action("confirm-group-exit")
      for phase in 0..<2 {
        if phase == 1 {
          try action("requests")
          try action("close-dialog")
        }
        guard let navigation = try currentView()["navigation"] as? [String: Any],
              navigation["selected"] is NSNull,
              let listed = navigation["items"] as? [[String: Any]],
              !listed.contains(where: { $0["id"] as? String == group })
        else { throw AccountSessionError.invalid }
      }
    }
    func verifyLargeView() throws {
      guard let view = response["view"] as? [String: Any], let navigation = view["navigation"] as? [String: Any],
            let rows = navigation["items"] as? [[String: Any]], let peer = rows.first(where: { ($0["id"] as? String)?.hasPrefix("p") == true })?["id"] as? String else { throw AccountSessionError.invalid }
      try action("conversation", peer)
      try action("conversation-options")
      for pinned in [true, false] {
        try action("toggle-conversation-pin", String(pinned))
        guard let settings = try currentView()["settings"] as? [[String: Any]],
              settings.first(where: { $0["id"] as? String == "toggle-conversation-pin" })?["enabled"] as? Bool == pinned
        else { throw AccountSessionError.invalid }
      }
      try action("return-to-chat")
      var size = 0
      for index in 0..<12 {
        try action("send-message", String(repeating: "a", count: 155) + String(index))
        size = try JSONSerialization.data(withJSONObject: response).count
        if size > 4096 { break }
      }
      guard size > 4096 else { throw AccountSessionError.invalid }
    }
    step = "verify-view"
    let sender = mode == "chat-sender" || mode == "chat-overlap"
    switch mode {
    case "friend-request":
      guard let peerId else { throw AccountSessionError.invalid }
      try action("add-contacts")
      try action("contact-query", peerId)
      try searchResultAction("request-friend")
      try action("close-dialog")
      try action("requests")
      try action("sent-friend-requests")
      step = administrator ? "match-administrator-outbox" : "match-ordinary-outbox"
      guard let outbox = try currentView()["navigation"] as? [String: Any],
            let entries = outbox["items"] as? [[String: Any]],
            let pending = entries.first(where: { $0["accountId"] as? String == peerId && $0["label"] as? String == peerName }),
            let entry = pending["id"] as? String else { throw AccountSessionError.invalid }
      try action("withdraw-friend-request", entry)
      guard try currentView()["text"] as? String == "Friend request withdrawn." else {
        throw AccountSessionError.invalid
      }
      guard let refreshed = try currentView()["navigation"] as? [String: Any],
            let remaining = refreshed["items"] as? [[String: Any]],
            !remaining.contains(where: { $0["label"] as? String == peerName })
      else { throw AccountSessionError.invalid }
      try action("close-dialog")
      try action("add-contacts")
      try action("contact-query", peerId)
      try searchResultAction("request-friend")
    case "friend-accept":
      sequence += 1
      let history = try session.exchange.accountRequest(
        ["operation": "announcement", "sequence": sequence, "poll": ["history": ["rule": NSNull()]]],
        sequence: sequence, state: "announcement", identity: identity
      ).announcement?["history"] as? [String: Any]
      guard let notices = history?["entries"] as? [[String: Any]],
            let rule = notices.first(where: { $0["title"] as? String == "Acceptance" })?["id"] as? String
      else { throw AccountSessionError.invalid }
      sequence += 1
      let details = try session.exchange.accountRequest(
        ["operation": "announcement", "sequence": sequence, "poll": ["history": ["rule": rule]]],
        sequence: sequence, state: "announcement", identity: identity
      ).announcement?["history"] as? [String: Any]
      guard let notice = details?["notice"] as? [String: Any],
            notice["text"] as? String == "Synthetic account announcement"
      else { throw AccountSessionError.invalid }
      try action("requests")
      try action("accept-contact", "r0")
    case "group-management":
      guard let peerId, let peerPassword else { throw AccountSessionError.invalid }
      let id = try createGroup(invitingPeer: false)
      let group = try openGroup()
      try action("conversation-options")
      try action("group-details")
      let details = try currentView()
      guard let rows = details["items"] as? [[String: Any]], rows.count == 2,
            rows.first?["text"] as? String == "Group ID · " + id
      else { throw AccountSessionError.invalid }
      try action("rename-group")
      try action("group-new-name", "Renamed group")
      guard (try currentView()["dialog"] as? [String: Any])?["title"] as? String == "Renamed group"
      else { throw AccountSessionError.invalid }
      try action("return-to-chat")
      guard let navigation = try currentView()["navigation"] as? [String: Any],
            let items = navigation["items"] as? [[String: Any]],
            items.contains(where: { $0["id"] as? String == group && $0["label"] as? String == "Renamed group" })
      else { throw AccountSessionError.invalid }

      try action("conversation-options")
      try action("group-details")
      try action("manage-group-members")
      try action("invite-group-member")
      try action("submit-group-invite", peerId)
      guard try currentView()["text"] as? String == "Group invitation saved" else {
        throw AccountSessionError.invalid
      }
      try action("back-to-group-members")
      try action("back-to-group-details")
      try action("open-group-admission")
      try action("enable-group-requests")
      try action("sync-group-admission")
      guard let pending = try currentView()["actions"] as? [[String: Any]],
            pending.contains(where: { $0["id"] as? String == "disable-group-requests" }),
            pending.contains(where: { $0["id"] as? String == "group-pending-1" })
      else { throw AccountSessionError.invalid }
      try action("back-to-group-details")
      try action("return-to-chat")
      try action("send-message", "Synthetic group message")
      var peer = request
      peer["user"] = peerId
      peer["password"] = peerPassword
      peer["pluginDigest"] = digest
      peer["groupId"] = id
      try chatWorkspace(cli, mode: "group-member-leave", input: peer)

      try action("conversation-options")
      try action("group-details")
      guard let members = try currentView()["items"] as? [[String: Any]], members.count == 2 else {
        throw AccountSessionError.invalid
      }
      try action("open-group-admission")
      guard let requests = try currentView()["actions"] as? [[String: Any]],
            requests.contains(where: {
              $0["id"] as? String == "group-pending-3" &&
                $0["label"] as? String == peerName.map { "Join request · " + $0 }
            }),
            !requests.contains(where: { $0["id"] as? String == "group-pending-2" })
      else { throw AccountSessionError.invalid }
      try action("group-pending-3")
      try action("approve-group-request")
      try action("disable-group-requests")
      try action("confirm-disable-group-requests")
      try action("sync-group-admission")
      guard let closedAdmission = try currentView()["actions"] as? [[String: Any]],
            closedAdmission.contains(where: { $0["id"] as? String == "enable-group-requests" })
      else { throw AccountSessionError.invalid }
      try action("back-to-group-details")
      guard let updatedMembers = try currentView()["items"] as? [[String: Any]], updatedMembers.count == 3 else {
        throw AccountSessionError.invalid
      }
      try action("manage-group-members")
      for operation in ["promote-group-member", "demote-group-member", "remove-group-member"] {
        try action("manage-member-0")
        try action(operation)
        guard let rows = try currentView()["items"] as? [[String: Any]],
              let peerName, (rows.first?["text"] as? String)?.hasSuffix(peerName) == true
        else { throw AccountSessionError.invalid }
        try action("confirm-member-change")
        guard try currentView()["text"] as? String == "Group membership updated" else {
          throw AccountSessionError.invalid
        }
        try action("back-to-group-members")
      }
      try action("back-to-group-details")
      guard let afterRemoval = try currentView()["items"] as? [[String: Any]], afterRemoval.count == 2 else {
        throw AccountSessionError.invalid
      }
      try verifyExit("disband-group", group: group)
      try verifyLargeView()
    case "group-member-leave":
      guard let groupId else { throw AccountSessionError.invalid }
      try joinGroup(groupId)
      let group = try openGroup()
      try action("conversation-options")
      try action("group-details")
      let details = try currentView()
      guard (details["dialog"] as? [String: Any])?["title"] as? String == "Renamed group",
            let rows = details["items"] as? [[String: Any]], rows.count == 3,
            let actions = details["actions"] as? [[String: Any]],
            actions.contains(where: { $0["id"] as? String == "leave-group" }),
            !actions.contains(where: {
              ["rename-group", "disband-group", "open-group-admission", "manage-group-members"]
                .contains($0["id"] as? String ?? "")
            })
      else { throw AccountSessionError.invalid }
      try verifyExit("leave-group", group: group)
      try action("add-contacts")
      try action("search-category", "groups")
      try action("contact-query", groupId)
      try searchResultAction("join-group")
      try searchResultAction("withdraw-group-request")
      _ = try searchResultRow(for: "join-group")
      try action("contact-query", groupId)
      try searchResultAction("join-group")
      _ = try searchResultRow(for: "withdraw-group-request")
    case "group-create":
      createdGroup = try createGroup()
      try openGroup()
      try action("send-message", "Synthetic group message")
    case "image-pair-send", "image-pair-read":
      guard let entries = (try currentView()["navigation"] as? [String:Any])?["items"] as? [[String:Any]],
            let target = entries.first(where: { $0["accountId"] as? String == peerId })?["id"] as? String else { throw AccountSessionError.invalid }
      try action("conversation", target)
      func attachment(_ fields: [Any], staged: Bool = false) throws {
        let value = String(decoding: try JSONSerialization.data(withJSONObject: fields, options: [.withoutEscapingSlashes]), as: UTF8.self)
        if !staged { try action("send-attachment", value); return }
        guard let revision = response["revision"] as? Int else { throw AccountSessionError.invalid }
        step = "stage-image-\(fields[3])"
        let ack = try workspace(["operation":"action","widgetId":widget,"revision":revision,"action":"send-attachment","value":value])
        guard ack["status"] as? String == "attachment_staged", ack["revision"] as? Int == revision else {
          if let code = (ack["code"] ?? ack["status"]) as? String, code.range(of: "^[a-z_]{1,60}$", options: .regularExpression) != nil {
            FileHandle.standardError.write(Data("workspace rejected code: \(code)\n".utf8))
          }
          throw AccountSessionError.invalid
        }
      }
      let sendingImages = mode == "image-pair-send"
      if !sendingImages {
        let latest = try currentView()["items"] as? [[String: Any]] ?? []
        guard latest.contains(where: { $0["text"] as? String == "Image pair sent" }) else { throw AccountSessionError.invalid }
      }
      for index in sendingImages ? [1, 2] : [2, 1] {
        let bytes = try testImage(seed: UInt32(index))
        let hash = SHA256.hash(data: bytes).map { String(format: "%02x", $0) }.joined()
        let name = "sample-\(index).png"
        let started = ProcessInfo.processInfo.systemUptime
        if sendingImages {
          let token = UUID().uuidString.replacingOccurrences(of:"-", with:"").lowercased()
          try attachment(["start", token, 1])
          let policy = try currentView()["attachments"] as? [String:Any]
          let page = !singleParts && policy?["pageTransfer"] as? Bool == true
          try attachment([page ? "prepare-pages" : "prepare", token, [["bytes":bytes.count, "sha256":hash, "name":name]]])
          let staging = ProcessInfo.processInfo.systemUptime
          let strideBytes = page ? 9216 : 1152
          for start in stride(from:0,to:bytes.count,by:strideBytes) {
            let part = bytes[start..<min(start + strideBytes, bytes.count)]
            try attachment([page ? "write-page" : "write-part", token, 0, start / 1152, part.base64EncodedString()], staged:true)
          }
          let publishing = ProcessInfo.processInfo.systemUptime
          try attachment(["send", token])
          let finished = ProcessInfo.processInfo.systemUptime
          let receipts = (bytes.count + strideBytes - 1) / strideBytes
          FileHandle.standardError.write(Data("upload stages \(receipts) receipts prepare \(staging - started) transfer \(publishing - staging) publish \(finished - publishing) seconds\n".utf8))
        }
        step = "find-image-\(index)"
        var items = try currentView()["items"] as? [[String:Any]] ?? []
        if !sendingImages && !items.contains(where: { $0["attachmentName"] as? String == name }),
           let actions = try currentView()["actions"] as? [[String:Any]],
           actions.contains(where: { $0["id"] as? String == "older-messages" }) {
          try action("older-messages")
          items = try currentView()["items"] as? [[String:Any]] ?? []
        }
        let named = items.first(where: { $0["attachmentName"] as? String == name })
        guard let item = named, let id = item["id"] as? String, item["attachmentBytes"] as? Int == bytes.count,
              item["attachmentSha256"] as? String == hash else {
          FileHandle.standardError.write(Data("image lookup \(index) rows \(items.count) sizes \(items.compactMap { $0["attachmentBytes"] as? Int }) name \(named != nil)\n".utf8))
          throw AccountSessionError.invalid
        }
        if mode == "image-pair-read" {
          let policy = try currentView()["attachments"] as? [String:Any]
          let page = !singleParts && policy?["pageTransfer"] as? Bool == true
          let strideBytes = page ? 9216 : 1152
          var received = Data(capacity: bytes.count)
          for start in stride(from:0,to:bytes.count,by:strideBytes) {
            step = "read-image"
            let value = "\(id):\(start / 1152)" + (page ? ":page" : "")
            let ack = try workspace(["operation":"action","widgetId":widget,"revision":response["revision"]!,
                                      "action":"read-attachment","value":value])
            guard ack["status"] as? String == "attachment_part", let encoded = ack["value"] as? String,
                  let part = Data(base64Encoded:encoded), part.count == min(strideBytes, bytes.count - start)
                  else { throw AccountSessionError.invalid }
            received.append(part)
          }
          guard received == bytes else { throw AccountSessionError.invalid }
        }
        FileHandle.standardError.write(Data("image \(index) \(bytes.count) bytes \(ProcessInfo.processInfo.systemUptime - started) seconds\n".utf8))
      }
      try action("send-message", sendingImages ? "Image pair sent" : "Image pair verified")
    case "participant-send", "participant-receive":
      guard let peerId, let peerName, let view = response["view"] as? [String: Any], let navigation = view["navigation"] as? [String: Any],
            let entries = navigation["items"] as? [[String: Any]],
            let entry = entries.first(where: { $0["label"] as? String == peerName }),
            let target = entry["id"] as? String else { throw AccountSessionError.invalid }
      let sending = mode == "participant-send", message = "Participant acceptance message"
      let unread = entry["unreadCount"] as? Int ?? 0
      let before = (view["badge"] as? [String: Any])?["count"] as? Int ?? 0
      if !sending && (unread <= 0 || before < unread) { throw AccountSessionError.invalid }
      try action("conversation", target)
      if !sending {
        let nextView = try currentView()
        let after = (nextView["badge"] as? [String: Any])?["count"] as? Int ?? 0
        guard after == before - unread else { throw AccountSessionError.invalid }
      }
      if sending { try action("send-message", message) }
      guard let conversation = response["view"] as? [String: Any], let items = conversation["items"] as? [[String: Any]],
            items.contains(where: {
              $0["text"] as? String == message &&
              $0["side"] as? String == (sending ? "outgoing" : "incoming") &&
              $0["senderId"] as? String == (sending ? login.id : peerId) &&
              $0["sender"] as? String == (sending ? "Administrator" : peerName)
            }) else { throw AccountSessionError.invalid }
    case "large-view":
      try verifyLargeView()
    case "lan-receive":
      guard let peerName,
            let navigation = try currentView()["navigation"] as? [String: Any],
            let entries = navigation["items"] as? [[String: Any]],
            let peer = entries.first(where: { $0["label"] as? String == peerName })?["id"] as? String
      else { throw AccountSessionError.invalid }
      try action("conversation", peer)
      let direct = try currentView()["items"] as? [[String: Any]]
      guard direct?.contains(where: {
        $0["text"] as? String == "Android LAN acceptance message" && $0["side"] as? String == "incoming"
      }) == true else { throw AccountSessionError.invalid }
      try openGroup()
      let group = try currentView()["items"] as? [[String: Any]]
      let mention = "@" + String(login.id.dropFirst(5)) + " " + String(repeating: "群", count: 180)
      guard group?.contains(where: {
        $0["text"] as? String == mention &&
          ($0["highlights"] as? [[String: Int]]) == [["start": 0, "end": 33]]
      }) == true
      else { throw AccountSessionError.invalid }
    case "group-join":
      guard let groupId else { throw AccountSessionError.invalid }
      try joinGroup(groupId)
      try openGroup()
      try action("send-message", "Joined the group")
    default:
      guard let view = response["view"] as? [String: Any], let navigation = view["navigation"] as? [String: Any],
            let peers = navigation["items"] as? [[String: Any]], let peer = peers.first(where: { ($0["id"] as? String)?.hasPrefix("p") == true })?["id"] as? String
      else { throw AccountSessionError.invalid }
      try action("conversation", peer)
      let message = "Synthetic native workspace message"
      if sender { try action("send-message", message) }
      if mode == "chat-overlap" {
        guard let peerId, let peerPassword else { throw AccountSessionError.invalid }
        var peerRequest = request
        peerRequest["user"] = peerId
        peerRequest["password"] = peerPassword
        peerRequest["pluginDigest"] = digest
        try chatWorkspace(cli, mode: "chat-receiver", input: peerRequest)
        try action("conversation", peer)
      }
      guard let conversation = response["view"] as? [String: Any], let items = conversation["items"] as? [[String: Any]],
            items.contains(where: { $0["text"] as? String == message && $0["side"] as? String == (sender ? "outgoing" : "incoming") })
      else { throw AccountSessionError.invalid }
    }
    guard try workspace(["operation": "close", "widgetId": widget])["status"] as? String == "closed" else {
      throw AccountSessionError.invalid
    }
    if let other = otherDigest {
      step = "unselected-plugin"
      let unselected = try workspace(["operation": "open", "sha256": other])
      guard unselected["status"] as? String == "consent",
            let candidate = unselected["widgetId"] as? Int else { throw AccountSessionError.invalid }
      let refused = try workspace(["operation": "consent", "widgetId": candidate,
                                   "selected": ["client.account.invoke"]])
      guard refused["status"] as? String == "view",
            let reason = refused["pluginConnection"] as? [String: String],
            reason == ["reason": "package_not_selected"]
      else { throw AccountSessionError.invalid }
      guard try workspace(["operation": "close", "widgetId": candidate])["status"] as? String == "closed"
      else { throw AccountSessionError.invalid }
    }
    sequence += 1
    _ = try session.exchange.accountRequest(["operation": "logout", "sequence": sequence], sequence: sequence, state: "logged-out", identity: identity)
    closed = session.join()
    guard closed else { throw AccountSessionError.invalid }
    if let createdGroup { print(createdGroup) }
    else if mode != "group-member-leave" { print(sender ? "native-chat-sent" : mode == "chat-receiver" ? "native-chat-received" : mode) }
  }

  private static func testImage(seed: UInt32) throws -> Data {
    let side = 224
    var state = seed
    let pixels = Data((0..<(side * side * 3)).map { _ -> UInt8 in
      state = state &* 1664525 &+ 1013904223
      return UInt8(state >> 24)
    })
    let output = NSMutableData()
    guard let provider = CGDataProvider(data: pixels as CFData),
          let image = CGImage(width: side, height: side, bitsPerComponent: 8, bitsPerPixel: 24,
            bytesPerRow: side * 3, space: CGColorSpaceCreateDeviceRGB(), bitmapInfo: [],
            provider: provider, decode: nil, shouldInterpolate: false, intent: .defaultIntent),
          let destination = CGImageDestinationCreateWithData(output, "public.png" as CFString, 1, nil)
    else { throw AccountSessionError.invalid }
    CGImageDestinationAddImage(destination, image, nil)
    guard CGImageDestinationFinalize(destination) else { throw AccountSessionError.invalid }
    return output as Data
  }

  static func acceptance(_ cli: URL, _ mode: String) throws {
    guard let line = readLine(),
          let request = try JSONSerialization.jsonObject(with: Data(line.utf8)) as? [String: Any],
          let digest = request["connectionSha256"] as? String,
          let raw = request["profile"] as? String,
          let profile = try JSONSerialization.jsonObject(with: Data(raw.utf8)) as? [String: String],
          let authority = profile["account_authority"], let deployment = profile["account_deployment"]
    else { exit(2) }

    if mode.hasSuffix("-recovery") {
      try verifyRecovery(cli, mode: mode, request: request, digest: digest, authority: authority, deployment: deployment)
      print("\(mode)-verified")
      return
    }

    if mode == "maintenance" {
      try maintenance(cli, request, digest, authority, deployment)
      print("maintenance-verified")
      return
    }
    if ["administrator-actions", "administrator-mail-sender", "administrator-approve-registration"].contains(mode) {
      try managementActions(cli, request, digest: digest, authority: authority, deployment: deployment,
                            mode: mode)
      return
    }

    if mode == "administrator-rejected" {
      let session = try AccountSession(cli: cli, publicBinding: digest, operation: .management)
      guard (try? session.exchange.management(request, authority: authority, deployment: deployment)) == nil
      else { exit(3) }
      session.cancel()
      _ = session.join()
      print("administrator-rejected")
      return
    }
    if mode == "administrator" {
      let session = try AccountSession(cli: cli, publicBinding: digest, operation: .management)
      let response = try session.exchange.management(request, authority: authority, deployment: deployment)
      guard response["registrationApprovals"] as? Bool == true,
            response["userDirectory"] as? Bool == true,
            response["state"] as? String == "ready",
            let resources = response["resources"] as? [String: Int],
            (resources["residentBytes"] ?? 0) > 0,
            (resources["cpuBasisPoints"] ?? -1) >= 0,
            let plugins = response["plugins"] as? [String: Any],
            let application = plugins["application"] as? [String: Any],
            application["id"] as? String == "dev.ekdys.chat-ts",
            application["state"] as? String == "enabled",
            session.join() else { exit(3) }
      print("administrator-authenticated")
      return
    }
    var credentials = request
    var recoveredUser: String?
    if mode == "registration" || mode == "password-reset" {
      var registration = request
      let previousPassword = registration.removeValue(forKey: "previousPassword") as? String
      let chosenPassword = "自选密码-\(UUID().uuidString)"
      var earlierSession: AccountSession?
      var earlierIdentity = ["authority": authority, "deployment": deployment]
      defer { earlierSession?.cancel(); _ = earlierSession?.join() }
      if mode == "password-reset" {
        guard let previousPassword, let mailbox = request["mailbox"] as? String else { exit(3) }
        let earlier = try AccountSession(cli: cli, publicBinding: digest)
        earlierSession = earlier
        earlierIdentity["id"] = try earlier.exchange.accountRequest(
          ["user": mailbox, "password": previousPassword, "profile": raw, "connectionSha256": digest],
          sequence: 0, state: "logged-in", identity: earlierIdentity
        ).id
      }
      let session = try AccountSession(cli: cli, publicBinding: digest, operation: .registration)
      defer { session.cancel(); session.join() }
      let receipt = try session.exchange.register(registration, recovery: mode == "password-reset", code: { prompt, _ in
        print(prompt == .retry ? "verification-retry" : "verification-required")
        fflush(stdout)
        guard let code = readLine() else { return nil }
        return (code, chosenPassword)
      }, submitted: {})
      guard let receipt, session.join() else { exit(3) }
      if case let .status(status) = receipt {
        print(status.rawValue)
        return
      }
      guard let mailbox = request["mailbox"] as? String else { exit(3) }
      if mode == "password-reset" {
        guard let previousPassword, let earlierSession, let user = earlierIdentity["id"] else { exit(3) }
        recoveredUser = user
        let oldSession = try? earlierSession.exchange.accountRequest(["operation": "whoami", "sequence": 1], sequence: 1,
          state: "logged-in", identity: earlierIdentity)
        guard oldSession == nil else { exit(3) }
        let rejected = try AccountSession(cli: cli, publicBinding: digest)
        let prior = ["user": user, "password": previousPassword, "profile": raw, "connectionSha256": digest]
        let accepted = try? rejected.exchange.accountRequest(prior, sequence: 0, state: "logged-in",
          identity: ["authority": authority, "deployment": deployment, "id": user])
        rejected.cancel()
        _ = rejected.join()
        guard accepted == nil else { exit(3) }
      }
      credentials = ["user": mailbox, "password": chosenPassword,
                     "profile": raw, "connectionSha256": digest]
    }
    guard let user = credentials["user"] as? String else { exit(3) }
    var identity = ["authority": authority, "deployment": deployment]
    if AccountExchange.validSubject(user) { identity["id"] = user }
    if let recoveredUser { identity["id"] = recoveredUser }
    let session = try AccountSession(cli: cli, publicBinding: digest)
    var stage = "login"
    var closed = false
    defer {
      if !closed {
        FileHandle.standardError.write(Data("ordinary account probe failed: \(stage)\n".utf8))
        session.cancel()
        _ = session.join()
      }
    }
    let reply = try session.exchange.accountRequest(credentials, sequence: 0, state: "logged-in", identity: identity)
    identity["id"] = reply.id
    stage = "whoami"
    _ = try session.exchange.accountRequest(["operation": "whoami", "sequence": 1],
                            sequence: 1, state: "logged-in", identity: identity)
    stage = "logout"
    _ = try session.exchange.accountRequest(["operation": "logout", "sequence": 2],
                            sequence: 2, state: "logged-out", identity: identity)
    stage = "join"
    closed = session.join()
    guard closed else { throw AccountSessionError.transport }
    switch mode {
    case "registration": print("registered-and-authenticated")
    case "password-reset": print("password-reset-and-authenticated")
    default: print("ordinary-authenticated")
    }
  }

  /// The first CLI exits without logging out. Only the server-issued identity
  /// and the recovery secret are used by the next process.
  static func verifyRecovery(_ cli: URL, mode: String, request: [String: Any], digest: String,
                             authority: String, deployment: String) throws {
    let token = (UUID().uuidString + UUID().uuidString).replacingOccurrences(of: "-", with: "").lowercased()
    let admin = mode == "administrator-recovery"
    let operation: AccountSession.Operation = admin ? .management : .account
    var identity = ["authority": authority, "deployment": deployment]
    func start(_ fields: [String: Any], restore: Bool, revoke: Bool = false) throws -> String {
      let session = try AccountSession(cli: cli, publicBinding: digest, operation: operation)
      defer { session.cancel(); session.join() }
      if admin {
        var fields = fields
        fields["action"] = "status"
        if revoke { fields["revoke"] = true }
        let response = try session.exchange.management(fields, authority: authority, deployment: deployment)
        guard response["state"] as? String == "ready", session.join(),
              let subject = restore ? identity["id"] : response["accountId"] as? String,
              AccountExchange.validSubject(subject) else { throw AccountSessionError.invalid }
        return subject
      }
      let reply = try session.exchange.accountRequest(fields, sequence: 0, state: "logged-in", identity: identity)
      if revoke {
        _ = try session.exchange.accountRequest(["operation": "logout", "sequence": 1], sequence: 1, state: "logged-out", identity: identity)
        guard session.join() else { throw AccountSessionError.transport }
      }
      return reply.id
    }

    // Fixed exit codes identify the failed stage without recording credentials.
    do {
      identity["id"] = try start(request.merging(["remember": token]) { _, new in new }, restore: false)
    } catch { exit(41) }
    var recovery = request
    recovery.removeValue(forKey: "password")
    recovery["user"] = identity["id"]
    recovery["resume"] = token
    do {
      guard try start(recovery, restore: true) == identity["id"] else { exit(42) }
    } catch { exit(42) }
    do {
      guard try start(recovery, restore: true, revoke: true) == identity["id"] else { exit(43) }
    } catch { exit(43) }
    if (try? start(recovery, restore: true)) != nil { exit(44) }
    // Distinguish a revoked ticket from an endpoint that stopped serving.
    if admin {
      guard try start(request, restore: false) == identity["id"] else { throw AccountSessionError.invalid }
    } else {
      guard try start(request, restore: false, revoke: true) == identity["id"] else { throw AccountSessionError.invalid }
    }
  }

  /// Every management request uses a fresh CLI. Only a real ordinary account can acknowledge the announcement.
  static func maintenance(_ cli: URL, _ input: [String: Any], _ digest: String, _ authority: String, _ deployment: String) throws {
    var admin = input
    guard let ordinary = admin.removeValue(forKey: "ordinary") as? [String:String],
          let raw = ordinary["profile"], let binding = ordinary["connectionSha256"],
          let ordinaryProfile = try JSONSerialization.jsonObject(with:Data(raw.utf8)) as? [String:String]
    else { throw AccountSessionError.invalid }
    func call(_ action: Any, confirm: Bool = false) throws -> [String:Any] {
      let process = try AccountSession(cli:cli, publicBinding:digest, operation:.management)
      defer { process.cancel(); _ = process.join() }
      var request = admin
      request["action"] = action
      let receipt = try process.exchange.management(request, authority:authority, deployment:deployment, submitting:confirm ? {} : nil)
      guard process.join() else { throw AccountSessionError.invalid }
      return receipt
    }
    let initial = try call("status")
    guard let generation = initial["generation"] as? Int, initial["maintenancePending"] as? Bool == false else {throw AccountSessionError.invalid}
    func submit(_ title:String, _ previous: Any, _ wait:Double) throws -> String {
      let notice:[String:Any] = ["operation":"create","style":"toast","title":title,"text":title,
        "recipients":NSNull(),"trigger":"scheduled","at":Int(Date().addingTimeInterval(wait).timeIntervalSince1970*1000)]
      let receipt = try call(["maintenance":["operation":"save","action":"stop","generation":generation,"previous":previous,"notice":notice]],confirm:true)
      guard let entry = receipt["plan"] as? [String:Any],let id = entry["id"] as? String,entry["confirmed"] as? Int == 0 else {throw AccountSessionError.invalid}
      return id
    }
    let list = ["maintenance":["operation":"list"]]
    let first = try submit("Original notice", NSNull(), 40)
    let replacement = try submit("Corrected notice", first, 40)
    guard first != replacement,
          try call(["maintenance":["operation":"cancel","id":first]],confirm:true)["code"] as? String == "maintenance_changed",
          try call("stop",confirm:true)["code"] as? String == "maintenance_changed",
          try call(["maintenance":["operation":"cancel","id":replacement]],confirm:true)["plan"] is NSNull else {throw AccountSessionError.invalid}
    let id = try submit("Ready to stop", NSNull(), 2)
    Thread.sleep(forTimeInterval:3)
    guard try call("status")["state"] as? String == "ready",
          (try call(list)["plan"] as? [String:Any])?["id"] as? String == id else {throw AccountSessionError.invalid}
    let user = try AccountSession(cli:cli,publicBinding:binding)
    defer { user.cancel(); _ = user.join() }
    var identity = ["authority":ordinaryProfile["account_authority"]!,"deployment":ordinaryProfile["account_deployment"]!]
    let login = try user.exchange.accountRequest(ordinary,sequence:0,state:"logged-in",identity:identity)
    identity["id"] = login.id
    func poll(_ seq:Int,_ fields:[String:Any]) throws -> [String:Any]? {
      try user.exchange.accountRequest(["operation":"announcement","sequence":seq,"poll":fields],sequence:seq,state:"announcement",identity:identity).announcement
    }
    guard let offer=try poll(1,[:])?["notice"] as? [String:Any],
          offer["title"] as? String == "Ready to stop",let shown=offer["id"] as? String,
          try poll(2,["ack":shown,"showing":shown])?["active"] as? Bool == true else {throw AccountSessionError.invalid}
    _ = try user.exchange.accountRequest(["operation":"logout","sequence":3],sequence:3,state:"logged-out",identity:identity)
    guard user.join() else {throw AccountSessionError.invalid}
    // No further administrator traffic wakes the pending operation.
    Thread.sleep(forTimeInterval:3)
    let finished=try call(list)
    guard finished["plan"] is NSNull,let last=finished["last"] as? [String:Any],last["id"] as? String==id,
          last["state"] as? String=="completed",try call("status")["state"] as? String=="stopped" else {throw AccountSessionError.invalid}
  }

  static func managementActions(_ cli: URL, _ request: [String: Any], digest: String,
                                authority: String, deployment: String,
                                mode: String) throws {
    var stage = "login"
    let token = (UUID().uuidString + UUID().uuidString).replacingOccurrences(of: "-", with: "").lowercased()
    func call(_ action: Any, credentials: [String: Any], approves: Bool = false) throws -> [String: Any] {
      let session = try AccountSession(cli: cli, publicBinding: digest, operation: .management)
      defer { session.cancel(); session.join() }
      var fields = request
      fields.removeValue(forKey: "password")
      fields["action"] = action
      fields.merge(credentials) { _, new in new }
      var submitted = false
      let receipt = try session.exchange.management(fields, authority: authority, deployment: deployment,
                                           submitting: approves ? { submitted = true } : nil)
      guard submitted == approves, session.join() else { throw AccountSessionError.invalid }
      return receipt
    }
    guard var subject = request["user"] as? String else { throw AccountSessionError.invalid }
    func resume(_ action: Any, approves: Bool = false) throws -> [String: Any] {
      try call(action, credentials: ["user": subject, "resume": token], approves: approves)
    }
    do {
      guard let password = request["password"] else { throw AccountSessionError.invalid }
      let status = try call("status", credentials: ["password": password, "remember": token])
      subject = status["accountId"] as? String ?? subject
      guard status["state"] as? String == "ready", AccountExchange.validSubject(subject)
      else { throw AccountSessionError.invalid }

      if mode == "administrator-approve-registration" {
        stage = "count applications"
        let count = ["registration": ["operation": "get-pending-count"]]
        let waiting = try resume(count)
        guard waiting["state"] as? String == "pending-count", waiting["pending"] as? Int == 1
        else { throw AccountSessionError.invalid }
        stage = "find application"
        let list = try resume(["registration": ["operation": "list", "after": NSNull()]])
        guard let rows = list["applications"] as? [[String: Any]],
              let id = rows.first(where: { $0["mailbox"] as? String == "approval-journey@example.test" })?["id"] as? String
        else { throw AccountSessionError.invalid }
        stage = "approve application"
        let decision: [String: Any] = ["operation": "decide", "id": id, "approved": true]
        let result = try resume(["registration": decision], approves: true)
        guard result["approved"] as? Bool == true, result["id"] as? String == id else { throw AccountSessionError.invalid }
        let settled = try resume(count)
        guard settled["state"] as? String == "pending-count", settled["pending"] as? Int == 0
        else { throw AccountSessionError.invalid }
        print("administrator-approved-registration")
        return
      }
      if mode == "administrator-mail-sender" {
        stage = "read mail sender"
        let get = ["registration": ["operation": "get-mail-sender"]]
        let sender = try resume(get)
        guard sender["state"] as? String == "mail-sender",
              let revision = sender["revision"] as? Int,
              sender["configured"] as? Bool == false else { throw AccountSessionError.invalid }
        stage = "save mail sender"
        let mailbox = "sender-updated@example.test"
        let change: [String: Any] = ["operation": "set-mail-sender", "revision": revision,
                                    "sender": ["mailbox": mailbox, "authorization": "fixture-smtp-settings"]]
        let result = try resume(["registration": change], approves: true)
        guard result["state"] as? String == "rejected",
              result["code"] as? String == "registration_mail_sender_unverified",
              try resume(get) as NSDictionary == sender as NSDictionary
        else { throw AccountSessionError.invalid }
        print("administrator-mail-sender-verified")
        return
      }

      stage = "refuse unapproved challenge"
      let describe = ["plugin": ["plugin": "dev.ekdys.chat-ts", "value": #"{"operation":"describe","locale":"zh"}"#]]
      do {
        _ = try resume(describe)
        exit(3)
      } catch AccountSessionError.invalid {
        // A challenge without approval never sends a confirmation.
      }
      stage = "read plugin settings"
      guard try resume(describe, approves: true)["status"] as? String == "read"
      else { throw AccountSessionError.invalid }

      stage = "publish announcement"
      let announcement: [String: Any] = [
        "operation": "create", "style": "toast", "title": "管理回归", "text": "合成公告",
        "at": NSNull(), "trigger": "immediate", "recipients": NSNull(),
      ]
      let created = try resume(["announcement": announcement], approves: true)
      guard created["state"] as? String == "created", let id = created["id"] as? String else { throw AccountSessionError.invalid }
      stage = "list and remove announcement, then log out"
      guard try resume(["announcement": ["operation": "list"]])["state"] as? String == "listed",
            try resume(["announcement": ["operation": "remove", "id": id]], approves: true)["state"] as? String == "removed",
            try call("status", credentials: ["user": subject, "resume": token, "revoke": true])["state"] as? String == "ready"
      else { throw AccountSessionError.invalid }
    } catch {
      FileHandle.standardError.write(Data("Administrator probe failed at: \(stage) (\(error)).\n".utf8))
      throw error
    }
    print("administrator-actions-verified")
  }

}
