import 'bridge/plugin_progress.dart';
import 'bridge/plugin_metadata.dart' show isPluginName;

import 'package:flutter/widgets.dart';

import 'languages/catalog.dart';
import 'display_text.dart';
import 'shortcuts.dart';
import 'updates/client_updates.dart';
import 'bridge/cli_connection.dart';
import 'bridge/account_connection.dart';
export 'languages/catalog.dart'
    show ClientLanguage, clientLanguages, loadClientLanguages;

/// Host vocabulary only; plugin content remains owned by its plugin.
final class ClientStrings {
  const ClientStrings(this.selectedLanguage);
  final ClientLanguage selectedLanguage;
  String get pluginPreview => _text('pluginPreview');
  String get previewReset => _text('previewReset');
  String get previewBuildFailed => _text('previewBuildFailed');

  factory ClientStrings.resolve(Locale locale) {
    for (final language in clientLanguages) {
      if (language.locale == locale) return ClientStrings(language);
    }
    return ClientStrings(
      clientLanguages.firstWhere(
        (language) => language.locale.languageCode == locale.languageCode,
        orElse: () => fallbackLanguage,
      ),
    );
  }

  String get reviewRestart => _text('reviewRestart');
  String get reviewApplied => _text('reviewApplied');
  String get reviewSkipped => _text('reviewSkipped');
  String get reviewHunkMismatch => _text('reviewHunkMismatch');
  String get excerptSelect => _text('excerptSelect');
  String get excerptRangeHelp => _text('excerptRangeHelp');
  String get excerptAttach => _text('excerptAttach');
  String get excerptRemove => _text('excerptRemove');
  String get excerptTooLarge => _text('excerptTooLarge');
  String get excerptRecipient => _text('excerptRecipient');
  String get reviewChanges => _text('reviewChanges');
  String get stopPluginRequest => _text('stopPluginRequest');
  String get sendPluginInput => _text('sendPluginInput');
  String get waitingForPluginResult => _text('waitingForPluginResult');
  String get reviewChooseFile => _text('reviewChooseFile');
  String get reviewSaveCopy => _text('reviewSaveCopy');
  String get reviewCopySaved => _text('reviewCopySaved');
  String get reviewDiscardCopy => _text('reviewDiscardCopy');
  String get reviewApply => _text('reviewApply');
  String get reviewUndo => _text('reviewUndo');
  String get reviewSkip => _text('reviewSkip');
  String get reviewRestore => _text('reviewRestore');
  String get reviewReplace => _text('reviewReplace');
  String get reviewReplaceDetail => _text('reviewReplaceDetail');
  String reviewLines(int start, int end) =>
      _text(start == end ? 'reviewLine' : 'reviewLines')
          .replaceAll('{a}', start.toString())
          .replaceAll('{b}', end.toString());
  String reviewError(String code) => _text(switch (code) {
    'mismatch' => 'reviewMismatch',
    'changed' => 'reviewChanged',
    'exists' => 'reviewCopyExists',
    'unknown' => 'reviewUnknown',
    'format' => 'reviewFormat',
    _ => 'reviewUnavailable',
  });
  String get showPluginNavigation => _text('showPluginNavigation');
  String get showPluginStatus => _text('showPluginStatus');
  String get hidePluginStatus => _text('hidePluginStatus');
  String get showPluginBadge => _text('showPluginBadge');
  String get hidePluginNavigation => _text('hidePluginNavigation');
  String get navigationPinned => _text('navigationPinned');
  String get pinNavigation => _text('pinNavigation');
  String get unpinNavigation => _text('unpinNavigation');
  String get createNavigationFolder => _text('createNavigationFolder');
  String get editNavigationFolder => _text('editNavigationFolder');
  String get dissolveNavigationFolder => _text('dissolveNavigationFolder');
  String get navigationFolderName => _text('navigationFolderName');
  String get invalidNavigationFolderName =>
      _text('invalidNavigationFolderName');
  String _text(String key) =>
      selectedLanguage.messages[key] ?? fallbackLanguage.messages[key]!;
  String get server => _text('server');
  String get serverAddress => _text('serverAddress');
  String get serverVerify => _text('serverVerify');
  String get continueAction => _text('continueAction');
  String get serverFieldRequired => _text('serverFieldRequired');
  String get serverIpv4 => _text('serverIpv4');
  String get serverConnectionDetails => _text('serverConnectionDetails');
  String get serverCertificateDigest => _text('serverCertificateDigest');
  String get serverCaCertificate => _text('serverCaCertificate');
  String get serverCrl => _text('serverCrl');
  String get serverCrlDigest => _text('serverCrlDigest');
  String get serverImport => _text('serverImport');
  String get serverImporting => _text('serverImporting');
  String get serverProfileCleared => _text('serverProfileCleared');
  String get serverImportFailed => _text('serverImportFailed');
  String get serverCredentialInvalid => _text('serverCredentialInvalid');
  String get serverRuntimeUnavailable => _text('serverRuntimeUnavailable');
  String get configureServer => _text('configureServer');
  String get serverConfiguration => _text('serverConfiguration');
  String get serverFingerprintCheck => _text('serverFingerprintCheck');
  String get serverProfileStoreFailed => _text('serverProfileStoreFailed');
  String get serverCheckFailed => _text('serverCheckFailed');
  String runtimeStatus(RuntimeStatus status) => _text(switch (status) {
    RuntimeStatus.ready => 'runtimeReady',
    RuntimeStatus.disconnected => 'runtimeDisconnected',
    RuntimeStatus.connecting => 'runtimeConnecting',
    RuntimeStatus.failed => 'runtimeFailed',
    RuntimeStatus.unavailable => 'runtimeUnavailable',
  });
  String get managementInvalidKeySearch => _text('managementInvalidKeySearch');
  String get emptyManagementSearch => _text('emptyManagementSearch');
  String get serverPluginStageUpdate => _text('serverPluginStageUpdate');
  String get serverPluginCheckUpdate => _text('serverPluginCheckUpdate');
  String get serverPluginNoUpdate => _text('serverPluginNoUpdate');
  String get serverPluginSourceRejected => _text('serverPluginSourceRejected');
  String serverPluginUpdateReady(String version) =>
      _text('serverPluginUpdateReady')
          .replaceAll('{version}', displayVersion(version));
  String get serverPluginUninstallPlanRequired =>
      _text('serverPluginUninstallPlanRequired');
  String get serverPluginStorageInUse => _text('serverPluginStorageInUse');
  String get serverPluginStorageChanged => _text('serverPluginStorageChanged');
  String get serverPluginStorageUnavailable =>
      _text('serverPluginStorageUnavailable');
  String get serverPluginStorageRetained =>
      _text('serverPluginStorageRetained');
  String get serverPluginStorageMemory => _text('serverPluginStorageMemory');
  String get pluginAuthorizeAccount => _text('pluginAuthorizeAccount');
  String get pluginAccountNeedsPermission =>
      _text('pluginAccountNeedsPermission');
  String get pluginReconnect => _text('pluginReconnect');
  String get pluginPackageNotSelected => _text('pluginPackageNotSelected');
  String get pluginConnectionDenied => _text('pluginConnectionDenied');
  String get pluginServiceUnavailable => _text('pluginServiceUnavailable');
  String get pluginAccountUnavailable => _text('pluginAccountUnavailable');
  String get plugins => _text('plugins');
  String get settings => _text('settings');
  String get workspace => _text('workspace');
  String get open => _text('open');
  String get cancel => _text('cancel');
  String get close => _text('close');
  String get quit => _text('quit');
  String get emptyTitle => _text('emptyTitle');
  String get permission => _text('permission');
  String get confirmPluginEnable => _text('confirmPluginEnable');
  String get selectAllPermissions => _text('selectAllPermissions');
  String get clearAllPermissions => _text('clearAllPermissions');
  String permissionDuration(int seconds) =>
      _text('permissionDuration').replaceFirst(
        '{duration}',
        seconds % 60 == 0
            ? _text('permissionMinutes')
                  .replaceFirst('{value}', '${seconds ~/ 60}')
            : _text('permissionSeconds').replaceFirst('{value}', '$seconds'),
      );
  String get pluginKeychainSigningRequired =>
      _text('pluginKeychainSigningRequired');
  String get permissionRemember => _text('permissionRemember');
  static final _operationName = RegExp(r'^[a-z][a-z0-9-]{0,31}$');

