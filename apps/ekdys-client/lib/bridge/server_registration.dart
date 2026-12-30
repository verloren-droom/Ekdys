part of 'account_connection.dart';

typedef RegistrationApplication = ({
  String id,
  String mailbox,
  String? platform,
  DateTime submitted,
});

typedef RegistrationPage = ({
  bool required,
  List<RegistrationApplication> rows,
  String? next,
});

extension ServerRegistration on ServerManagement {
  Future<RegistrationMailTemplateState?> registrationMailTemplate({
    ({int revision, RegistrationMailTemplate? template})? update,
  }) async {
    return _registration(
      update == null
          ? {'operation': 'get-mail-template'}
          : {
              'operation': 'set-mail-template',
              'revision': update.revision,
              'template': switch (update.template) {
                final template? => {
                  'subject': template.subject,
                  'body': template.body,
                },
                null => null,
              },
            },
      mayCommit: update != null,
      accept: (receipt) {
        final state = parseRegistrationMailTemplate(receipt);
        if (update != null &&
            (state.revision < update.revision ||
                state.revision > update.revision + 1 ||
                state.custom != (update.template != null) ||
                state.active != (update.template ?? state.defaults))) {
          throw const AccountFailure(code: 'account_management_unknown');
        }
        return state;
      },
    );
  }

  Future<({int revision, String mailbox, bool oauth, bool configured})>
  registrationMailSender({
    ({int revision, String mailbox, String authorization})? update,
  }) async {
    final state = await _registration(
      update == null
          ? {'operation': 'get-mail-sender'}
          : {
              'operation': 'set-mail-sender',
              'revision': update.revision,
              'sender': {
                'mailbox': update.mailbox,
                'authorization': update.authorization,
              },
            },
      mayCommit: update != null,
      accept: (receipt) {
        if (receipt
            case {
              'state': 'mail-sender',
              'revision': final int revision,
              'mailbox': final String mailbox,
              'mode': 'implicitTlsLogin' || 'startTlsOAuth2',
              'configured': final bool configured,
            }
            when receipt.length == 5 &&
                revision > 0 &&
                revision <= maxServerUint32 &&
                AccountConnection.validAccountMailbox(mailbox)) {
          if (update != null &&
              (mailbox != update.mailbox ||
                  receipt['configured'] != true ||
                  revision < update.revision ||
                  revision > update.revision + 1)) {
            throw const AccountFailure(code: 'account_management_unknown');
          }
          return (
            revision: revision,
            mailbox: mailbox,
            oauth: receipt['mode'] == 'startTlsOAuth2',
            configured: configured,
          );
        }
        throw const FormatException('registration_receipt_invalid');
      },
    );
    if (state == null) {
      throw AccountFailure(
        code: _connection.busy
            ? 'registration_approval_busy'
            : 'account_connection_failed',
      );
    }
    return state;
  }

  Future<T?> _registration<T>(
    Map<String, Object?> registration, {
    required bool mayCommit,
    required T Function(Map<String, Object?>) accept,
    bool background = false,
  }) async {
    if (_status['registrationApprovals'] != true) return null;
    return _request(
      {'registration': registration},
      mayCommit: mayCommit,
      background: background,
      accept: accept,
    );
  }

  static const _maxDomains = 16;

  Future<List<String>?> registrationMailDomains({List<String>? update}) {
    if (update != null &&
        (update.length > _maxDomains ||
            update.any(
              (domain) => domain.codeUnits.any((unit) => unit > 0x7f),
            ))) {
      throw const AccountFailure(code: 'registration_mail_domains_invalid');
    }
    final requested = update?.map((domain) => domain.toLowerCase()).toList()
      ?..sort();
    if (requested != null && !_validDomains(requested)) {
      throw const AccountFailure(code: 'registration_mail_domains_invalid');
    }
    return _registration(
      requested == null
          ? {'operation': 'get-mail-domains'}
          : {'operation': 'set-mail-domains', 'domains': requested},
      mayCommit: requested != null,
      accept: (response) {
        if (response
            case {'state': 'mail-domains', 'domains': final List domains}
            when response.length == 2 &&
                _validDomains(domains) &&
                (requested == null || listEquals(requested, domains))) {
          return List<String>.unmodifiable(domains);
        }
        throw const FormatException('registration_receipt_invalid');
      },
    );
  }

