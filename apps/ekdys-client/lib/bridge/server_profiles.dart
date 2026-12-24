part of 'account_connection.dart';

typedef _ServerReference = ({
  String origin,
  String digest,
  bool passwordOnly,
  bool administrator,
  bool registration,
});
typedef _ServerSelection = ({_ServerReference reference, String profile});
typedef _ServerConfiguration = ({
  _ServerSelection selection,
  Map<ServerEntry, _ServerSelection> entries,
  List<String> administratorSelectors,
  bool? registrationMailConfigured,
  bool? registrationApprovalRequired,
  ServerEntry? selectedEntry,
  String stored,
});

extension _ServerEntries on _ServerConfiguration {
  _ServerConfiguration choose(ServerEntry entry) => (
    selection: entries[entry]!,
    entries: entries,
    administratorSelectors: administratorSelectors,
    registrationMailConfigured: registrationMailConfigured,
    registrationApprovalRequired: registrationApprovalRequired,
    selectedEntry: entry,
    stored: jsonEncode({
      ...jsonDecode(stored) as Map<String, dynamic>,
      'selectedEntry': entry.name,
    }),
  );

  bool sameServer(_ServerConfiguration next) {
    if ((selectedEntry == null) != (next.selectedEntry == null)) {
      return false;
    }
    if (next.selectedEntry == null) {
      return selection.reference == next.selection.reference;
    }
    // Discovery adds role-specific routes. Compare the original public trust settings.
    Map<String, dynamic> publicFields(_ServerConfiguration config) =>
        (jsonDecode(config.stored) as Map)['account'] as Map<String, dynamic>;
    return mapEquals(publicFields(this), publicFields(next));
  }

  ServerImportPreview preview({bool disconnectsAccount = false}) {
    final primary = entries[ServerEntry.account] ?? selection;
    final fields = jsonDecode(primary.profile) as Map<String, dynamic>;
    final certificate = fields['certificate'];
    return (
      origin: primary.reference.origin,
      disconnectsAccount: disconnectsAccount,
      certificate: certificate is String && isSha256Hex(certificate)
          ? certificate
          : null,
    );
  }
}

/// Resolves public profiles through the CLI without owning a login or preferences.
final class _ServerProfiles {
  _ServerProfiles(this.runtime, this.check);
  final ServerProfileCheck check;
  final CliConnection runtime;

  Future<void> verify(_ServerSelection selection) async {
    final verified = await _verifyPublicProfile(
      utf8.encode(selection.profile),
      selection.reference.origin,
    );
    if (verified.reference != selection.reference) {
      throw const FormatException('server_profile_response_invalid');
    }
  }

  Future<_ServerConfiguration> fromHistory(
    RecentLogin login,
    _ServerConfiguration configuration, {
    required bool administratorAllowed,
  }) async {
    final selection = await _readSelection(
      utf8.encode(login.profile),
      requireAccount: true,
    );
    final reference = selection.reference;
    if (reference.digest != login.digest ||
        reference.origin != login.origin ||
        reference.administrator != login.administrator ||
        (reference.administrator && !administratorAllowed)) {
      throw const FormatException('server_profile_response_invalid');
    }
    if (login.sharedProfile case final stored?) {
      final shared = await read(
        utf8.encode(stored),
        requireAccount: true,
        restoring: true,
      );
      if (shared.selectedEntry case final entry?) {
        final resolved = await discover(shared);
        if (resolved.entries[entry]?.reference != reference) {
          throw const FormatException('server_profile_response_invalid');
        }
        return resolved.choose(entry);
      }
      throw const FormatException('server_profile_response_invalid');
    }
    final entry = configuration.entries.entries
        .where((entry) => entry.value.reference == reference)
        .firstOrNull;
    return entry != null
        ? configuration.choose(entry.key)
        : _singleSelection(selection);
  }

  _ServerConfiguration _singleSelection(_ServerSelection selection) => (
    selection: selection,
    entries: const {},
    administratorSelectors: const <String>[],
    registrationMailConfigured: null,
    registrationApprovalRequired: null,
    selectedEntry: null,
    stored: selection.profile,
  );