  String permissionScope(String scope) {
    final target = switch (scope.split('/')) {
      ['self'] => _text('permissionScopeSelf'),
      [final app, 'main']
          when app.startsWith('app:') && isPluginName(app.substring(4)) =>
        _text('permissionScopeApp').replaceFirst('{app}', app.substring(4)),
      [final app, final api, '1', final operation]
          when app.startsWith('api:') &&
              isPluginName(app.substring(4)) &&
              _operationName.hasMatch(api) &&
              _operationName.hasMatch(operation) =>
        _text('permissionScopeApi')
            .replaceFirst('{app}', app.substring(4))
            .replaceFirst('{api}', api)
            .replaceFirst('{version}', '1')
            .replaceFirst('{operation}', operation),
      _ => scope,
    };
    return _text('permissionScope').replaceFirst('{scope}', target);
  }

  String permissionPurpose(String purpose) =>
      _text('permissionPurpose').replaceFirst('{purpose}', purpose);

  static final _capabilityName = RegExp(r'^(host|client)(\.[a-z]+)+$');

  ({String name, String description}) permissionText(String capability) {
    if (_capabilityName.hasMatch(capability)) {
      final suffix = capability
          .split('.')
          .map((part) => part[0].toUpperCase() + part.substring(1))
          .join();
      final key = 'permission$suffix';
      if (fallbackLanguage.messages.containsKey('${key}Description')) {
        return (name: _text(key), description: _text('${key}Description'));
      }
    }
    return (
      name: _text('permissionUnknown').replaceFirst('{capability}', capability),
      description: _text('permissionUnknownDescription'),
    );
  }

