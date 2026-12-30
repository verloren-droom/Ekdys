import CryptoKit
import Foundation

struct AccountEndpoint {
  let profile: String
  let digest: String
  let authority: String
  let deployment: String
  let origin: String
  let administrator: Bool
  let hasRegistration: Bool
  private let fields: [String: String]

  init?(profile: String, digest: String) {
    guard profile.utf8.count <= 131072, AccountChannel.hex(digest, length: 32) != nil,
          let fields = (try? JSONSerialization.jsonObject(with: Data(profile.utf8))) as? [String: String],
          let origin = fields["origin"], !origin.isEmpty, origin.utf8.count <= 267,
          let authority = fields["account_authority"], AccountChannel.hex(authority, length: 32) != nil,
          let deployment = fields["account_deployment"], AccountChannel.hex(deployment, length: 32) != nil
    else { return nil }
    self.profile = profile
    self.digest = digest
    self.authority = authority
    self.deployment = deployment
    self.origin = origin
    self.fields = fields
    administrator = fields["account_role"] == "administrator"
    hasRegistration = !administrator && fields["registration_authority"] != nil && fields["registration_port"] != nil
  }

  var identity: [String: String] { ["authority": authority, "deployment": deployment] }

  func sharesTrust(with other: AccountEndpoint) -> Bool {
    guard deployment == other.deployment, let host = URL(string: origin)?.host,
          URL(string: other.origin)?.host == host else { return false }
    return ["address", "certificate", "roots", "crls", "crl_sha256"].allSatisfy {
      fields[$0] == other.fields[$0]
    }
  }
}

// Discovery selects a destination. Only the authenticated reply establishes the role.
struct AdministratorRoute {
  let endpoint: AccountEndpoint
  private let selectors: Set<String>

  init?(_ raw: Any, from account: AccountEndpoint) {
    guard !account.administrator, let values = raw as? [String: Any], values.count == 3,
          let selectors = values["selectors"] as? [String], (1...2).contains(selectors.count),
          Set(selectors).count == selectors.count,
          selectors.allSatisfy({ AccountChannel.hex($0, length: 32) != nil }),
          let profile = values["profile"] as? String, let digest = values["digest"] as? String,
          let endpoint = AccountEndpoint(profile: profile, digest: digest),
          endpoint.administrator, endpoint.sharesTrust(with: account) else { return nil }
    self.endpoint = endpoint
    self.selectors = Set(selectors)
  }

  func matches(_ login: String) -> Bool {
    selectors.contains(Self.administratorSelector(endpoint.authority, login))
  }

  private static func administratorSelector(_ authority: String, _ login: String) -> String {
    let name: String
    if let separator = login.lastIndex(of: "@") {
      name = String(login[...separator]) + login[login.index(after: separator)...].lowercased()
    } else {
      name = login
    }
    return SHA256.hash(data: Data("Ekdys administrator login route\u{0}\(authority)\u{0}\(name)".utf8))
      .map { String(format: "%02x", $0) }.joined()
  }
}

enum AccountManagement {
  static func authenticatedUser(_ login: String, status: inout [String: Any]) -> String? {
    guard let state = status["state"] as? String, ["ready", "stopped"].contains(state),
          let generation = status["generation"] as? Int, generation >= 0 else { return nil }
    if AccountExchange.validMailbox(login) {
      guard let subject = status.removeValue(forKey: "accountId") as? String,
            AccountExchange.validSubject(subject) else { return nil }
      return subject
    }
    return AccountExchange.validSubject(login) ? login : nil
  }

  // Flutter boxes booleans and floating-point values as NSNumber too.
  private static func unsigned32(_ raw: Any?) -> UInt32? {
    guard let number = raw as? NSNumber, CFGetTypeID(number) != CFBooleanGetTypeID(),
          !CFNumberIsFloatType(number) else { return nil }
    return UInt32(exactly: number)
  }

