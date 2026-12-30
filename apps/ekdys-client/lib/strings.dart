import 'package:flutter/widgets.dart';

import 'bridge/account_connection.dart';
import 'bridge/cli_connection.dart';
import 'bridge/plugin_metadata.dart' show backgroundRunPermission, isPluginName;
import 'bridge/plugin_progress.dart';
import 'display_text.dart';
import 'l10n/locale.dart';
import 'l10n/messages.g.dart';
import 'shortcuts.dart';
import 'updates/client_updates.dart';

export 'l10n/messages.g.dart' show ClientLanguage, clientLanguages;

/// Host vocabulary only. The matched system tag can be more specific than
/// the host's translation, so plugins can still select a regional variant.
final class ClientStrings extends ClientMessages {
  const ClientStrings(super.selectedLanguage) : _requestedTag = null;
  const ClientStrings._matched(super.selectedLanguage, this._requestedTag);
  final String? _requestedTag;
  String managementFailure(Object error, {String? fallback}) => switch (error) {
    AccountFailure(code: 'management_rate_limited', retryAfter: final wait?) =>
      accountManagementRateLimited(
        (wait.inMilliseconds - 1) ~/ Duration.millisecondsPerSecond + 1,
      ),
    AccountFailure(code: 'account_management_timeout') =>
      accountManagementTimeout,
    _ => fallback ?? accountManagementFailed,
  };

  String get localeTag => _requestedTag ?? selectedLanguage.tag;

  factory ClientStrings.resolve(Locale locale) =>
      ClientStrings.preferred([locale]);

  factory ClientStrings.preferred(Iterable<Locale> locales) {
    for (final locale in locales) {
      final tag = locale.toLanguageTag();
      final language = matchLocale(tag, clientLanguagesByTag);
      if (language != null) return ClientStrings._matched(language, tag);
    }
    return const ClientStrings(fallbackLanguage);
  }

  factory ClientStrings.system() => ClientStrings.preferred(
    WidgetsBinding.instance.platformDispatcher.locales,
  );

  static final supportedLocales = List<Locale>.unmodifiable(
    clientLanguages.map((language) => language.locale),
  );

  String get cliVersion => 'ekdys-cli';

  String reviewLines(int start, int end) => start == end
      ? reviewLine(start)
      : reviewLinesLabel(start: start, end: end);

  String reviewError(String code) => switch (code) {
    'mismatch' => reviewMismatch,
    'changed' => reviewChanged,
    'exists' => reviewCopyExists,
    'unknown' => reviewUnknown,
    'format' => reviewFormat,
    _ => reviewUnavailable,
  };

  String runtimeStatus(RuntimeStatus status) => switch (status) {
    RuntimeStatus.ready => runtimeReady,
    RuntimeStatus.disconnected => runtimeDisconnected,
    RuntimeStatus.connecting => runtimeConnecting,
    RuntimeStatus.failed => runtimeFailed,
    RuntimeStatus.unavailable => runtimeUnavailable,
  };

  String serverPluginUpdateReady(String version) =>
      serverPluginUpdateReadyLabel(displayVersion(version));

  String permissionDuration(int seconds) => permissionDurationLabel(
    seconds % 60 == 0
        ? permissionMinutes(seconds ~/ 60)
        : permissionSeconds(seconds),
  );

  static final _operationName = RegExp(r'^[a-z][a-z0-9-]{0,31}$');

  String permissionScope(String scope) {
    final target = switch (scope.split('/')) {
      ['self'] => permissionScopeSelf,
      [final app, 'main']
          when app.startsWith('app:') && isPluginName(app.substring(4)) =>
        permissionScopeApp(app.substring(4)),
      [final app, final api, '1', final operation]
          when app.startsWith('api:') &&
              isPluginName(app.substring(4)) &&
              _operationName.hasMatch(api) &&
              _operationName.hasMatch(operation) =>
        permissionScopeApi(
          app: app.substring(4),
          api: api,
          version: '1',
          operation: operation,
        ),
      _ => scope,
    };
    return permissionScopeLabel(target);
  }