  String get pluginNotificationTitle => _text('pluginNotificationTitle');
  String get pluginContent => _text('pluginContent');
  String pluginActionError(String code) => switch (code) {
    'account_workspace_unknown' ||
    'account_plugin_call_unknown' => _text('pluginWorkspaceUnknown'),
    'account_workspace_transport' => _text('pluginAccountTransportFailed'),
    'account_workspace_unavailable' => _text(
      'pluginAccountWorkspaceUnavailable',
    ),
    'account_session_expired' ||
    'account_unauthorized' => _text('pluginAccountSessionEnded'),
    'device_cleanup_unconfirmed' => _text('deviceCleanupUnconfirmed'),
    'device_os_denied' => _text('deviceSystemDenied'),
    'device_unavailable' => _text('deviceUnavailable'),
    'device_write_unknown' => _text('deviceWriteUnknown'),
    'device_notification_unknown' => _text('deviceNotificationUnknown'),
    'device_permission_denied' => _text('devicePermissionDenied'),
    'device_request_expired' ||
    'device_request_stale' => _text('deviceRequestExpired'),
    'device_result_invalid' ||
    'device_text_too_large' => _text('deviceResultInvalid'),
    _ => _text('pluginActionRejected'),
  };
  String get searchConversations => _text('searchConversations');
  String conversationUnread(int count) =>
      _text('conversationUnread').replaceFirst('{count}', '$count');
  String get conversationGroup => _text('conversationGroup');
  String get clearConversationSearch => _text('clearConversationSearch');
  String get noMatchingConversations => _text('noMatchingConversations');
  String get conversationActions => _text('conversationActions');
  String get pluginImage => _text('pluginImage');
  String get attachmentImages => _text('attachmentImages');
  String get attachmentFiles => _text('attachmentFiles');
  String get chooseImage => _text('chooseImage');
  String get chooseAttachmentFile => _text('chooseAttachmentFile');
  String get collapseAttachment => _text('collapseAttachment');
  String get attachmentImageInfo => _text('attachmentImageInfo');
  String get previousAttachmentImage => _text('previousAttachmentImage');
  String get nextAttachmentImage => _text('nextAttachmentImage');
  String get attachmentZoomIn => _text('attachmentZoomIn');
  String get attachmentZoomOut => _text('attachmentZoomOut');
  String get attachmentZoomFit => _text('attachmentZoomFit');
  String get attachmentCopyFailed => _text('attachmentCopyFailed');
  String get attachmentCopied => _text('attachmentCopied');
  String get saveAttachmentAs => _text('saveAttachmentAs');
  String get attachmentSaveFailed => _text('attachmentSaveFailed');
  String get attachmentReceivedWithoutPreview =>
      _text('attachmentReceivedWithoutPreview');
  String get showAttachmentPlayer => _text('showAttachmentPlayer');
  String get playAttachment => _text('playAttachment');
  String get pauseAttachment => _text('pauseAttachment');
  String get removeAttachment => _text('removeAttachment');
  String sendAttachmentsTo(String name) =>
      _text('sendAttachmentsTo').replaceFirst('{name}', name);
  String sendAttachmentCount(int count) =>
      _text('sendAttachmentCount').replaceFirst('{count}', '$count');
  String attachmentCountLimit(int count) =>
      _text('attachmentCountLimit').replaceFirst('{count}', '$count');
  String get attachmentPreviewUnsupported =>
      _text('attachmentPreviewUnsupported');
  String get attachmentFormatDisabled => _text('attachmentFormatDisabled');
  String attachmentSizeLimit(String size) =>
      _text('attachmentSizeLimit').replaceFirst('{size}', size);
  String get attachmentPauseTransfer => _text('attachmentPauseTransfer');
  String get attachmentResumeTransfer => _text('attachmentResumeTransfer');
  String get attachmentTransferPaused => _text('attachmentTransferPaused');
  String attachmentTransferSpeed(int bytes) =>
      _text('attachmentTransferSpeed')
          .replaceFirst('{size}', storageSize(bytes));
  String get attachmentPublishing => _text('attachmentPublishing');
  String get attachmentUnavailable => _text('attachmentUnavailable');
  String get conversationResizeEditor => _text('conversationResizeEditor');
  String get conversationFullMessage => _text('conversationFullMessage');
  String get conversationExpandMessage => _text('conversationExpandMessage');
  String get conversationQuoteMessage => _text('conversationQuoteMessage');
  String get conversationQuoteSelection => _text('conversationQuoteSelection');
  String get conversationRemoveQuote => _text('conversationRemoveQuote');
  String get conversationFindQuote => _text('conversationFindQuote');
  String get conversationQuoteWithdrawn => _text('conversationQuoteWithdrawn');
  String get conversationMessageWithdrawn =>
      _text('conversationMessageWithdrawn');
  String get conversationSenderProfile => _text('conversationSenderProfile');
  String get conversationSenderId => _text('conversationSenderId');
  String get conversationYou => _text('conversationYou');
  String get conversationUnknownSender => _text('conversationUnknownSender');
  String get appearance => _text('appearance');
  String get themeMode => _text('themeMode');
  String get settingsGeneral => _text('settingsGeneral');
  String get settingsPrivacy => _text('settingsPrivacy');
  String get settingsConnection => _text('settingsConnection');
  String get settingsAbout => _text('settingsAbout');
  String get myDevices => _text('myDevices');
  String get hideThisDevice => _text('hideThisDevice');
  String get hiddenDeviceDetail => _text('hiddenDeviceDetail');
  String get devicesEmpty => _text('devicesEmpty');
  String get devicePreferenceFailed => _text('devicePreferenceFailed');
  String get devicesSyncFailed => _text('devicesSyncFailed');
  String get devicesLoading => _text('devicesLoading');
  String get devicesUnavailable => _text('devicesUnavailable');
  String get refreshDevices => _text('refreshDevices');
  String get deviceConnectionInvite => _text('deviceConnectionInvite');
  String get deviceConnectionIncoming => _text('deviceConnectionIncoming');
  String get deviceConnectionPending => _text('deviceConnectionPending');
  String get deviceConnectionConfirmed => _text('deviceConnectionConfirmed');
  String get deviceConnectionConfirm => _text('deviceConnectionConfirm');
  String get deviceConnectionDecline => _text('deviceConnectionDecline');
  String get deviceConnectionCancel => _text('deviceConnectionCancel');
  String get deviceConnectionEnd => _text('deviceConnectionEnd');
  String get deviceConnectionDetail => _text('deviceConnectionDetail');
  String get deviceConnectionFailed => _text('deviceConnectionFailed');
  String get screenPrivacy => _text('screenPrivacy');
  String get screenPrivacyActive => _text('screenPrivacyActive');
  String get screenPrivacyScene => _text('screenPrivacyScene');
  String get screenPrivacyUnconfirmed => _text('screenPrivacyUnconfirmed');
  String get launchAtLogin => _text('launchAtLogin');
  String get launchAtLoginDescription => _text('launchAtLoginDescription');
  String get launchAtLoginApproval => _text('launchAtLoginApproval');
  String get launchAtLoginConflict => _text('launchAtLoginConflict');
  String get launchAtLoginUnavailable => _text('launchAtLoginUnavailable');
  String get launchAtLoginTemporaryLocation =>
      _text('launchAtLoginTemporaryLocation');
  String get launchAtLoginNotFound => _text('launchAtLoginNotFound');
  String get launchAtLoginSaveFailed => _text('launchAtLoginSaveFailed');
  String get language => _text('language');
  String get keyboardShortcuts => _text('keyboardShortcuts');
  String get editShortcuts => _text('editShortcuts');
  String get recordShortcut => _text('recordShortcut');
  String get clearShortcut => _text('clearShortcut');
  String get resetShortcuts => _text('resetShortcuts');
  String get shortcutSaveFailed => _text('shortcutSaveFailed');
  String get shortcutDisabled => _text('shortcutDisabled');
  String get shortcutConflict => _text('shortcutConflict');
  String get showSidebar => _text('showSidebar');
  String get hideSidebar => _text('hideSidebar');
  String get toggleNavigation => _text('toggleNavigation');
  String get newAlerts => _text('newAlerts');
  String get registrationNotificationPrompt =>
      _text('registrationNotificationPrompt');
  String get notifications => _text('notifications');
  String get badgePackageMismatch => _text('badgePackageMismatch');
  String get badgeUpdateAvailable => _text('badgeUpdateAvailable');
  String get hidePluginBadge => _text('hidePluginBadge');
  String get preferenceSaveFailed => _text('preferenceSaveFailed');
  String get clientVersion => _text('clientVersion');
  String get cliVersion => 'ekdys-cli';
  String get bundledCli => _text('bundledCli');
  String get checkUpdates => _text('checkUpdates');
  String get checkingUpdates => _text('checkingUpdates');
  String get pluginConnectionInactive => _text('pluginConnectionInactive');
  String get pluginConnectionSettings => _text('pluginConnectionSettings');
  String get statusUploadRate => _text('statusUploadRate');
  String get statusDownloadRate => _text('statusDownloadRate');
  String get downloadAndInstall => _text('downloadAndInstall');
  String get prepareUpdate => _text('prepareUpdate');
  String get updateAvailableTitle => _text('updateAvailableTitle');
  String get installedVersion => _text('installedVersion');
  String get availableVersion => _text('availableVersion');
  String get updateReleaseNotes => _text('updateReleaseNotes');
  String get downloadingUpdate => _text('downloadingUpdate');
  String get showDownloadDetails => _text('showDownloadDetails');
  String get hideDownloadDetails => _text('hideDownloadDetails');
  String get downloadPaused => _text('downloadPaused');
  String get downloadPausedShort => _text('downloadPausedShort');
  String get pauseUpdateDownload => _text('pauseUpdateDownload');
  String get resumeUpdateDownload => _text('resumeUpdateDownload');
  String get cancelUpdateDownload => _text('cancelUpdateDownload');
  String get updatePackageReady => _text('updatePackageReady');
  String get updateArchiveOpened => _text('updateArchiveOpened');
  String get openingUpdatePackage => _text('openingUpdatePackage');
  String get updateOpenFailed => _text('updateOpenFailed');
  String get verifyingUpdate => _text('verifyingUpdate');
  String get cancellingUpdate => _text('cancellingUpdate');
  String get savingUpdate => _text('savingUpdate');
  String get saveUpdate => _text('saveUpdate');
  String get installingUpdate => _text('installingUpdate');
  String get updateNow => _text('updateNow');
  String get allowUpdateInstall => _text('allowUpdateInstall');
  String get updateInstallPermission => _text('updateInstallPermission');
  String get updateInstallCancelled => _text('updateInstallCancelled');
  String get updateInstalled => _text('updateInstalled');
  String get updateInstallFailed => _text('updateInstallFailed');
  String get updateSaveFailed => _text('updateSaveFailed');
  String get noPlatformAsset => _text('noPlatformAsset');
  String get downloadSaved => _text('downloadSaved');
  String get downloadCancelled => _text('downloadCancelled');
  String get downloadFailed => _text('downloadFailed');
  String get downloadCleanupFailed => _text('downloadCleanupFailed');
  String updateStatus(UpdateStatus status, String? version) => switch (status) {
    UpdateStatus.idle => '',
    UpdateStatus.checking => checkingUpdates,
    UpdateStatus.unavailable => _text('noClientRelease'),
    UpdateStatus.current => _text('clientUpToDate'),
    UpdateStatus.available =>
      '${_text('updateAvailable')} ${displayVersion(version)}',
    UpdateStatus.failed => _text('updateCheckFailed'),
  };
  String commandLabel(ClientCommand command) => switch (command) {
    ClientCommand.plugins => plugins,
    ClientCommand.workspace => workspace,
    ClientCommand.settings => settings,
    ClientCommand.account => user,
    ClientCommand.toggleNavigation => toggleNavigation,
  };
  String get light => _text('light');
  String get dark => _text('dark');
  String get system => _text('system');
  String get addPlugin => _text('addPlugin');
  String get localPlugin => _text('localPlugin');
  String get networkPlugin => _text('networkPlugin');
  String get pluginNetworkUrl => _text('pluginNetworkUrl');
  String get pluginNetworkUrlHint => _text('pluginNetworkUrlHint');
  String get pluginLocalSelectionHint => _text('pluginLocalSelectionHint');
  String get inspectLocalPlugin => _text('inspectLocalPlugin');
  String get pluginInspectDropHint => _text('pluginInspectDropHint');
  String get pluginExecutionUnavailable => _text('pluginExecutionUnavailable');
  String get pluginContentSha256 => _text('pluginContentSha256');
  String get pluginArchiveSha256 => _text('pluginArchiveSha256');
  String get chooseFolder => _text('chooseFolder');
  String get sourceRepository => _text('sourceRepository');
  String get sourceRepositoryOpenFailed => _text('sourceRepositoryOpenFailed');
  String get pluginFileHint => _text('pluginFileHint');
  String get pluginDirectoryHint => _text('pluginDirectoryHint');
  String get pluginDirectory => _text('pluginDirectory');
  String get showPluginDetails => _text('showPluginDetails');
  String get hidePluginDetails => _text('hidePluginDetails');
  String get pluginFileSize => _text('pluginFileSize');
  String get pluginContentSize => _text('pluginContentSize');
  String get pluginSource => _text('pluginSource');
  String get pluginArchive => _text('pluginArchive');
  String get installPlugin => _text('installPlugin');
  String get choosePluginFile => _text('choosePluginFile');
  String get pluginSha256 => _text('pluginSha256');
  String pluginPackageDigest(String scope) =>
      _text('pluginPackageDigest').replaceAll('{scope}', scope);
  String get pluginVerificationWarning => _text('pluginVerificationWarning');
  String get pluginDigestVerified => _text('pluginDigestVerified');
  String get pluginInstallNotice => _text('pluginInstallNotice');
  String get pluginDigestMissing => _text('pluginDigestMissing');
  String get pluginDigestInvalid => _text('pluginDigestInvalid');
  String get pluginDropHint => _text('pluginDropHint');
  String get pluginDropInvalid => _text('pluginDropInvalid');
  String get chooseLocalPlugin => _text('chooseLocalPlugin');
  String get searchPlugins => _text('searchPlugins');
  String get noMatchingPlugins => _text('noMatchingPlugins');
  String get pluginRuntimeUnsupported => _text('pluginRuntimeUnsupported');
  String get pluginDisabled => _text('pluginDisabled');
  String get goEnablePlugin => _text('goEnablePlugin');
  String get enablePlugin => _text('enablePlugin');
  String get disablePlugin => _text('disablePlugin');
  String get pluginAbout => _text('pluginAbout');
  String get pluginUpdateCheckFailed => _text('pluginUpdateCheckFailed');
  String get pluginUpdateCurrent => _text('pluginUpdateCurrent');
  String get pluginRepositoryUnsupported =>
      _text('pluginRepositoryUnsupported');
  String get pluginUpdateUnavailable => _text('pluginUpdateUnavailable');
  String get pluginInstalledUpdateUnavailable =>
      _text('pluginInstalledUpdateUnavailable');
  String pluginProgressLabel(PluginStage stage) => _text(stage.messageKey);
  String get pluginUpdateConsent => _text('pluginUpdateConsent');
  String get pluginInstallUpdate => _text('pluginInstallUpdate');
  String get pluginUpdated => _text('pluginUpdated');
  String pluginUpdateVersion(String version, String tag) =>
      _text('pluginUpdateVersion')
          .replaceAll('{version}', displayVersion(version))
          .replaceAll('{tag}', tag);
  String get pluginPackageName => _text('pluginPackageName');
  String get pluginVersion => _text('pluginVersion');
  String get pluginAuthor => _text('pluginAuthor');
  String get pluginActions => _text('pluginActions');
  String get applicationEvaluations => _text('applicationEvaluations');
  String get rejectedRequests => _text('rejectedRequests');
  String get averageExecution => _text('averageExecution');
  String get maximumExecution => _text('maximumExecution');
  String get searchSuggestions => _text('searchSuggestions');
  String get noSuggestions => _text('noSuggestions');
  String get serverLogs => _text('serverLogs');
  String get searchServerLogs => _text('searchServerLogs');
  String get logSearchShort => _text('logSearchShort');
  String get logCleanupUnknown => _text('logCleanupUnknown');
  String get logPause => _text('logPause');
  String get logFollow => _text('logFollow');
  String get logReconnecting => _text('logReconnecting');
  String get logRateLimited => _text('logRateLimited');
  String get logDateRange => _text('logDateRange');
  String get logCleanup => _text('logCleanup');
  String get logChanged => _text('logChanged');
  String get logAllDates => _text('logAllDates');
  String logCleanupPrompt(int value) =>
      _text('logCleanupPrompt').replaceAll('{value}', value.toString());
  String get logLevelAll => _text('logLevelAll');
  String get logLevelInfo => _text('logLevelInfo');
  String get logLevelWarn => _text('logLevelWarn');
  String get logLevelError => _text('logLevelError');
  String get logNewer => _text('logNewer');
  String get logOlder => _text('logOlder');
  String get logEmpty => _text('logEmpty');
  String get logUnavailable => _text('logUnavailable');
  String get logExpired => _text('logExpired');
  String get logWriteFailed => _text('logWriteFailed');
  String logCount(int value) =>
      _text('logCount').replaceAll('{value}', value.toString());
  String logGeneration(int value) =>
      _text('logGeneration').replaceAll('{value}', value.toString());
  String serverLogAction(String action) {
    final name = action
        .split('-')
        .where((part) => part.isNotEmpty)
        .map((part) => '${part[0].toUpperCase()}${part.substring(1)}')
        .join();
    return selectedLanguage.messages['logAction$name'] ??
        fallbackLanguage.messages['logAction$name'] ??
        action;
  }