  Future<int?> refreshRegistrationCount() => _registration(
    {'operation': 'get-pending-count'},
    mayCommit: false,
    background: true,
    accept: (response) {
      if (response case {'state': 'pending-count', 'pending': final int count}
          when response.length == 2 && count >= 0 && count <= 64) {
        if (_pendingRegistrations != count) {
          _pendingRegistrations = count;
          _connection._changed();
        }
        return count;
      }
      throw const FormatException('registration_receipt_invalid');
    },
  );

  Future<bool?> registrationPolicy({bool? update}) => _registration(
    update == null
        ? {'operation': 'get-policy'}
        : {'operation': 'require', 'required': update},
    mayCommit: update != null,
    accept: (response) {
      if (response case {'state': 'configured', 'required': final bool required}
          when response.length == 2 && (update == null || update == required)) {
        return required;
      }
      throw const FormatException('registration_receipt_invalid');
    },
  );

  Future<bool> decideRegistration(String id, {required bool approve}) async {
    if (!_applicationId.hasMatch(id)) return false;
    return await _registration(
          {'operation': 'decide', 'id': id, 'approved': approve},
          mayCommit: true,
          accept: (response) {
            if (response.length != 3 ||
                response['state'] != 'decided' ||
                response['id'] != id ||
                response['approved'] != approve) {
              throw const FormatException('registration_receipt_invalid');
            }
            if (_pendingRegistrations > 0) _pendingRegistrations--;
            return true;
          },
        ) ??
        false;
  }

  static final _applicationId = RegExp(r'^(?!0{32}$)[0-9a-f]{32}$');
  static const _platforms = {
    'android',
    'ios',
    'linux',
    'macos',
    'windows',
    'other',
  };

  Future<RegistrationPage?> registrationPage({String? after}) {
    const pageSize = 8;
    if (after != null && !_applicationId.hasMatch(after)) return Future.value();
    return _registration(
      {'operation': 'list', 'after': after},
      mayCommit: false,
      accept: (receipt) {
        const invalid = FormatException('registration_receipt_invalid');
        if (receipt
            case {
              'state': 'listed',
              'required': final bool required,
              'applications': final List entries,
              'next': final String? next,
            }
            when receipt.length == 4 && entries.length <= pageSize) {
          final rows = <RegistrationApplication>[];
          var previous = after;
          for (final entry in entries) {
            if (entry
                case {
                  'id': final String id,
                  'mailbox': final String mailbox,
                  'platform': final String? platform,
                  'submitted': final int submitted,
                }
                when entry.length == 4 &&
                    _applicationId.hasMatch(id) &&
                    (previous == null || id.compareTo(previous) > 0) &&
                    AccountConnection.validAccountMailbox(mailbox) &&
                    (platform == null || _platforms.contains(platform)) &&
                    // Check the DateTime range in seconds before multiplication.
                    submitted > 0 &&
                    submitted <= 8640000000000) {
              rows.add((
                id: id,
                mailbox: mailbox,
                platform: platform,
                submitted: DateTime.fromMillisecondsSinceEpoch(
                  submitted * 1000,
                ),
              ));
              previous = id;
            } else {
              throw invalid;
            }
          }
          if (next != null && (rows.length != pageSize || next != previous)) {
            throw invalid;
          }
          if (after == null && next == null) {
            _pendingRegistrations = rows.length;
          }
          return (
            required: required,
            rows: List<RegistrationApplication>.unmodifiable(rows),
            next: next,
          );
        }
        throw invalid;
      },
    );
  }

  static final _domainLabel = RegExp(r'^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$');

  static bool _validDomains(List domains) {
    if (domains.length > _maxDomains) return false;
    var bytes = 0;
    var previous = '';
    for (final domain in domains) {
      if (domain is! String ||
          domain.length > 253 ||
          domain.compareTo(previous) <= 0 ||
          !domain.contains('.') ||
          !domain.split('.').every(_domainLabel.hasMatch)) {
        return false;
      }
      previous = domain;
      bytes += domain.length;
    }
    return bytes <= 2048;
  }
}
