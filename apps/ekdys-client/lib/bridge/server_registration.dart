part of 'account_connection.dart';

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
          throw PlatformException(code: 'account_management_unknown');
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
                revision <= 0xffffffff &&
                AccountConnection.validAccountMailbox(mailbox)) {
          if (update != null &&
              (mailbox != update.mailbox ||
                  receipt['configured'] != true ||
                  revision < update.revision ||
                  revision > update.revision + 1)) {
            throw PlatformException(code: 'account_management_unknown');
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
      throw PlatformException(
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
  }) async {
    if (_status['registrationApprovals'] != true) return null;
    return _request(
      {'registration': registration},
      mayCommit: mayCommit,
      accept: accept,
    );
  }

  Future<List<String>?> registrationMailDomains({List<String>? update}) {
    final requested = update?.map((domain) => domain.toLowerCase()).toList()
      ?..sort();
    return _registration(
      update == null
          ? {'operation': 'get-mail-domains'}
          : {'operation': 'set-mail-domains', 'domains': update},
      mayCommit: update != null,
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

  Future<Map<String, Object?>?> manageRegistration(
    Map<String, Object?> registration,
  ) {
    return _registration(
      registration,
      mayCommit: !const {
        'list',
        'get-policy',
        'get-pending-count',
      }.contains(registration['operation']),
      accept: (response) {
        final valid = switch ((registration['operation'], response)) {
          (
            'get-pending-count',
            {'state': 'pending-count', 'pending': final int count},
          ) =>
            response.length == 2 && count >= 0 && count <= 64,
          (
            'list',
            {
              'state': 'listed',
              'required': bool _,
              'applications': List _,
              'next': Object? _,
            },
          ) =>
            response.length == 4,
          (
            'decide',
            {
              'state': 'decided',
              'id': final String id,
              'approved': final bool approved,
            },
          ) =>
            id == registration['id'] &&
                approved == registration['approved'] &&
                response.length == 3,
          ('get-policy', {'state': 'configured', 'required': bool _}) =>
            response.length == 2,
          (
            'require',
            {'state': 'configured', 'required': final bool required},
          ) =>
            required == registration['required'] && response.length == 2,
          _ => false,
        };

        if (!valid) throw const FormatException('registration_receipt_invalid');
        switch (response['state']) {
          case 'pending-count':
            _pendingRegistrations = response['pending'] as int;
          case 'decided' when pendingRegistrationCount > 0:
            _pendingRegistrations--;
        }
        return response;
      },
    );
  }

  static final _domainLabel = RegExp(r'^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$');

  static bool _validDomains(List domains) {
    if (domains.length > 16) return false;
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