  String serverLogResult(String result) =>
      _text('log${result[0].toUpperCase()}${result.substring(1)}');
  String get emptyManagementList => _text('emptyManagementList');
  String get nextManagementPage => _text('nextManagementPage');
  String get retryManagement => _text('retryManagement');
  String get pluginSettings => _text('pluginSettings');
  String get details => _text('details');
  String get pluginSettingsUnavailable => _text('pluginSettingsUnavailable');
  String get httpsCredential => _text('httpsCredential');
  String get httpsCredentialCheckRecipient =>
      _text('httpsCredentialCheckRecipient');
  String get httpsRequestRecipient => _text('httpsRequestRecipient');
  String get httpsSessionConsent => _text('httpsSessionConsent');
  String get save => _text('save');
  String get uninstallPluginConsent => _text('uninstallPluginConsent');
  String get uninstallPlugin => _text('uninstallPlugin');
  String get requiredPermission => _text('requiredPermission');
  String get optionalPermission => _text('optionalPermission');
  String get revokePluginPermissions => _text('revokePluginPermissions');
  String get pluginCache => _text('pluginCache');
  String get pluginStorage => _text('pluginStorage');
  String get pluginStorageTotal => _text('pluginStorageTotal');
  String get pluginStoragePackage => _text('pluginStoragePackage');
  String get pluginStorageData => _text('pluginStorageData');
  String get pluginStorageUnknown => _text('pluginStorageUnknown');
  String get pluginClearData => _text('pluginClearData');
  String get pluginClearCache => _text('pluginClearCache');
  String pluginConfirmClearData(String id, {required bool server}) =>
      _text(server ? 'serverPluginConfirmClearData' : 'pluginConfirmClearData')
          .replaceAll('{id}', id);
  String get refreshPluginList => _text('refreshPluginList');
  String get pluginListUnavailable => _text('pluginListUnavailable');
  String get pluginRefreshStorage => _text('pluginRefreshStorage');
  String pluginStorageBytes(int bytes) =>
      _text('pluginStorageBytes').replaceAll('{bytes}', '$bytes');