  Future<_ServerConfiguration> read(
    Uint8List bytes, {
    bool requireAccount = false,
    bool restoring = false,
  }) async {
    final source = utf8.decode(bytes);
    final fields = decodeBoundedObject(
      source,
      maxBytes: AccountConnection.maxProfileBytes + (restoring ? 64 : 0),
      maxDepth: 3,
    );
    if (!fields.containsKey('formatVersion')) {
      return _singleSelection(
        await _readSelection(bytes, requireAccount: requireAccount),
      );
    }
    final hasSelected = restoring && fields.containsKey('selectedEntry');
    if (fields['formatVersion'] is! int ||
        fields['formatVersion'] != 1 ||
        !exactFields(fields, {
          'formatVersion',
          'account',
          if (hasSelected) 'selectedEntry',
        }) ||
        fields['account'] is! Map<String, dynamic>) {
      throw const FormatException('server_profile_invalid');
    }
    final account = fields['account'] as Map<String, dynamic>;
    if (account.keys.any(
      const {
        'account_role',
        'registration_authority',
        'registration_port',
      }.contains,
    )) {
      throw const FormatException('server_profile_invalid');
    }
    final primary = await _readSelection(
      utf8.encode(jsonEncode(account)),
      requireAccount: true,
    );
    if (primary.reference.administrator ||
        primary.reference.registration ||
        primary.reference.origin != account['origin']) {
      throw const FormatException('server_profile_invalid');
    }
    final selected = hasSelected
        ? ServerEntry.values
              .where((entry) => entry.name == fields['selectedEntry'])
              .firstOrNull
        : ServerEntry.account;
    if (selected == null) throw const FormatException('server_profile_invalid');
    return (
      selection: primary,
      entries: {ServerEntry.account: primary},
      administratorSelectors: const <String>[],
      registrationMailConfigured: null,
      registrationApprovalRequired: null,
      selectedEntry: selected,
      stored: jsonEncode(fields),
    );
  }

  Future<_ServerConfiguration> discover(
    _ServerConfiguration configuration,
  ) async {
    final source = jsonDecode(configuration.stored) as Map<String, dynamic>;
    final account = source['account'] as Map<String, dynamic>;
    final origin = account['origin'] as String;
    final profile = jsonEncode(account);
    final receipt = await _verifyPublicProfile(
      utf8.encode(profile),
      origin,
      discoverFor: account,
      requireAccount: true,
    );
    if (receipt.reference.administrator || receipt.reference.registration) {
      throw const FormatException('server_profile_response_invalid');
    }
    final services = receipt.services!;
    final registration = services.registration;
    final entries = {
      ServerEntry.account:
          registration?.selection ??
          (reference: receipt.reference, profile: profile),
      if (services.administrator case final admin?)
        ServerEntry.administrator: admin.selection,
    };
    final selected = entries.containsKey(configuration.selectedEntry)
        ? configuration.selectedEntry!
        : ServerEntry.account;
    return (
      selection: entries[selected]!,
      entries: entries,
      administratorSelectors: services.administrator?.selectors ?? const [],
      registrationMailConfigured: registration?.mailConfigured,
      registrationApprovalRequired: registration?.approvalRequired,
      selectedEntry: selected,
      stored: configuration.stored,
    );
  }

  Future<_ServerSelection> _readSelection(
    Uint8List bytes, {
    bool requireAccount = false,
  }) async => (
    reference: (await _verifyPublicProfile(
      bytes,
      null,
      requireAccount: requireAccount,
    )).reference,
    profile: utf8.decode(bytes),
  );