  ({String name, String description}) permissionText(String capability) =>
      switch (capability) {
        'client.account.invoke' => (
          name: permissionClientAccountInvoke,
          description: permissionClientAccountInvokeDescription,
        ),
        backgroundRunPermission => (
          name: permissionClientBackgroundRun,
          description: permissionClientBackgroundRunDescription,
        ),
        'client.bluetooth.scan' => (
          name: permissionClientBluetoothScan,
          description: permissionClientBluetoothScanDescription,
        ),
        'client.camera.capture' => (
          name: permissionClientCameraCapture,
          description: permissionClientCameraCaptureDescription,
        ),
        'client.clipboard.read' => (
          name: permissionClientClipboardRead,
          description: permissionClientClipboardReadDescription,
        ),
        'client.clipboard.write' => (
          name: permissionClientClipboardWrite,
          description: permissionClientClipboardWriteDescription,
        ),
        'client.file.read' => (
          name: permissionClientFileRead,
          description: permissionClientFileReadDescription,
        ),
        'client.haptics.pulse' => (
          name: permissionClientHapticsPulse,
          description: permissionClientHapticsPulseDescription,
        ),
        'client.https.request' => (
          name: permissionClientHttpsRequest,
          description: permissionClientHttpsRequestDescription,
        ),
        'client.location.approximate' => (
          name: permissionClientLocationApproximate,
          description: permissionClientLocationApproximateDescription,
        ),
        'client.microphone.record' => (
          name: permissionClientMicrophoneRecord,
          description: permissionClientMicrophoneRecordDescription,
        ),
        'client.nfc.read' => (
          name: permissionClientNfcRead,
          description: permissionClientNfcReadDescription,
        ),
        'client.notification.show' => (
          name: permissionClientNotificationShow,
          description: permissionClientNotificationShowDescription,
        ),
        'client.peer.connect' => (
          name: permissionClientPeerConnect,
          description: permissionClientPeerConnectDescription,
        ),
        'client.peer.listen' => (
          name: permissionClientPeerListen,
          description: permissionClientPeerListenDescription,
        ),
        'host.app.handle' => (
          name: permissionHostAppHandle,
          description: permissionHostAppHandleDescription,
        ),
        'host.app.invoke' => (
          name: permissionHostAppInvoke,
          description: permissionHostAppInvokeDescription,
        ),
        'host.echo' => (
          name: permissionHostEcho,
          description: permissionHostEchoDescription,
        ),
        'host.event.read' => (
          name: permissionHostEventRead,
          description: permissionHostEventReadDescription,
        ),
        'host.event.subscribe' => (
          name: permissionHostEventSubscribe,
          description: permissionHostEventSubscribeDescription,
        ),
        'host.media.decode' => (
          name: permissionHostMediaDecode,
          description: permissionHostMediaDecodeDescription,
        ),
        'host.record.read' => (
          name: permissionHostRecordRead,
          description: permissionHostRecordReadDescription,
        ),
        'host.record.write' => (
          name: permissionHostRecordWrite,
          description: permissionHostRecordWriteDescription,
        ),
        'host.status' => (
          name: permissionHostStatus,
          description: permissionHostStatusDescription,
        ),
        'host.storage.read' => (
          name: permissionHostStorageRead,
          description: permissionHostStorageReadDescription,
        ),
        'host.storage.write' => (
          name: permissionHostStorageWrite,
          description: permissionHostStorageWriteDescription,
        ),
        _ => (
          name: permissionUnknown(capability),
          description: permissionUnknownDescription,
        ),
      };