  String storageSize(int bytes) {
    if (bytes < 1024) return pluginStorageBytes(bytes);
    const units = ['KiB', 'MiB', 'GiB', 'TiB', 'PiB'];
    var value = bytes / 1024;
    var unit = 0;
    while (value >= 1024 && unit < units.length - 1) {
      value /= 1024;
      unit++;
    }
    final precision = value < 10 ? 2 : (value < 100 ? 1 : 0);
    final formatted = value.toStringAsFixed(precision);
    final amount = precision == 0
        ? formatted
        : formatted.replaceFirst(RegExp(r'\.?0+$'), '');
    return '$amount ${units[unit]}';
  }

  String pluginLibraryError(String code) {
    if (code.startsWith('gui_permission_state_')) {
      final reason = switch (code) {
        'gui_permission_state_unconfirmed' ||
        'gui_permission_state_unknown' => 'pluginPermissionUnconfirmed',
        'gui_permission_state_invalid' ||
        'gui_permission_state_changed' => 'pluginPermissionChanged',
        'gui_permission_state_missing' => 'pluginPermissionRecordMissing',
        'gui_permission_state_busy' => 'pluginPermissionBusy',
        'gui_permission_state_limit' => 'pluginPermissionLimit',
        _ => 'pluginPermissionUnavailable',
      };
      return '${_text(reason)} ($code)';
    }
    return _text(switch (code) {
      'gui_required_permission_missing' => 'pluginRequiredPermissionMissing',
      'runtime_backend_unavailable' => 'pluginBackendUnavailable',
      'plugin_already_installed' => 'pluginAlreadyInstalled',
      'package_destination_exists' => 'pluginDestinationExists',
      'package_archive_reference_mismatch' => 'pluginArchiveMismatch',
      'package_archive_invalid' => 'pluginArchiveInvalid',
      'invalid_manifest' => 'pluginManifestInvalid',
      'package_archive_too_large' ||
      'gui_package_size' => 'pluginPackageTooLarge',
      'package_resources_missing' => 'pluginResourcesMissing',
      'package_resource_mismatch' => 'pluginResourceMismatch',
      'package_resources_invalid' => 'pluginResourcesInvalid',
      'package_unreadable' ||
      'package_selection_invalid' => 'pluginSourceUnreadable',
      'document_picker_busy' || 'plugin_library_busy' => 'pluginLibraryBusy',
      'document_picker_unavailable' => 'pluginFilePickerUnavailable',
      'gui_channel_failed' ||
      'gui_runtime_stopped' => 'pluginRuntimeInterrupted',
      'plugin_library_response_invalid' => 'pluginCatalogResponseInvalid',
      'plugin_install_failed' => 'pluginInstallFailed',
      'plugin_inspection_failed' => 'pluginInspectionFailed',
      'package_source_invalid' => 'pluginNetworkUrlInvalid',
      'package_release_selection_required' => 'pluginReleaseSelectionRequired',
      'plugin_folder_access_required' => 'pluginFolderAccessRequired',
      'package_release_invalid' => 'githubReleaseInvalid',
      'package_release_asset_missing' => 'githubReleaseAssetMissing',
      'plugin_update_source_changed' ||
      'plugin_update_source_mismatch' => 'pluginUpdateSourceMismatch',
      'package_manifest_protection_failed' => 'pluginManifestProtectionFailed',
      'package_reference_mismatch' => 'pluginPackageMismatch',
      'plugin_update_stale' => 'pluginUpdateStale',
      'plugin_library_selection_unknown' => 'pluginCatalogUnknown',
      'plugin_change_refresh_failed' => 'pluginChangeRefreshFailed',
      'plugin_update_cleanup_failed' => 'pluginUpdateCleanupFailed',
      'plugin_uninstall_cleanup_failed' => 'pluginUninstallCleanupFailed',
      'plugin_storage_unavailable' => 'pluginStorageUnavailable',
      'plugin_storage_invalid' => 'pluginStorageInvalid',
      'plugin_storage_in_use' => 'pluginStorageInUse',
      'plugin_storage_clear_unknown' => 'pluginStorageClearUnknown',
      'account_workspace_unknown' ||
      'account_plugin_call_unknown' => 'pluginWorkspaceUnknown',
      'account_workspace_transport' => 'pluginAccountTransportFailed',
      'account_workspace_unavailable' => 'pluginAccountWorkspaceUnavailable',
      'account_session_expired' ||
      'account_unauthorized' => 'pluginAccountSessionEnded',
      'plugin_library_target' => 'pluginPackageRejected',
      _ => 'pluginLibraryUnavailable',
    });
  }