  Future<({_ServerReference reference, _ServerServices? services})>
  _verifyPublicProfile(
    Uint8List profile,
    String? expectedOrigin, {
    bool requireAccount = false,
    Map<String, dynamic>? discoverFor,
  }) async {
    if (!AccountConnection._validProfileSize(profile)) {
      throw const FormatException('server_profile_size');
    }
    final response = await runtime.requestServerProfile(
      profile,
      check: check,
      expectedOrigin: expectedOrigin,
      discoverServices: discoverFor != null,
    );
    check.ensureActive();
    final address = response['origin'];
    final digest = response['connectionSha256'];
    final password = response.containsKey('passwordOnly');
    final administrator = response.containsKey('administrator');
    final registration = response.containsKey('registration');
    if (!exactFields(response, {
          'status',
          'origin',
          'connectionSha256',
          if (password) 'passwordOnly',
          if (administrator) 'administrator',
          if (registration) 'registration',
          if (discoverFor != null) 'services',
        }) ||
        response['status'] != 'server_profile' ||
        address is! String ||
        address.length > AccountConnection.maxOriginLength ||
        !address.startsWith('https://') ||
        (expectedOrigin != null && address != expectedOrigin) ||
        (password && response['passwordOnly'] != true) ||
        (administrator && (!password || response['administrator'] != true)) ||
        (registration &&
            (!password || administrator || response['registration'] != true)) ||
        digest is! String ||
        !isSha256Hex(digest)) {
      throw const FormatException('server_profile_response_invalid');
    }
    if (requireAccount && !password) {
      throw const AccountFailure(code: 'account_profile_required');
    }
    return (
      reference: (
        origin: address,
        digest: digest,
        passwordOnly: password,
        administrator: administrator,
        registration: registration,
      ),
      services: discoverFor != null
          ? _parseServices(response['services'], discoverFor)
          : null,
    );
  }
}

typedef _ServerServices = ({
  ({_ServerSelection selection, bool mailConfigured, bool? approvalRequired})?
  registration,
  ({_ServerSelection selection, List<String> selectors})? administrator,
});

const _invalidServices = FormatException('server_profile_response_invalid');

_ServerSelection _serviceSelection(
  Map<String, dynamic> route,
  Map<String, dynamic> account,
  ServerEntry entry,
) {
  final overrides = route['fields'];
  final digest = route['connectionSha256'];
  final admin = entry == ServerEntry.administrator;
  final keys = admin
      ? const {'origin', 'account_authority', 'account_role'}
      : const {'registration_authority', 'registration_port'};
  if (overrides is! Map<String, dynamic> ||
      !exactFields(overrides, keys) ||
      !overrides.values.every((value) => value is String && value.isNotEmpty) ||
      digest is! String ||
      !isSha256Hex(digest)) {
    throw _invalidServices;
  }
  final fields = {...account, ...overrides};
  final origin = fields['origin'] as String;
  if (admin &&
      (fields['account_role'] != 'administrator' ||
          origin.length > AccountConnection.maxOriginLength ||
          !origin.startsWith('https://') ||
          Uri.parse(origin).host !=
              Uri.parse(account['origin'] as String).host)) {
    throw _invalidServices;
  }
  final profile = jsonEncode(fields);
  if (!AccountConnection._validProfileSize(utf8.encode(profile))) {
    throw const FormatException('server_profile_size');
  }
  return (
    profile: profile,
    reference: (
      origin: origin,
      digest: digest,
      passwordOnly: true,
      administrator: admin,
      registration: !admin,
    ),
  );
}

_ServerServices _parseServices(Object? raw, Map<String, dynamic> account) {
  if (raw is! Map<String, dynamic> ||
      raw.keys.any((key) => key != 'registration' && key != 'administrator')) {
    throw _invalidServices;
  }
  final mail = raw['registration'];
  final registration = switch (mail) {
    null when !raw.containsKey('registration') => null,
    {'mailConfigured': final bool configured}
        when mail is Map<String, dynamic> &&
            (mail.length == 3 ||
                (mail.length == 4 && mail['approvalRequired'] is bool)) =>
      (
        selection: _serviceSelection(mail, account, ServerEntry.account),
        mailConfigured: configured,
        approvalRequired: mail['approvalRequired'] as bool?,
      ),
    _ => throw _invalidServices,
  };
  final admin = raw['administrator'];
  final administrator = switch (admin) {
    null when !raw.containsKey('administrator') => null,
    {'selectors': final List selectors}
        when admin is Map<String, dynamic> &&
            admin.length == 3 &&
            selectors.isNotEmpty &&
            selectors.length <= 2 &&
            selectors.toSet().length == selectors.length &&
            selectors.every((value) => value is String && isSha256Hex(value)) =>
      (
        selection: _serviceSelection(admin, account, ServerEntry.administrator),
        selectors: List<String>.unmodifiable(selectors),
      ),
    _ => throw _invalidServices,
  };
  return (registration: registration, administrator: administrator);
}