  String pluginActionError(String code) => switch (code) {
    'account_workspace_unknown' ||
    'account_plugin_call_unknown' => pluginWorkspaceUnknown,
    'account_workspace_transport' => pluginAccountTransportFailed,
    'account_workspace_unavailable' => pluginAccountWorkspaceUnavailable,
    'account_session_expired' ||
    'account_unauthorized' => pluginAccountSessionEnded,
    'device_cleanup_unconfirmed' => deviceCleanupUnconfirmed,
    'device_os_denied' => deviceSystemDenied,
    'device_unavailable' => deviceUnavailable,
    'device_write_unknown' => deviceWriteUnknown,
    'device_notification_unknown' => deviceNotificationUnknown,
    'device_permission_denied' => devicePermissionDenied,
    'device_request_expired' || 'device_request_stale' => deviceRequestExpired,
    'device_result_invalid' || 'device_text_too_large' => deviceResultInvalid,
    _ => pluginActionRejected,
  };

  String attachmentTransferSpeed(int bytes) =>
      attachmentTransferSpeedLabel(storageSize(bytes));

  String updateStatus(UpdateStatus status, String? version) => switch (status) {
    UpdateStatus.idle => '',
    UpdateStatus.checking => checkingUpdates,
    UpdateStatus.unavailable => noClientRelease,
    UpdateStatus.current => clientUpToDate,
    UpdateStatus.available => '$updateAvailable ${displayVersion(version)}',
    UpdateStatus.failed => updateCheckFailed,
  };

  String commandLabel(ClientCommand command) => switch (command) {
    ClientCommand.plugins => plugins,
    ClientCommand.workspace => workspace,
    ClientCommand.settings => settings,
    ClientCommand.account => user,
    ClientCommand.toggleNavigation => toggleNavigation,
  };

  String pluginProgressLabel(PluginStage stage) => switch (stage) {
    PluginStage.checking => pluginProgressChecking,
    PluginStage.reading => pluginProgressReading,
    PluginStage.manifest => pluginProgressManifest,
    PluginStage.source => pluginProgressSource,
    PluginStage.resources => pluginProgressResources,
    PluginStage.archive => pluginProgressArchive,
    PluginStage.verifying => pluginProgressVerifying,
    PluginStage.installing => pluginProgressInstalling,
    PluginStage.starting => pluginProgressStarting,
    PluginStage.opening => pluginProgressOpening,
    PluginStage.reviewing => pluginProgressReviewing,
    PluginStage.stopping => pluginProgressStopping,
  };

  String pluginUpdateVersion(String version, String tag) =>
      pluginUpdateVersionLabel(version: displayVersion(version), tag: tag);

  String serverLogAction(String action) => switch (action) {
    'announcement' => logActionAnnouncement,
    'apply-native-update' => logActionApplyNativeUpdate,
    'approve' => logActionApprove,
    'cancel' => logActionCancel,
    'check-native-update' => logActionCheckNativeUpdate,
    'clear-cache' => logActionClearCache,
    'clear-logs' => logActionClearLogs,
    'configure' => logActionConfigure,
    'configure-plugin' => logActionConfigurePlugin,
    'create' => logActionCreate,
    'decide' => logActionDecide,
    'delete-data' => logActionDeleteData,
    'file-transfer-policy' => logActionFileTransferPolicy,
    'runtime-policy' => serverRuntimePolicy,
    'listener-close' => logActionListenerClose,
    'maintenance' => logActionMaintenance,
    'management-transport' => logActionManagementTransport,
    'network-policy' => logActionNetworkPolicy,
    'open-storage' => logActionOpenStorage,
    'participant' => logActionParticipant,
    'plugin' => logActionPlugin,
    'plugin-storage' => logActionPluginStorage,
    'profile-moderation' => logActionProfileModeration,
    'publish-configuration' => logActionPublishConfiguration,
    'publish-packages' => logActionPublishPackages,
    'registration' => logActionRegistration,
    'reject' => logActionReject,
    'remove' => logActionRemove,
    'require' => logActionRequire,
    'restart' => logActionRestart,
    'review-plugin' => logActionReviewPlugin,
    'save' => logActionSave,
    'select-plan' => logActionSelectPlan,
    'service-close' => logActionServiceClose,
    'service-exit' => logActionServiceExit,
    'set' => logActionSet,
    'set-mail-domains' => logActionSetMailDomains,
    'set-mail-sender' => logActionSetMailSender,
    'set-mail-template' => logActionSetMailTemplate,
    'start' => logActionStart,
    'status' => logActionStatus,
    'stop' => logActionStop,
    'supervisor-start' => logActionSupervisorStart,
    'supervisor-stop' => logActionSupervisorStop,
    'user-details' => logActionUserDetails,
    'users' => logActionUsers,
    _ => action,
  };