  static func validAction(_ action: Any) -> Bool {
    if let action = action as? String { return ["status", "restart", "start", "stop", "check-native-update"].contains(action) }
    if let publication = action as? [String: [UInt8]], publication.count == 1,
       let hash = publication["publish-packages"] {
      return hash.count == 32
    }
    guard let envelope = action as? [String: [String: Any]], envelope.count == 1 else { return false }
    if let selection = envelope["apply-native-update"] {
      guard selection.count == 2, let current = selection["current"] as? String,
            let candidate = selection["candidate"] as? String, current != candidate else { return false }
      return AccountChannel.hex(current, length: 32) != nil && AccountChannel.hex(candidate, length: 32) != nil
    }
    func pluginTarget(_ target: [String: Any]) -> Bool {
      guard target.count == 3, let role = target["role"] as? String,
            ["application", "extension"].contains(role),
            let generation = target["generation"] as? Int, generation > 0,
            let digest = target["sha256"] as? String else { return false }
      return AccountChannel.hex(digest, length: 32) != nil
    }
    if let change = envelope["maintenance"], let operation = change["operation"] as? String {
      switch operation {
      case "list": return change.count == 1
      case "cancel": return change.count == 2 && (change["id"] as? String).flatMap { AccountChannel.hex($0, length: 16) } != nil
      case "save":
        guard change.count == 5, let generation = change["generation"] as? Int, generation >= 0,
              (change["previous"] is NSNull || (change["previous"] as? String).flatMap({ AccountChannel.hex($0, length: 16) }) != nil),
              let selected = change["action"], let notice = change["notice"] as? [String: Any],
              notice["operation"] as? String == "create", ["immediate", "scheduled"].contains(notice["trigger"] as? String) else { return false }
        let lifecycle = (selected as? String).map { ["restart", "start", "stop"].contains($0) } ?? false
        let publication = (selected as? [String: [UInt8]]).map { $0.count == 1 && $0["publish-packages"]?.count == 32 } ?? false
        return (lifecycle || publication) && validAction(["announcement": notice])
      default: return false
      }
    }
    if let target = envelope["review-plugin"] ?? envelope["plugin-logo"] { return pluginTarget(target) }
    if let storage = envelope["plugin-storage"] {
      guard let target = storage["target"] as? [String: Any], pluginTarget(target),
            let operation = storage["operation"] as? String else { return false }
      switch operation {
      case "inspect", "clear-cache":
        return storage.count == 2
      case "delete-data":
        guard storage.count == 3, let revision = storage["revision"] as? String,
              let value = UInt64(revision), value > 0, String(value) == revision
        else { return false }
        return true
      default:
        return false
      }
    }
    if let change = envelope["configure-plugin"] {
      guard change.count == 3, let target = change["target"] as? [String: Any], pluginTarget(target),
            let review = change["review"] as? String, AccountChannel.hex(review, length: 32) != nil
      else { return false }
      if change["permissions"] is NSNull { return true }
      guard let permissions = change["permissions"] as? [String] else { return false }
      return permissions.count <= 8 && Set(permissions).count == permissions.count &&
        permissions.allSatisfy { !$0.isEmpty && $0.utf8.count <= 64 }
    }
    func logFilter(_ raw: Any?) -> Bool {
      guard let fields = raw as? [String: Any], fields.count == 4, fields["query"] is String,
            fields["level"] is NSNull || ["info", "warn", "error"].contains(fields["level"] as? String)
      else { return false }
      return ["from", "until"].allSatisfy { fields[$0] is NSNull || fields[$0] is Int }
    }
    if let logs = envelope["logs"] {
      return logs.count == 3 && logFilter(logs["filter"]) &&
        (logs["revision"] is NSNull || (logs["revision"] as? Int).map { $0 >= 0 } == true) &&
        (logs["before"] is NSNull || (logs["before"] as? Int).map { $0 > 0 } == true)
    }
    if let review = envelope["review-log-cleanup"] { return logFilter(review) }
    if let clear = envelope["clear-logs"] {
      guard clear.count == 2, let hash = clear["review"] as? String else { return false }
      return AccountChannel.hex(hash, length: 32) != nil && logFilter(clear["filter"])
    }
    if let details = envelope["user-details"] {
      return details.count == 1 && (details["user"] as? String).map(AccountExchange.validSubject) == true
    }
    func scopedRevision(_ change: [String: Any]) -> Bool {
      guard let scope = change["scope"] as? String else { return false }
      return AccountChannel.hex(scope, length: 32) != nil && unsigned32(change["revision"]) != nil
    }
    if let change = envelope["network-policy"] {
      if change["operation"] as? String == "read" { return change.count == 1 }
      guard change["operation"] as? String == "set", change.count == 4,
            scopedRevision(change),
            let rules = change["rules"] as? [String: Any], rules.count == 4,
            let perIP = unsigned32(rules["maxPerIp"]), perIP > 0,
            rules["maxConnections"] is NSNull || unsigned32(rules["maxConnections"]).map({ $0 >= perIP }) == true,
            let allow = rules["allow"] as? [String], let deny = rules["deny"] as? [String]
      else { return false }
      return [allow, deny].allSatisfy { $0.count <= 32 && $0.allSatisfy { (1...18).contains($0.utf8.count) } }
    }
    if let change = envelope["runtime-policy"] {
      if change["operation"] as? String == "read" { return change.count == 1 }
      return change["operation"] as? String == "set" && change.count == 4 &&
        scopedRevision(change) && change["limits"] is [String: Any]
    }
    if let change = envelope["file-transfer-policy"] {
      if change["operation"] as? String == "read" { return change.count == 1 }
      guard change["operation"] as? String == "set", change.count == 5,
            scopedRevision(change),
            change["enabled"] is Bool, let text = change["maxBytes"] as? String,
            let limit = UInt64(text), limit > 0, String(limit) == text else { return false }
      return true
    }
    if let change = envelope["profile-moderation"] {
      switch change["operation"] as? String {
      case "policy", "pending": return change.count == 1
      case "configure":
        guard change.count == 6, scopedRevision(change),
              change["avatar_review"] is Bool, change["nickname_filter"] is Bool,
              let words = change["words"] as? [String] else { return false }
        return words.count <= 32 && words.allSatisfy { (1...48).contains($0.utf8.count) }
      case "queue": return change.count == 2 && (change["after"] is NSNull || (change["after"] as? String).map(AccountExchange.validSubject) == true)
      case "preview", "decide":
        guard change.count == 4, (change["user"] as? String).map(AccountExchange.validSubject) == true,
              (change["submission"] as? String).flatMap({ AccountChannel.hex($0, length: 16) }) != nil else { return false }
        return change["operation"] as? String == "preview" ? (change["offset"] as? Int).map { $0 >= 0 && $0 < AccountExchange.avatarSizes.upperBound } == true : change["approve"] is Bool
      default: return false
      }
    }
    if let users = envelope["users"] {
      guard users["after"] is NSNull || (users["after"] as? String).map(AccountExchange.validSubject) == true else {
        return false
      }
      if users.count == 1 { return true }
      guard users.count == 2, let query = users["query"] as? String else { return false }
      return (1...254).contains(query.utf8.count) && query.utf8.allSatisfy { (33...126).contains($0) }
    }
    if let registration = envelope["registration"] {
      switch registration["operation"] as? String {
      case "list":
        return registration.count == 2 && (registration["after"] is NSNull ||
          (registration["after"] as? String).flatMap { AccountChannel.hex($0, length: 16) } != nil)
      case "require": return registration.count == 2 && registration["required"] is Bool
      case "decide":
        return registration.count == 3 && registration["approved"] is Bool &&
          (registration["id"] as? String).flatMap { AccountChannel.hex($0, length: 16) } != nil
      case "get-policy", "get-pending-count", "get-mail-template", "get-mail-sender", "get-mail-domains": return registration.count == 1
      case "set-mail-domains":
        guard registration.count == 2, let domains = registration["domains"] as? [String],
              domains.count <= 16 else { return false }
        return domains.reduce(0) { $0 + $1.utf8.count } <= 2048 &&
          domains.allSatisfy { (1...253).contains($0.utf8.count) }
      case "set-mail-sender":
        guard registration.count == 3, let revision = registration["revision"] as? Int,
              revision > 0, UInt32(exactly: revision) != nil,
              let sender = registration["sender"] as? [String: String], sender.count == 2,
              let mailbox = sender["mailbox"], mailbox.contains("@"),
              AccountExchange.validLoginName(mailbox),
              let authorization = sender["authorization"],
              (1...3072).contains(authorization.utf8.count) else { return false }
        return authorization.utf8.allSatisfy { (33...126).contains($0) }
      case "set-mail-template":
        guard registration.count == 3, let revision = registration["revision"] as? Int,
              UInt32(exactly: revision) != nil else { return false }
        if registration["template"] is NSNull { return true }
        guard let template = registration["template"] as? [String: String], template.count == 2,
              let subject = template["subject"], let body = template["body"] else { return false }
        return (1...96).contains(subject.utf8.count) && (1...512).contains(body.utf8.count)
      default: return false
      }
    }
    if let notice = envelope["announcement"] {
      switch notice["operation"] as? String {
      case "list": return notice.count == 1
      case "remove":
        return notice.count == 2 && (notice["id"] as? String).flatMap { AccountChannel.hex($0, length: 16) } != nil
      case "create":
        guard notice.count == 7, let text = notice["text"] as? String,
              let title = notice["title"] as? String, (1...64).contains(title.utf8.count),
              let style = notice["style"] as? String, ["dialog", "toast"].contains(style),
              (1...(style == "dialog" ? 1024 : 240)).contains(text.utf8.count),
              let trigger = notice["trigger"] as? String else { return false }
        if !(notice["recipients"] is NSNull) {
          guard let recipients = notice["recipients"] as? [String],
                (1...12).contains(recipients.count), Set(recipients).count == recipients.count,
                recipients.allSatisfy(AccountExchange.validSubject) else { return false }
        }
        if ["scheduled", "daily"].contains(trigger) {
          return (notice["at"] as? Int).map { (1...4_102_444_800_000).contains($0) } == true
        }
        return ["immediate", "first_connection"].contains(trigger) && notice["at"] is NSNull
      default: return false
      }
    }
    guard let command = envelope["plugin"] as? [String: String], command.count == 2,
          let plugin = command["plugin"], !plugin.isEmpty, plugin.utf8.count <= 64,
          let value = command["value"], value.utf8.count <= 176 else { return false }
    return true
  }
}