  String get customThemes => _text('customThemes');
  String get importTheme => _text('importTheme');
  String get themesImported => _text('themesImported');
  String get themesAlreadyImported => _text('themesAlreadyImported');
  String get defaultTheme => _text('defaultTheme');
  String get themeApplied => _text('themeApplied');
  String get removeTheme => _text('removeTheme');
  String get remove => _text('remove');
  String confirmRemoveTheme(String name) =>
      _text('confirmRemoveTheme').replaceFirst('{name}', name);
  String get themeInvalid => _text('themeInvalid');
  String get themeSaveFailed => _text('themeSaveFailed');
  String get themeLoadFailed => _text('themeLoadFailed');
  String get themeCleanupFailed => _text('themeCleanupFailed');
  String get switchAccount => _text('switchAccount');
  String get currentAccount => _text('currentAccount');
  String get removeRecentAccount => _text('removeRecentAccount');
  String get removeRecentAccountDetail => _text('removeRecentAccountDetail');
  String get recentAccountsUnavailable => _text('recentAccountsUnavailable');
  String get recentAccountRemoveFailed => _text('recentAccountRemoveFailed');
  String get importServerForAccount => _text('importServerForAccount');
  String get otherAccount => _text('otherAccount');
  String get signIn => _text('signIn');
  String get account => _text('account');
  String get signOut => _text('signOut');
  String get accountDelete => _text('accountDelete');
  String get accountDeleteConfirm => _text('accountDeleteConfirm');
  String get accountDeleteWarning => _text('accountDeleteWarning');
  String accountDeleteTarget(String account) =>
      _text('accountDeleteTarget').replaceAll('{account}', account);
  String accountDeleteServer(String server) =>
      _text('accountDeleteServer').replaceAll('{server}', server);
  String get user => _text('user');
  String get accountNickname => _text('accountNickname');
  String get accountNicknameHint => _text('accountNicknameHint');
  String get accountNicknameInvalid => _text('accountNicknameInvalid');
  String get serverNetworkPolicy => _text('serverNetworkPolicy');
  String get serverNetworkHint => _text('serverNetworkHint');
  String get serverNetworkAllow => _text('serverNetworkAllow');
  String get serverNetworkDeny => _text('serverNetworkDeny');
  String get serverNetworkUnlimited => _text('serverNetworkUnlimited');
  String get serverNetworkTotal => _text('serverNetworkTotal');
  String get serverNetworkPerIp => _text('serverNetworkPerIp');
  String get serverNetworkScope => _text('serverNetworkScope');
  String get serverNetworkInvalid => _text('serverNetworkInvalid');
  String get serverNetworkChanged => _text('serverNetworkChanged');
  String get serverUserDetails => _text('serverUserDetails');
  String get serverUserId => _text('serverUserId');
  String get serverUserEmail => _text('serverUserEmail');
  String get serverUserDevices => _text('serverUserDevices');
  String serverUserConnectionCount(int count) =>
      _text('serverUserConnectionCount')
          .replaceAll('{count}', count.toString());
  String get serverUserConnections => _text('serverUserConnections');
  String get serverUserNoConnections => _text('serverUserNoConnections');
  String get serverUserUnobserved => _text('serverUserUnobserved');
  String get serverUserSnapshot => _text('serverUserSnapshot');
  String get serverFileLimit => _text('serverFileLimit');
  String get serverFileLimitSwitch => _text('serverFileLimitSwitch');
  String get serverFileLimitHint => _text('serverFileLimitHint');
  String get serverFileUnlimited => _text('serverFileUnlimited');
  String get serverFileMaxSize => _text('serverFileMaxSize');
  String get serverFileSizeInvalid => _text('serverFileSizeInvalid');
  String get serverFileTooLarge => _text('serverFileTooLarge');
  String get serverFilePolicyChanged => _text('serverFilePolicyChanged');
  String get profileModeration => _text('profileModeration');
  String get editNicknameWords => _text('editNicknameWords');
  String get nicknameFilterHint => _text('nicknameFilterHint');
  String get retryModeration => _text('retryModeration');
  String get approveAvatar => _text('approveAvatar');
  String get rejectAvatar => _text('rejectAvatar');
  String avatarFrame(int index) =>
      _text('avatarFrame').replaceAll('{n}', index.toString());
  String selectReviewBatch(int n) =>
      _text('selectReviewBatch').replaceAll('{n}', n.toString());
  String get batchReview => _text('batchReview');
  String reviewSelected(int count) =>
      _text('reviewSelected').replaceAll('{n}', count.toString());
  String reviewPartial(int done, int total) =>
      _text('reviewPartial')
          .replaceAll('{n}', done.toString())
          .replaceAll('{total}', total.toString());
  String get avatarSubmitted => _text('avatarSubmitted');
  String get viewReview => _text('viewReview');
  String get showInput => _text('showInput');
  String get hideInput => _text('hideInput');
  String get serverReplacedCloseFailed => _text('serverReplacedCloseFailed');
  String get replaceServerSession => _text('replaceServerSession');
  String get avatarReviewNotice => _text('avatarReviewNotice');
  String get importWordList => _text('importWordList');
  String get wordImportInvalid => _text('wordImportInvalid');
  String wordImportPartial(int done, int total) =>
      _text('wordImportPartial')
          .replaceAll('{done}', '$done')
          .replaceAll('{total}', '$total');
  String get avatarReview => _text('avatarReview');
  String get avatarReviewHint => _text('avatarReviewHint');
  String get nicknameFilter => _text('nicknameFilter');
  String get nicknameWords => _text('nicknameWords');
  String get nicknameWordsHint => _text('nicknameWordsHint');
  String get avatarReviewQueue => _text('avatarReviewQueue');
  String get avatarReviewEmpty => _text('avatarReviewEmpty');
  String get avatarPending => _text('avatarPending');
  String get avatarRejected => _text('avatarRejected');
  String get avatarWithdrawn => _text('avatarWithdrawn');
  String get nicknameRejected => _text('nicknameRejected');
  String get profileUpdated => _text('profileUpdated');
  String get withdrawProfileRequest => _text('withdrawProfileRequest');
  String profileCooldown(int seconds) =>
      _text('profileCooldown').replaceAll('{seconds}', seconds.toString());
  String get profileModerationChanged => _text('profileModerationChanged');
  String get profileModerationBusy => _text('profileModerationBusy');
  String get nicknameWordsInvalid => _text('nicknameWordsInvalid');
  String get accountNicknameFailed => _text('accountNicknameFailed');
  String get accountChangeAvatar => _text('accountChangeAvatar');
  String get accountCropAvatar => _text('accountCropAvatar');
  String get accountAvatarZoom => _text('accountAvatarZoom');
  String get accountAvatarFailed => _text('accountAvatarFailed');
  String get accountMailbox => _text('accountMailbox');
  String get accountRole => _text('accountRole');
  String get accountOrdinaryRole => _text('accountOrdinaryRole');
  String get accountAdministratorRole => _text('accountAdministratorRole');
  String get serverManagement => _text('serverManagement');
  String get serverNativeUpdate => _text('serverNativeUpdate');
  String serverUpdateAvailable(String version) =>
      _text('serverUpdateAvailable').replaceAll('{version}', version);
  String serverUpdateCurrent(String version) =>
      _text('serverUpdateCurrent').replaceAll('{version}', version);
  String get updateStatusFailed => _text('updateCheckFailed');
  String get serverUpdateRecovery => _text('serverUpdateRecovery');
  String get serverUpdateUnsigned => _text('serverUpdateUnsigned');
  String get serverUpdateInstall => _text('serverUpdateInstall');
  String get serverUpdateConfirm => _text('serverUpdateConfirm');
  String get serverUpdateStopFirst => _text('serverUpdateStopFirst');
  String get serverUpdateInstalling => _text('serverUpdateInstalling');
  String get serverUpdateInstalled => _text('serverUpdateInstalled');
  String get serverUpdateCheckAgain => _text('serverUpdateCheckAgain');
  String get serverUpdateFailed => _text('serverUpdateFailed');
  String get serverMemory => _text('serverMemory');
  String get serverCpu => _text('serverCpu');
  String get builtInServerServices => _text('builtInServerServices');
  String get applicationResourcesUnavailable =>
      _text('applicationResourcesUnavailable');
  String get restartApplicationService => _text('restartApplicationService');
  String get startApplicationService => _text('startApplicationService');
  String get stopApplicationService => _text('stopApplicationService');
  String get applicationServiceRestarted =>
      _text('applicationServiceRestarted');
  String get serverPluginManagement => _text('serverPluginManagement');
  String get serverApplicationPlugin => _text('serverApplicationPlugin');
  String get serverExtensionPlugin => _text('serverExtensionPlugin');
  String get serverPluginChanges => _text('serverPluginChanges');
  String get serverPluginUpdate => _text('serverPluginUpdate');
  String get serverPluginDataRetained => _text('serverPluginDataRetained');
  String get serverPluginsEmpty => _text('serverPluginsEmpty');
  String get serverPluginInventoryUnavailable =>
      _text('serverPluginInventoryUnavailable');
  String get publishServerPlugin => _text('publishServerPlugin');
  String get serverPluginPublished => _text('serverPluginPublished');
  String get serverPluginPlanUnavailable =>
      _text('serverPluginPlanUnavailable');
  String get serverPluginClientBinding => _text('serverPluginClientBinding');
  String get serverPluginClientBindingChange =>
      _text('serverPluginClientBindingChange');
  String get serverPluginClientAction => _text('serverPluginClientAction');
  String get serverPluginPlanHelp => _text('serverPluginPlanHelp');
  String get serverPluginPlanDigest => _text('serverPluginPlanDigest');
  String get serverPluginPlanMismatch => _text('serverPluginPlanMismatch');
  String serverPluginPartial(int completed) =>
      _text('serverPluginPartial').replaceFirst('{count}', '$completed');
  String get serverPluginPlanChanged => _text('serverPluginPlanChanged');
  String get serverPluginStopRequired => _text('serverPluginStopRequired');
  String get operationPlans => _text('operationPlans');
  String get operationAnnouncement => _text('operationAnnouncement');
  String get operationDeliveryHelp => _text('operationDeliveryHelp');
  String get noOperationPlans => _text('noOperationPlans');
  String get editOperation => _text('editOperation');
  String get cancelOperation => _text('cancelOperation');
  String get operationSaved => _text('operationSaved');
  String get operationChanged => _text('operationChanged');
  String get operationLifetime => _text('operationLifetime');
  String get operationOutcome => _text('operationOutcome');
  String get operationFinished => _text('operationFinished');
  String get operationCancelled => _text('operationCancelled');
  String get operationFailed => _text('operationFailed');
  String get errorTitle => _text('errorTitle');
  String errorToastCount(int count) =>
      _text('errorToastCount').replaceFirst('{count}', '$count');
  String errorToastOverflow(int count) =>
      _text('errorToastOverflow').replaceFirst('{count}', '$count');
  String get saveOperation => _text('saveOperation');
  String get noAnnouncement => _text('noAnnouncement');
  String operationDeliveryCount(int seen, int total) =>
      _text('operationDeliveryCount')
          .replaceFirst('{seen}', '$seen')
          .replaceFirst('{total}', '$total');
  String get announcementConfiguration => _text('announcementConfiguration');
  String get announcementFormat => _text('announcementFormat');
  String get announcementDelivery => _text('announcementDelivery');
  String get announcementPreview => _text('announcementPreview');
  String get announcementPublish => _text('announcementPublish');
  String get announcementAudience => _text('announcementAudience');
  String get announcementAllUsers => _text('announcementAllUsers');
  String get announcementSelectedUsers => _text('announcementSelectedUsers');
  String announcementRecipientCount(int count) =>
      _text('announcementRecipientCount').replaceFirst('{count}', '$count');
  String get announcementRecipientUnavailable =>
      _text('announcementRecipientUnavailable');
  String get serverUserManagement => _text('serverUserManagement');
  String get serverUsersUnavailable => _text('serverUsersUnavailable');
  String get serverUsersBusy => _text('serverUsersBusy');
  String get serverUsersEmpty => _text('serverUsersEmpty');
  String get searchServerUsers => _text('searchServerUsers');
  String get searchServerUserInvalid => _text('searchServerUserInvalid');
  String get noMatchingUsers => _text('noMatchingUsers');
  String get loadServerUsers => _text('loadServerUsers');
  String get refreshServerUsers => _text('refreshServerUsers');
  String get moreServerUsers => _text('moreServerUsers');
  String get serverUserEnabled => _text('serverUserEnabled');
  String get serverUserDisabled => _text('serverUserDisabled');
  String get serverUserDeletionPending => _text('serverUserDeletionPending');
  String get serverUserDeleted => _text('serverUserDeleted');
  String get accountManagementTimeout => _text('accountManagementTimeout');
  String get accountManagementFailed => _text('accountManagementFailed');
  String get accountManagementUnknown => _text('accountManagementUnknown');
  String get applicationServiceRunning => _text('applicationServiceRunning');
  String get applicationServiceStopped => _text('applicationServiceStopped');
  String get applicationServiceFailed => _text('applicationServiceFailed');
  String get applicationServiceRecovery => _text('applicationServiceRecovery');
  String get refreshServerStatus => _text('refreshServerStatus');
  String get serverAnnouncement => _text('serverAnnouncement');
  String get pluginNotificationPrompt => _text('pluginNotificationPrompt');
  String get announcementNotificationPrompt =>
      _text('announcementNotificationPrompt');
  String get announcementTitle => _text('announcementTitle');
  String get announcementTitleInvalid => _text('announcementTitleInvalid');
  String get announcementPublishedAt => _text('announcementPublishedAt');
  String get refreshServerAnnouncements => _text('refreshServerAnnouncements');
  String get noVisibleAnnouncements => _text('noVisibleAnnouncements');
  String get announcementReadFailed => _text('announcementReadFailed');
  String get registrationMailDomains => _text('registrationMailDomains');
  String get registrationMailDomainsHelp =>
      _text('registrationMailDomainsHelp');
  String get registrationMailDomainsSaved =>
      _text('registrationMailDomainsSaved');
  String get registrationMailDomainsInvalid =>
      _text('registrationMailDomainsInvalid');
  String get registrationApprovals => _text('registrationApprovals');
  String get registrationApplications => _text('registrationApplications');
  String get registrationNoRequests => _text('registrationNoRequests');
  String get registrationMailTemplate => _text('registrationMailTemplate');
  String get registrationMailSubject => _text('registrationMailSubject');
  String get registrationMailBody => _text('registrationMailBody');
  String get registrationMailCodeHint => _text('registrationMailCodeHint');
  String get registrationMailSubjectInvalid =>
      _text('registrationMailSubjectInvalid');
  String get registrationMailBodyInvalid =>
      _text('registrationMailBodyInvalid');
  String get registrationMailPreview => _text('registrationMailPreview');
  String get registrationMailRestore => _text('registrationMailRestore');
  String get registrationMailReload => _text('registrationMailReload');
  String get registrationMailSaved => _text('registrationMailSaved');
  String get registrationMailChanged => _text('registrationMailChanged');
  String get registrationMailUnknown => _text('registrationMailUnknown');
  String get registrationMailBusy => _text('registrationMailBusy');
  String get registrationNextPage => _text('registrationNextPage');
  String get registrationUnknownDevice => _text('registrationUnknownDevice');
  String get registrationApprove => _text('registrationApprove');
  String get registrationReject => _text('registrationReject');
  String get announcementRules => _text('announcementRules');
  String get createAnnouncementRule => _text('createAnnouncementRule');
  String get listAnnouncementRules => _text('listAnnouncementRules');
  String get removeAnnouncementRule => _text('removeAnnouncementRule');
  String get announcementRulesEmpty => _text('announcementRulesEmpty');
  String get announcementRuleCreated => _text('announcementRuleCreated');
  String get announcementRuleRemoved => _text('announcementRuleRemoved');
  String get announcementRuleLimit => _text('announcementRuleLimit');
  String get announcementRuleBusy => _text('announcementRuleBusy');
  String get announcementRuleMissing => _text('announcementRuleMissing');
  String get announcementImmediate => _text('announcementImmediate');
  String get announcementScheduled => _text('announcementScheduled');
  String get announcementDaily => _text('announcementDaily');
  String get announcementFirstConnection =>
      _text('announcementFirstConnection');
  String get announcementChooseTime => _text('announcementChooseTime');
  String get announcementFuture => _text('announcementFuture');
  String get announcementLocalTimeInvalid =>
      _text('announcementLocalTimeInvalid');
  String get announcementDialog => _text('announcementDialog');
  String get announcementToast => _text('announcementToast');
  String get announcementText => _text('announcementText');
  String announcementTooLong(int bytes) =>
      _text('announcementTooLong').replaceFirst('{bytes}', '$bytes');
  String get serverServiceInterruptsConnections =>
      _text('serverServiceInterruptsConnections');
  String get serverPluginConfirmPublication =>
      _text('serverPluginConfirmPublication');
  Map<String, String> get signInLabels => {
    'title': 'Ekdys',
    'showInput': showInput,
    'hideInput': hideInput,
    'submit': signIn,
    'register': accountRegister,
    'forgotPassword': accountForgotPassword,
    'cancel': cancel,
    'id': accountUserId,
    'password': accountPassword,
    'invalidAccount': _text('accountSignInInvalidId'),
    'invalidPassword': _text('accountSignInInvalidPassword'),
  };
  String get accountProfileRequired => _text('accountProfileRequired');
  String get accountCheckSession => _text('accountCheckSession');
  String get accountSessionVerified => _text('accountSessionVerified');
  String get accountSessionCheckFailed => _text('accountSessionCheckFailed');
  String get pluginEntries => _text('pluginEntries');
  String get pluginInstalled => _text('pluginInstalled');
  String get pluginManagement => _text('pluginManagement');
  String get openWorkspace => _text('openWorkspace');
  String get collapsePluginStatus => _text('collapsePluginStatus');
  String get statusMoveFirst => _text('statusMoveFirst');
  String get statusMoveLast => _text('statusMoveLast');
  String get expandPluginStatus => _text('expandPluginStatus');
  String get signedOut => _text('signedOut');
  String get working => _text('working');
  String get serverNotConfigured => _text('serverNotConfigured');
  String get serverImportToReplace => _text('serverImportToReplace');
  String serverStatusLabel(ServerStatus status) => _text(switch (status) {
    ServerStatus.unconfigured => 'serverNotConfigured',
    ServerStatus.saved => 'serverProfileSaved',
    ServerStatus.restoreFailed => 'serverProfileRestoreFailed',
    ServerStatus.checking => 'serverChecking',
    ServerStatus.checkFailed => 'serverLastCheckFailed',
    ServerStatus.checked => 'serverLastCheckPassed',
  });
  String get signInUnavailable => _text('signInUnavailable');
  String get accountRegister => _text('accountRegister');
  String get accountForgotPassword => _text('accountForgotPassword');
  String get accountChangePassword => _text('accountChangePassword');
  String get accountPasswordChanged => _text('accountPasswordChanged');
  String get accountPasswordRejected => _text('accountPasswordRejected');
  String get accountPasswordChangeUnknown =>
      _text('accountPasswordChangeUnknown');
  String get accountPasswordChangeFailed =>
      _text('accountPasswordChangeFailed');
  String get registrationMailSender => _text('registrationMailSender');
  String get registrationMailSenderAddress =>
      _text('registrationMailSenderAddress');
  String get registrationMailSenderPassword =>
      _text('registrationMailSenderPassword');
  String get registrationMailSenderToken =>
      _text('registrationMailSenderToken');
  String get registrationMailSenderSaved =>
      _text('registrationMailSenderSaved');
  String get registrationMailSenderSaveConfirmed =>
      _text('registrationMailSenderSaveConfirmed');
  String get registrationMailSenderPending =>
      _text('registrationMailSenderPending');
  String get registrationMailSenderHelp => _text('registrationMailSenderHelp');
  String get registrationMailSenderUnavailable =>
      _text('registrationMailSenderUnavailable');
  String get registrationMailSenderChanged =>
      _text('registrationMailSenderChanged');
  String get registrationMailSenderUnknown =>
      _text('registrationMailSenderUnknown');
  String get registrationMailConnectionFailed =>
      _text('registrationMailConnectionFailed');
  String get registrationMailSenderUnverified =>
      _text('registrationMailSenderUnverified');
  String get registrationMailSenderInvalid =>
      _text('registrationMailSenderInvalid');
  Map<String, String> get _newPasswordLabels => {
    'newPassword': _text('accountPasswordNew'),
    'repeatPassword': _text('accountPasswordRepeat'),
    'invalidPassword': _text('accountPasswordStrength'),
    'passwordMismatch': _text('accountPasswordMismatch'),
  };