  String serverLogResult(String result) => switch (result) {
    'completed' => logCompleted,
    'failed' => logFailed,
    'partial' => logPartial,
    'rejected' => logRejected,
    _ => result,
  };

  String pluginConfirmClearData(String id, {required bool server}) => server
      ? serverPluginConfirmClearData(id)
      : pluginConfirmClearDataLabel(id);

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
        'gui_permission_state_unknown' => pluginPermissionUnconfirmed,
        'gui_permission_state_invalid' ||
        'gui_permission_state_changed' => pluginPermissionChanged,
        'gui_permission_state_missing' => pluginPermissionRecordMissing,
        'gui_permission_state_busy' => pluginPermissionBusy,
        'gui_permission_state_limit' => pluginPermissionLimit,
        _ => pluginPermissionUnavailable,
      };
      return '$reason ($code)';
    }
    return switch (code) {
      'gui_required_permission_missing' => pluginRequiredPermissionMissing,
      'runtime_backend_unavailable' => pluginBackendUnavailable,
      'plugin_already_installed' => pluginAlreadyInstalled,
      'package_destination_exists' => pluginDestinationExists,
      'package_archive_reference_mismatch' => pluginArchiveMismatch,
      'package_archive_invalid' => pluginArchiveInvalid,
      'invalid_manifest' => pluginManifestInvalid,
      'package_disk_full' => pluginDiskFull,
      'package_storage_unavailable' => pluginStorageUnavailable,
      'package_publication_cleanup_failed' ||
      'plugin_library_cleanup_failed' => pluginCleanupFailed,
      'package_length_invalid' ||
      'package_archive_too_large' ||
      'gui_package_size' => pluginPackageTooLarge,
      'package_resources_missing' => pluginResourcesMissing,
      'package_resource_mismatch' => pluginResourceMismatch,
      'package_resources_invalid' => pluginResourcesInvalid,
      'package_unreadable' ||
      'package_selection_invalid' => pluginSourceUnreadable,
      'document_picker_busy' || 'plugin_library_busy' => pluginLibraryBusy,
      'document_picker_unavailable' => pluginFilePickerUnavailable,
      'gui_channel_failed' || 'gui_runtime_stopped' => pluginRuntimeInterrupted,
      'plugin_library_response_invalid' => pluginCatalogResponseInvalid,
      'plugin_install_failed' => pluginInstallFailed,
      'plugin_inspection_failed' => pluginInspectionFailed,
      'package_source_invalid' => pluginNetworkUrlInvalid,
      'package_release_selection_required' => pluginReleaseSelectionRequired,
      'plugin_folder_access_required' => pluginFolderAccessRequired,
      'package_release_invalid' => githubReleaseInvalid,
      'package_release_asset_missing' => githubReleaseAssetMissing,
      'plugin_update_source_changed' ||
      'plugin_update_source_mismatch' => pluginUpdateSourceMismatch,
      'package_manifest_protection_failed' => pluginManifestProtectionFailed,
      'package_reference_mismatch' => pluginPackageMismatch,
      'plugin_update_stale' => pluginUpdateStale,
      'plugin_library_selection_unknown' => pluginCatalogUnknown,
      'plugin_change_refresh_failed' => pluginChangeRefreshFailed,
      'plugin_update_cleanup_failed' => pluginUpdateCleanupFailed,
      'plugin_uninstall_cleanup_failed' => pluginUninstallCleanupFailed,
      'plugin_storage_unavailable' => pluginStorageUnavailable,
      'plugin_storage_invalid' => pluginStorageInvalid,
      'plugin_storage_in_use' => pluginStorageInUse,
      'plugin_storage_clear_unknown' => pluginStorageClearUnknown,
      'account_workspace_unknown' ||
      'account_plugin_call_unknown' => pluginWorkspaceUnknown,
      'account_workspace_transport' => pluginAccountTransportFailed,
      'account_workspace_unavailable' => pluginAccountWorkspaceUnavailable,
      'account_session_expired' ||
      'account_unauthorized' => pluginAccountSessionEnded,
      'plugin_library_target' => pluginPackageRejected,
      _ => pluginLibraryUnavailable,
    };
  }

  String serverStatusLabel(ServerStatus status) => switch (status) {
    ServerStatus.unconfigured => serverNotConfigured,
    ServerStatus.saved => serverProfileSaved,
    ServerStatus.restoreFailed => serverProfileRestoreFailed,
    ServerStatus.checking => serverChecking,
    ServerStatus.checkFailed => serverLastCheckFailed,
    ServerStatus.checked => serverLastCheckPassed,
  };

  Map<String, String> get signInLabels => {
    'title': 'Ekdys',
    'showInput': showInput,
    'hideInput': hideInput,
    'submit': signIn,
    'register': accountRegister,
    'forgotPassword': accountForgotPassword,
    'cancel': cancel,
    'id': account,
    'password': accountPassword,
    'invalidAccount': accountSignInInvalidId,
    'invalidPassword': accountSignInInvalidPassword,
  };

  Map<String, String> get _newPasswordLabels => {
    'newPassword': accountPasswordNew,
    'repeatPassword': accountPasswordRepeat,
    'invalidPassword': accountPasswordStrength,
    'passwordMismatch': accountPasswordMismatch,
  };

  Map<String, String> get changePasswordLabels => {
    'title': accountChangePassword,
    'showInput': showInput,
    'hideInput': hideInput,
    'submit': accountPasswordConfirm,
    'cancel': cancel,
    'currentPassword': accountPasswordCurrent,
    ..._newPasswordLabels,
  };

  Map<String, String> get accountEmailLabels => {
    'mailbox': accountRegistrationEmail,
    'registrationCode': accountRegistrationCode,
    'recoveryCode': accountPasswordRecoveryCode,
    'send': accountRegistrationSendCode,
    'sendApplication': accountRegistrationSendApplication,
    'codeExpires': accountRegistrationCodeExpires('{time}'),
    'approvalRetry': accountRegistrationApprovalRetry,
    'deliveryUnknown': accountRegistrationDeliveryUnknown,
    'recoveryDelivery': accountPasswordRecoveryInstructions,
    'verificationRetry': accountRegistrationVerificationRetry,
    'registrationEnded': accountRegistrationVerificationEnded,
    'recoveryEnded': accountPasswordRecoveryEnded,
    'registrationFailed': accountRegistrationFailed,
    'recoveryFailed': accountPasswordRecoveryFailed,
    'registrationUnknown': accountRegistrationUnknown,
    'recoveryUnknown': accountPasswordChangeUnknown,
    'registrationSent': accountRegistrationSent,
    'created': accountRegistrationCreated,
    'recovered': accountPasswordChanged,
    'pending-approval': accountRegistrationPending,
    'waitingApproval': accountRegistrationWaiting,
    'approved': accountRegistrationApproved,
    'rejected': accountRegistrationRejected,
    'not-submitted': accountRegistrationNotSubmitted,
    'email-unavailable': accountRegistrationEmailUnavailable,
    'mail-not-configured': accountRegistrationMailNotConfigured,
    'email-route-unavailable': accountEmailRouteUnavailable,
    'mailbox-in-use': accountRegistrationMailboxInUse,
    'invalid': accountInvalidField,
    'confirm': accountPasswordConfirm,
    ..._newPasswordLabels,
  };
}