  Map<String, String> get changePasswordLabels => {
    'title': accountChangePassword,
    'showInput': showInput,
    'hideInput': hideInput,
    'submit': _text('accountPasswordConfirm'),
    'cancel': cancel,
    'currentPassword': _text('accountPasswordCurrent'),
    ..._newPasswordLabels,
  };

  Map<String, String> get accountEmailLabels => {
    'mailbox': _text('accountRegistrationEmail'),
    'registrationCode': _text('accountRegistrationCode'),
    'recoveryCode': _text('accountPasswordRecoveryCode'),
    'send': _text('accountRegistrationSendCode'),
    'sendApplication': _text('accountRegistrationSendApplication'),
    'codeExpires': _text('accountRegistrationCodeExpires'),
    'approvalRetry': _text('accountRegistrationApprovalRetry'),
    'deliveryUnknown': _text('accountRegistrationDeliveryUnknown'),
    'recoveryDelivery': _text('accountPasswordRecoveryInstructions'),
    'verificationRetry': _text('accountRegistrationVerificationRetry'),
    'registrationEnded': _text('accountRegistrationVerificationEnded'),
    'recoveryEnded': _text('accountPasswordRecoveryEnded'),
    'registrationFailed': _text('accountRegistrationFailed'),
    'recoveryFailed': _text('accountPasswordRecoveryFailed'),
    'registrationUnknown': _text('accountRegistrationUnknown'),
    'recoveryUnknown': accountPasswordChangeUnknown,
    'registrationSent': _text('accountRegistrationSent'),
    'created': _text('accountRegistrationCreated'),
    'recovered': accountPasswordChanged,
    'pending-approval': _text('accountRegistrationPending'),
    'waitingApproval': _text('accountRegistrationWaiting'),
    'approved': _text('accountRegistrationApproved'),
    'rejected': _text('accountRegistrationRejected'),
    'not-submitted': _text('accountRegistrationNotSubmitted'),
    'email-unavailable': _text('accountRegistrationEmailUnavailable'),
    'mail-not-configured': _text('accountRegistrationMailNotConfigured'),
    'email-route-unavailable': _text('accountEmailRouteUnavailable'),
    'mailbox-in-use': _text('accountRegistrationMailboxInUse'),
    'invalid': accountInvalidField,
    'confirm': _text('accountPasswordConfirm'),
    ..._newPasswordLabels,
  };

  String get accountForget => _text('accountForget');
  String get accountUserId => _text('account');
  String get accountPassword => _text('accountPassword');
  String get accountInvalidField => _text('accountInvalidField');
  String get accountSignInFailed => _text('accountSignInFailed');
  String get accountSignOutUnconfirmed => _text('accountSignOutUnconfirmed');
  String get accountSessionSigningRequired =>
      _text('accountSessionSigningRequired');
  String get accountSessionStorageUnavailable =>
      _text('accountSessionStorageUnavailable');
  String get accountUpgradeTitle => _text('accountUpgradeTitle');
  String get accountUpgradeMessage => _text('accountUpgradeMessage');
  String get accountUpgradeLater => _text('accountUpgradeLater');
  String get accountUpgradeContinue => _text('accountUpgradeContinue');
  String get accountUpgradeComplete => _text('accountUpgradeComplete');
  String get accountUpgradeImportHint => _text('accountUpgradeImportHint');
  String get serverLoginProfileExport => _text('serverLoginProfileExport');
  String get serverLoginProfileExported => _text('serverLoginProfileExported');
  String get serverLoginProfileExportFailed =>
      _text('serverLoginProfileExportFailed');
}
