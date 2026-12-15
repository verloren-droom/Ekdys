import '../../bridge/account_connection.dart';
import '../../bridge/cli_connection.dart';

import 'package:flutter/services.dart';
import 'package:material_ui/material_ui.dart';

import '../../bridge/plugin_metadata.dart';
import '../../bridge/plugin_progress.dart';
import '../../bridge/server_announcement.dart';
import '../../bridge/server_plugin_selection.dart';
import '../../display_text.dart';
import '../../navigation/client_page.dart';
import '../../navigation/navigation_badge.dart';
import '../../strings.dart';
import '../client_menu_item.dart';
import '../client_notice.dart';
import '../navigation/navigation_badge.dart';
import '../navigation/navigation_entry.dart';
import '../page_layout.dart';
import '../plugins/plugin_about_dialog.dart';
import '../plugins/plugin_consent_dialog.dart';
import '../plugins/plugin_list_card.dart';
import '../plugins/plugin_package_dialogs.dart';
import '../plugins/plugin_progress_indicator.dart';
import '../search_input.dart';
import 'announcement_editor.dart';
import 'announcement_surface.dart';
import 'server_maintenance.dart';
import 'server_file_transfer.dart';
import 'server_network_policy.dart';
import 'server_native_update.dart';
import 'server_plugin_administration.dart';
import 'server_registration_panel.dart';
import 'server_user_list.dart';

typedef AdministrationTarget = ({ServerPluginPackage package, int generation});

AdministrationTarget? administrationTarget(AccountConnection connection) {
  if (!connection.administrator) return null;
  final status = connection.management?.status;
  if (status case {
    'state': 'ready',
    'generation': final int generation,
    'plugins': {
      'application': {
        'id': final String id,
        'state': 'enabled',
        'administration': true,
      },
    },
    'packageSelection': final Object selection,
  }) {
    final package = ServerPluginSelection.parse(selection).application;
    if (package != null && package.id == id) {
      return (package: package, generation: generation);
    }
  }
  return null;
}

enum _PluginAction {
  about,
  checkUpdate,
  storage,
  permissions,
  settings,
  plan,
  uninstall,
}

class ServerManagementPanel extends StatefulWidget {
  const ServerManagementPanel({
    super.key,
    required this.connection,
    required this.strings,
    required this.page,
    required this.onOpen,
    this.pluginLabel,
  });

  final AccountConnection connection;
  final ClientStrings strings;
  final ClientPage page;
  final ValueChanged<ClientPage> onOpen;
  final String? Function(String id)? pluginLabel;

  @override
  State<ServerManagementPanel> createState() => _ServerManagementPanelState();
}

class _ServerManagementPanelState extends State<ServerManagementPanel> {
  String? _notice;
  List<AnnouncementRule>? _rules;
  bool _editing = false;
  String _publicationDigest = '';
  String _pluginQuery = '';
  final _logos = <String, Uint8List?>{};
  int? _logoSession;

  @override
  void initState() {
    super.initState();
    if (widget.page == ClientPage.serverManagement ||
        widget.page == ClientPage.serverPlugins ||
        widget.page == ClientPage.serverLogs) {
      WidgetsBinding.instance.addPostFrameCallback((_) {
        if (mounted) _service();
      });
    }
  }

  Future<void> _loadLogos(AccountConnection connection, Map status) async {
    final session = connection.session;
    if (_logoSession != session) _logos.clear();
    _logoSession = session;
    final generation = status['generation'];
    if (generation is! int || generation <= 0) return;
    final selected = <String, (ServerPluginRole, ServerPluginPackage)>{};
    for (final raw in [status['packageSelection'], status['packageTarget']]) {
      if (raw == null) continue;
      final packages = ServerPluginSelection.parse(raw);
      for (final role in ServerPluginRole.values) {
        final package = packages[role];
        if (package != null && package.hasLogo) {
          selected[package.sha256] = (role, package);
        }
      }
    }
    _logos.removeWhere((key, _) => !selected.containsKey(key));
    for (final (role, package) in selected.values) {
      if (!mounted ||
          widget.page != ClientPage.serverPlugins ||
          connection.session != session ||
          connection.management?.status['generation'] != generation) {
        return;
      }
      if (_logos.containsKey(package.sha256)) continue;
      final bytes = await connection.management?.pluginLogo(
        role,
        package,
        generation,
      );
      if (!mounted ||
          connection.session != session ||
          connection.management?.status['generation'] != generation) {
        return;
      }
      setState(() => _logos[package.sha256] = bytes);
    }
  }

  Future<void> _run(
    Future<void> Function(ServerManagement) work, {
    bool refresh = false,
  }) async {
    final management = widget.connection.management;
    if (management == null || widget.connection.busy) return;
    setState(() => _notice = null);
    try {
      await work(management);
    } catch (error) {
      if (!mounted || widget.connection.management != management) return;
      final s = widget.strings;
      final message = switch (error) {
        PlatformException(code: 'account_connection_failed') =>
          s.registrationMailConnectionFailed,
        PlatformException(code: 'account_management_timeout') =>
          s.accountManagementTimeout,
        PlatformException(code: 'account_management_unknown') =>
          s.accountManagementUnknown,
        PlatformException(code: 'announcement_schedule_elapsed') =>
          s.announcementFuture,
        PlatformException(code: 'announcement_capacity') =>
          s.announcementRuleLimit,
        PlatformException(code: 'announcement_busy') => s.announcementRuleBusy,
        PlatformException(code: 'announcement_missing') =>
          s.announcementRuleMissing,
        PlatformException(
          code: 'maintenance_changed' || 'maintenance_rule_in_use',
        ) =>
          s.operationChanged,
        PlatformException(code: 'announcement_recipient_unavailable') =>
          s.announcementRecipientUnavailable,
        PlatformException(
          code: 'management_plan_unavailable' ||
              'management_plan_mismatch' ||
              'management_stop_required',
        ) =>
          s.serverPluginPlanChanged,
        _ => s.accountManagementFailed,
      };
      await showClientError(
        context,
        s,
        message,
        presentation: refresh
            ? ErrorPresentation.timedToast
            : ErrorPresentation.dialog,
      );
    }
  }

  Future<void> _announcement(Map<String, Object?> command) =>
      _run((management) async {
        final result = await management.manageAnnouncements(command);
        if (!mounted ||
            widget.connection.management != management ||
            result == null) {
          return;
        }
        final listed = result['state'] == 'listed';
        final rules = listed ? parseAnnouncementRules(result['rules']) : null;
        setState(() {
          if (listed) {
            _rules = rules;
          } else if (result['state'] == 'created') {
            _editing = false;
            _rules = null;
            _notice = widget.strings.announcementRuleCreated;
          } else {
            _rules = _rules?.where((rule) => rule.id != result['id']).toList();
            _notice = widget.strings.announcementRuleRemoved;
          }
        });
      });

  Future<bool> _confirm(
    ServerManagement management,
    String title,
    String description,
    Object action, {
    String? publication,
    Widget? details,
    bool destructive = false,
  }) async {
    final connection = widget.connection;
    final s = widget.strings;
    final status = management.status;
    final accepted = await confirmServerOperation(
      context,
      connection,
      s,
      title,
      description,
      details: details,
      destructive: destructive,
    );
    if (!mounted ||
        accepted == null ||
        connection.management != management ||
        connection.busy ||
        status['generation'] != management.status['generation'] ||
        (publication != null &&
            publication != management.status['packagePublication'])) {
      return false;
    }
    final draft = accepted.notice;
    if (draft == null) return true;
    try {
      final receipt = await management.manageMaintenance({
        'operation': 'save',
        'previous': null,
        'generation': status['generation'],
        'action': action,
        'notice': draft,
      });
      if (mounted && connection.management == management) {
        if (receipt == null) {
          await showClientError(context, s, s.operationChanged);
        } else {
          setState(() {
            _notice = s.operationSaved;
            if (publication != null) _publicationDigest = '';
          });
        }
      }
    } catch (error) {
      if (mounted && connection.management == management) {
        await showClientError(context, s, maintenanceError(s, error));
      }
    }
    return false;
  }

  Future<void> _service([
    ServerManagementAction action = ServerManagementAction.status,
  ]) => _run((management) async {
    final s = widget.strings;
    final confirmation = switch (action) {
      ServerManagementAction.restart => (
        s.restartApplicationService,
        s.serverServiceInterruptsConnections,
      ),
      ServerManagementAction.stop => (
        s.stopApplicationService,
        s.serverServiceInterruptsConnections,
      ),
      ServerManagementAction.start => (
        s.startApplicationService,
        s.applicationServiceStopped,
      ),
      ServerManagementAction.status => null,
    };
    if (confirmation case (final title, final description)) {
      if (!await _confirm(management, title, description, action.name)) return;
    }
    final result = await management.service(action);
    if (!mounted ||
        widget.connection.management != management ||
        result == null) {
      return;
    }
    setState(() {
      _notice = switch (action) {
        ServerManagementAction.status => null,
        ServerManagementAction.restart => s.applicationServiceRestarted,
        ServerManagementAction.start => s.applicationServiceRunning,
        ServerManagementAction.stop => s.applicationServiceStopped,
      };
    });
    if (widget.page == ClientPage.serverPlugins) {
      await _loadLogos(widget.connection, result);
    }
  }, refresh: action == ServerManagementAction.status);

  Future<void> _publish({
    required String publication,
    required String? publicationTitle,
    required Widget publicationDetails,
    required bool destructive,
  }) => _run((management) async {
    final s = widget.strings;
    final description = management.status['state'] == 'ready'
        ? s.serverPluginStopRequired
        : s.serverPluginConfirmPublication;
    if (publication != management.status['packagePublication'] ||
        !await _confirm(
          management,
          publicationTitle ?? s.publishServerPlugin,
          description,
          packagePublication(publication),
          publication: publication,
          details: publicationDetails,
          destructive: destructive,
        )) {
      return;
    }
    final result = await management.publishPackages(publication);
    if (!mounted ||
        widget.connection.management != management ||
        result == null) {
      return;
    }
    setState(() {
      _notice = s.serverPluginPublished;
      _publicationDigest = '';
    });
    if (widget.page == ClientPage.serverPlugins) {
      await _loadLogos(widget.connection, result);
    }
  });

  Widget _administration(AdministrationTarget target) {
    final connection = widget.connection;
    final session = connection.session;
    final strings = widget.strings;
    return ServerPluginAdministration(
      key: ValueKey((session, target, strings.selectedLanguage.locale)),
      current: () =>
          connection.session == session &&
          administrationTarget(connection) == target,
      command: (command) async => connection.management?.pluginCommand(
        plugin: target.package.id,
        command: command,
      ),
      busy: connection.busy,
      allowImport: true,
      strings: strings,
      showDetails: widget.page == ClientPage.serverPluginDetails,
      onOpenDetails: () => widget.onOpen(ClientPage.serverPluginDetails),
    );
  }

  @override
  Widget build(BuildContext context) {
    final connection = widget.connection;
    final s = widget.strings;
    return ListenableBuilder(
      listenable: connection,
      builder: (context, _) {
        final management = connection.management?.status;
        if (!connection.administrator || management == null) {
          return Center(child: Text(s.signedOut));
        }
        final busy = connection.busy;
        final approvals = management['registrationApprovals'] == true;
        return PageBody(
          maxWidth: 900,
          child: Column(
            key: const ValueKey('server-management-page'),
            crossAxisAlignment: CrossAxisAlignment.stretch,
            spacing: 16,
            children: [
              if (busy && _pluginPermissionStage == null)
                const LinearProgressIndicator(),
              if (_notice case final notice?) _feedback(context, notice),
              ...switch (widget.page) {
                ClientPage.serverManagement => [
                  _status(context, management, busy),
                  if (management['nativeUpdate'] == true)
                    ServerNativeUpdatePanel(account: connection, strings: s),
                  Card(
                    child: Column(
                      children: [
                        ListTile(
                          title: Text(
                            s.builtInServerServices,
                            style: Theme.of(context).textTheme.titleMedium,
                          ),
                          dense: true,
                        ),
                        _destination(
                          ClientPage.serverUsers,
                          Icons.groups_outlined,
                          busy,
                        ),
                        if (management['userDirectory'] == true)
                          ListTile(
                            leading: const Icon(Icons.shield_outlined),
                            title: Text(s.serverNetworkPolicy),
                            trailing: const Icon(Icons.chevron_right),
                            onTap: busy
                                ? null
                                : () => editServerNetworkPolicy(
                                    context,
                                    connection,
                                    s,
                                  ),
                          ),
                        if (management['userDirectory'] == true)
                          ListTile(
                            leading: const Icon(Icons.swap_vert),
                            title: Text(s.serverFileLimit),
                            trailing: const Icon(Icons.chevron_right),
                            onTap: busy
                                ? null
                                : () => editServerFileLimit(
                                    context,
                                    connection,
                                    s,
                                  ),
                          ),
                        if (management['maintenancePending'] is bool)
                          ListTile(
                            key: const ValueKey('open-serverMaintenance'),
                            leading: const Icon(Icons.event_note_outlined),
                            title: Text(s.operationPlans),
                            trailing: NavigationBadgeIcon(
                              badge: NavigationBadge(
                                count: management['maintenancePending'] == true
                                    ? 1
                                    : 0,
                              ),
                              child: const Icon(Icons.chevron_right),
                            ),
                            onTap: busy
                                ? null
                                : () => widget.onOpen(
                                    ClientPage.serverMaintenance,
                                  ),
                          ),
                        if (management['announcements'] == true)
                          _destination(
                            ClientPage.serverAnnouncements,
                            Icons.campaign_outlined,
                            busy,
                          ),
                      ],
                    ),
                  ),
                  Card(
                    child: _destination(
                      ClientPage.serverPlugins,
                      Icons.extension_outlined,
                      busy,
                    ),
                  ),
                ],
                ClientPage.serverLogs => [_logs(context, management, busy)],
                ClientPage.serverUsers => [
                  if (approvals)
                    Card(
                      child: _destination(
                        ClientPage.serverRegistration,
                        Icons.how_to_reg_outlined,
                        busy,
                      ),
                    ),
                  PageSection(
                    child: management['userDirectory'] == true
                        ? ServerUserList(connection: connection, strings: s)
                        : Text(s.serverUsersUnavailable),
                  ),
                ],
                ClientPage.serverRegistration ||
                ClientPage.registrationMailTemplate ||
                ClientPage.registrationApplications when approvals => [
                  RegistrationApprovals(
                    connection: connection,
                    strings: s,
                    page: widget.page,
                    onOpen: widget.onOpen,
                  ),
                ],
                ClientPage.serverMaintenance => [
                  ServerMaintenancePanel(account: connection, strings: s),
                ],
                ClientPage.serverPlugins => [
                  _plugins(context, management, busy),
                ],
                ClientPage.serverPluginSettings ||
                ClientPage.serverPluginDetails => [
                  if (administrationTarget(connection) case final target?)
                    _administration(target)
                  else
                    Text(s.pluginSettingsUnavailable),
                ],
                ClientPage.serverPluginInstallation => [
                  _pluginPlan(context, management, busy),
                ],
                ClientPage.serverAnnouncements
                    when management['announcements'] == true =>
                  [_announcements(context, busy)],
                _ => [Text(s.accountManagementFailed)],
              },
            ],
          ),
        );
      },
    );
  }

  Widget _destination(ClientPage page, IconData icon, bool busy) => ListTile(
    key: ValueKey('open-${page.name}'),
    leading: Icon(icon),
    title: Text(page.label(widget.strings)),
    trailing: NavigationBadgeIcon(
      badge:
          page == ClientPage.serverUsers ||
              page == ClientPage.serverRegistration
          ? NavigationBadge(
              count:
                  (widget.connection.management?.pendingRegistrationCount ??
                      0) +
                  (page == ClientPage.serverUsers
                      ? (widget
                                    .connection
                                    .management
                                    ?.pendingAvatarSubmissions ??
                                const <String>{})
                            .length
                      : 0),
            )
          : null,
      child: const Icon(Icons.chevron_right),
    ),
    onTap: busy ? null : () => widget.onOpen(page),
  );

  Widget _feedback(BuildContext context, String message) {
    final colors = Theme.of(context).colorScheme;
    return Semantics(
      liveRegion: true,
      child: Material(
        color: colors.secondaryContainer,
        borderRadius: BorderRadius.circular(12),
        child: Padding(
          padding: const EdgeInsets.all(12),
          child: Text(
            message,
            style: TextStyle(color: colors.onSecondaryContainer),
          ),
        ),
      ),
    );
  }

  Widget _status(
    BuildContext context,
    Map<String, Object?> management,
    bool busy,
  ) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final running = management['state'] == 'ready';
    final resource = management['resources'] as Map?;
    final cpu = resource?['cpuBasisPoints'] as int?;
    final memory = resource?['residentBytes'] as int?;
    final cards = [
      _ServerMetric(
        Icons.memory_outlined,
        s.serverMemory,
        memory == null
            ? '—'
            : '${(memory / (1024 * 1024)).toStringAsFixed(1)} MiB',
      ),
      _ServerMetric(
        Icons.speed_outlined,
        s.serverCpu,
        cpu == null ? '—' : '${(cpu / 100).toStringAsFixed(1)}%',
      ),
    ];
    return PageSection(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 16,
        children: [
          Row(
            children: [
              Icon(
                running
                    ? Icons.check_circle_outline
                    : Icons.stop_circle_outlined,
                color: running ? colors.primary : colors.onSurfaceVariant,
              ),
              const SizedBox(width: 10),
              Expanded(
                child: Text(
                  running
                      ? s.applicationServiceRunning
                      : s.applicationServiceStopped,
                  style: theme.textTheme.titleLarge,
                ),
              ),
            ],
          ),
          LayoutBuilder(
            builder: (context, constraints) {
              final scale = MediaQuery.textScalerOf(context).scale(14) / 14;
              if (constraints.maxWidth < 380 * scale) {
                return Column(
                  crossAxisAlignment: CrossAxisAlignment.stretch,
                  spacing: 12,
                  children: cards,
                );
              }
              return Row(
                children: [
                  Expanded(child: cards.first),
                  const SizedBox(width: 12),
                  Expanded(child: cards.last),
                ],
              );
            },
          ),
          if (management['plugins']
              case {
                'execution': {
                  'count': final int count,
                  'total_us': final int total,
                  'max_us': final int maximum,
                },
                'rejected': final int rejected,
              }
              when count >= 0 && total >= 0 && maximum >= 0 && rejected >= 0)
            Wrap(
              spacing: 18,
              runSpacing: 6,
              children: [
                Text('${s.applicationEvaluations}  $count'),
                Text('${s.rejectedRequests}  $rejected'),
                if (count > 0)
                  Text(
                    '${s.averageExecution}  ${(total / count / 1000).toStringAsFixed(2)} ms',
                  ),
                if (count > 0)
                  Text(
                    '${s.maximumExecution}  ${(maximum / 1000).toStringAsFixed(2)} ms',
                  ),
              ],
            ),
          if (!running || resource == null)
            Text(
              s.applicationResourcesUnavailable,
              style: theme.textTheme.bodySmall?.copyWith(
                color: colors.onSurfaceVariant,
              ),
            ),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              FilledButton.tonalIcon(
                onPressed: busy ? null : () => _service(),
                icon: const Icon(Icons.refresh),
                label: Text(s.refreshServerStatus),
              ),
              OutlinedButton.icon(
                key: const ValueKey("open-serverLogs"),
                onPressed: busy
                    ? null
                    : () => widget.onOpen(ClientPage.serverLogs),
                icon: const Icon(Icons.receipt_long_outlined),
                label: Text(s.serverLogs),
              ),
              if (running)
                OutlinedButton.icon(
                  onPressed:
                      busy ||
                          widget.connection.management?.applicationConfigured !=
                              true
                      ? null
                      : () => _service(ServerManagementAction.restart),
                  icon: const Icon(Icons.restart_alt),
                  label: Text(s.restartApplicationService),
                )
              else
                OutlinedButton.icon(
                  onPressed:
                      busy ||
                          widget.connection.management?.applicationConfigured !=
                              true
                      ? null
                      : () => _service(ServerManagementAction.start),
                  icon: const Icon(Icons.play_arrow),
                  label: Text(s.startApplicationService),
                ),
            ],
          ),
        ],
      ),
    );
  }

  Widget _logs(BuildContext context, Map<String, Object?> status, bool busy) {
    final s = widget.strings;
    final entries = status['history'] as List;
    final local = MaterialLocalizations.of(context);
    return PageSection(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        children: [
          Row(
            children: [
              Expanded(
                child: Text(
                  s.serverLogScope,
                  style: Theme.of(context).textTheme.bodyMedium,
                ),
              ),
              IconButton(
                tooltip: s.refreshServerStatus,
                onPressed: busy ? null : () => _service(),
                icon: const Icon(Icons.refresh),
              ),
            ],
          ),
          if (entries.isEmpty)
            Padding(
              padding: const EdgeInsets.symmetric(vertical: 20),
              child: Text(s.emptyManagementList),
            ),
          for (final entry in entries)
            if (entry case {
              'action': final String action,
              'generation': final int generation,
              'result': final String result,
              'at': final at,
              'code': final code,
            })
              Builder(
                builder: (context) {
                  final time = at is int
                      ? DateTime.fromMillisecondsSinceEpoch(at).toLocal()
                      : null;
                  final success = result == 'completed';
                  return ListTile(
                    contentPadding: EdgeInsets.zero,
                    leading: Icon(
                      success
                          ? Icons.check_circle_outline
                          : Icons.error_outline,
                      color: success
                          ? Theme.of(context).colorScheme.primary
                          : Theme.of(context).colorScheme.error,
                    ),
                    title: Text(s.serverLogAction(action)),
                    subtitle: Text(
                      [
                        if (time != null)
                          '${local.formatShortDate(time)} ${local.formatTimeOfDay(TimeOfDay.fromDateTime(time))}',
                        s.logGeneration(generation),
                        if (code is String) code,
                      ].join(' · '),
                    ),
                    trailing: Text(s.serverLogResult(result)),
                  );
                },
              ),
        ],
      ),
    );
  }

  Widget _plugins(
    BuildContext context,
    Map<String, Object?> management,
    bool busy,
  ) {
    final s = widget.strings;
    final status = management['plugins'] as Map?;
    final selected = management['packageSelection'];
    final packages = selected == null
        ? null
        : ServerPluginSelection.parse(selected);
    final target = management['packageTarget'];
    final pending = target == null ? null : ServerPluginSelection.parse(target);
    final plugin = administrationTarget(widget.connection)?.package.id;
    final query = _pluginQuery;
    final visible = [
      if (packages != null)
        for (final role in ServerPluginRole.values)
          if (packages[role] case final package?
              when query.isEmpty ||
                  [
                    package.id,
                    displayVersion(package.version),
                    package.publisher,
                    _roleLabel(role),
                  ].any((text) => text.toLowerCase().contains(query)))
            role,
    ];
    return Column(
      crossAxisAlignment: CrossAxisAlignment.stretch,
      spacing: 12,
      children: [
        LayoutBuilder(
          builder: (context, bounds) {
            final compact =
                bounds.maxWidth <
                400 * MediaQuery.textScalerOf(context).scale(1);
            return Row(
              spacing: 8,
              children: [
                if (packages?.application != null)
                  Expanded(
                    child: SearchInput(
                      key: const ValueKey('search-server-plugins'),
                      label: s.searchPlugins,
                      onChanged: (value) {
                        final normalized = value.trim().toLowerCase();
                        if (normalized != _pluginQuery) {
                          setState(() => _pluginQuery = normalized);
                        }
                      },
                    ),
                  ),
                if (compact)
                  IconButton.filled(
                    tooltip: s.addPlugin,
                    onPressed: busy
                        ? null
                        : () => widget.onOpen(
                            ClientPage.serverPluginInstallation,
                          ),
                    icon: const Icon(Icons.add),
                  )
                else
                  FilledButton.icon(
                    onPressed: busy
                        ? null
                        : () => widget.onOpen(
                            ClientPage.serverPluginInstallation,
                          ),
                    icon: const Icon(Icons.add),
                    label: Text(s.addPlugin),
                  ),
                IconButton(
                  tooltip: s.refreshServerStatus,
                  onPressed: busy ? null : () => _service(),
                  icon: const Icon(Icons.refresh),
                ),
              ],
            );
          },
        ),
        if (packages == null)
          PageSection(child: Text(s.serverPluginInventoryUnavailable))
        else if (packages.application == null)
          PageSection(child: Text(s.serverPluginsEmpty))
        else if (visible.isEmpty)
          PageSection(child: Text(s.noMatchingPlugins))
        else
          for (final role in visible)
            if (packages[role] case final package?)
              _packageRow(
                context,
                role,
                package,
                active: switch (status?[role.name]) {
                  {'id': final String id, 'state': 'enabled'} =>
                    id == package.id,
                  _ => false,
                },
                available: status?[role.name]?['id'] == package.id,
                settings:
                    role == ServerPluginRole.application &&
                    plugin == package.id,
                accountPlugin: role == ServerPluginRole.application
                    ? packages.accountPlugin
                    : null,
                updatePlan: pending?[role],
                change: switch (pending) {
                  null => null,
                  final next when next[role] != package =>
                    next[role] == null
                        ? s.uninstallPlugin
                        : s.serverPluginUpdate,
                  final next
                      when role == ServerPluginRole.application &&
                          next.accountPlugin != packages.accountPlugin =>
                    s.serverPluginClientBindingChange,
                  _ => null,
                },
                busy: busy,
              ),
      ],
    );
  }

  String _roleLabel(ServerPluginRole role) => switch (role) {
    ServerPluginRole.application => widget.strings.serverApplicationPlugin,
    ServerPluginRole.extension => widget.strings.serverExtensionPlugin,
  };

  Future<void> _managePermissions(
    ServerPluginRole role,
    ServerPluginPackage package, {
    bool? enable,
  }) async {
    if (_pluginPermissionTarget != null) return;
    final connection = widget.connection;
    final session = connection.session;
    final s = widget.strings;
    bool current() =>
        session != null &&
        connection.session == session &&
        connection.administrator;
    final target = (role, package.sha256);
    setState(() {
      _pluginPermissionTarget = target;
      _pluginPermissionStage = PluginStage.reviewing;
    });
    try {
      final review = await connection.management?.reviewPlugin(role, package);
      if (!mounted || !current() || review == null) return;
      setState(() => _pluginPermissionStage = null);
      if (enable != null && enable == review.enabled) {
        await _service();
        return;
      }
      List<String>? selection;
      if (enable == false) {
        final confirmed = await showClientNotice(
          context,
          kind: NoticeKind.warning,
          title: s.disablePlugin,
          message: package.id,
          dismissLabel: s.cancel,
          confirmLabel: s.disablePlugin,
        );
        if (confirmed != true) return;
      } else {
        selection = await showDialog<List<String>>(
          context: context,
          builder: (_) => PluginConsentDialog(
            plugin: package.id,
            permissions: review.permissions,
            initialGrants: review.enabled ? review.granted : null,
            lifetimeSeconds: review.lifetimeSeconds,
            strings: s,
          ),
        );
        if (selection == null) return;
      }
      if (!mounted || !current()) return;
      setState(() {
        _pluginPermissionStage = selection == null
            ? PluginStage.stopping
            : PluginStage.starting;
      });
      await connection.management?.configurePlugin(
        role,
        package,
        review,
        selection,
      );
      if (mounted && current()) {
        setState(() => _notice = null);
      }
    } on Object catch (error) {
      if (!mounted || !current()) return;
      setState(() => _pluginPermissionStage = null);
      final code = error is PlatformException
          ? error.code
          : 'account_response_invalid';
      final completed = error is PlatformException ? error.details : null;
      final message = completed is int && completed > 0
          ? s.serverPluginPartial(completed)
          : code == 'account_management_unknown'
          ? s.accountManagementUnknown
          : s.accountManagementFailed;
      await showClientNotice(
        context,
        kind: NoticeKind.error,
        title: s.permission,
        message: '$message\n$code',
        dismissLabel: s.close,
      );
      if (mounted && current()) await _service();
    } finally {
      if (mounted) {
        setState(() {
          _pluginPermissionTarget = null;
          _pluginPermissionStage = null;
        });
      }
    }
  }

  (ServerPluginRole, String)? _pluginPermissionTarget;
  PluginStage? _pluginPermissionStage;

  Widget _packageRow(
    BuildContext context,
    ServerPluginRole role,
    ServerPluginPackage package, {
    required bool active,
    required bool settings,
    required bool available,
    required ServerAccountPlugin? accountPlugin,
    required String? change,
    required ServerPluginPackage? updatePlan,
    required bool busy,
  }) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final iconLabel = widget.pluginLabel?.call(package.id) ?? package.id;
    final phase = _pluginPermissionTarget == (role, package.sha256)
        ? _pluginPermissionStage
        : null;
    return PluginListCard(
      cardKey: ValueKey('server-plugin-${role.name}'),
      active: active,
      footer: phase == null
          ? null
          : PluginProgressIndicator.stage(
              key: ValueKey('server-plugin-startup-progress-${role.name}'),
              initial: phase,
              strings: s,
            ),
      identity: Row(
        children: [
          IconTheme.merge(
            data: IconThemeData(color: theme.colorScheme.primary),
            child: NavigationGraphic(
              id: package.id,
              label: iconLabel,
              logo: _logoSession == widget.connection.session
                  ? _logos[package.sha256]
                  : null,
              size: 24,
            ),
          ),
          const SizedBox(width: 10),
          Expanded(
            child: Column(
              crossAxisAlignment: CrossAxisAlignment.start,
              spacing: 4,
              children: [
                Text(
                  package.id,
                  maxLines: 2,
                  overflow: TextOverflow.ellipsis,
                  style: theme.textTheme.titleSmall,
                ),
                Wrap(
                  spacing: 8,
                  children: [
                    Text(_roleLabel(role), style: theme.textTheme.bodySmall),
                    Text(
                      displayVersion(package.version),
                      style: theme.textTheme.labelMedium,
                    ),
                  ],
                ),
              ],
            ),
          ),
        ],
      ),
      actions: Wrap(
        alignment: WrapAlignment.end,
        crossAxisAlignment: WrapCrossAlignment.center,
        spacing: 6,
        children: [
          PluginSwitch(
            switchKey: ValueKey('server-plugin-switch-${role.name}'),
            active: active,
            strings: s,
            onChanged: busy || _pluginPermissionTarget != null || !available
                ? null
                : (enabled) =>
                      _managePermissions(role, package, enable: enabled),
          ),
          PopupMenuButton<_PluginAction>(
            key: ValueKey('server-plugin-menu-${role.name}'),
            tooltip: s.pluginActions,
            icon: const Icon(Icons.more_horiz),
            enabled: !busy && _pluginPermissionTarget == null,
            position: PopupMenuPosition.under,
            menuPadding: const EdgeInsets.symmetric(vertical: 4),
            itemBuilder: (_) => [
              if (settings)
                clientMenuItem(
                  context,
                  _PluginAction.settings,
                  Icons.tune,
                  s.pluginSettings,
                ),
              clientMenuItem(
                context,
                _PluginAction.about,
                Icons.info_outline,
                s.pluginAbout,
              ),
              clientMenuItem(
                context,
                _PluginAction.checkUpdate,
                Icons.update_outlined,
                s.checkUpdates,
                key: 'server-plugin-update-${role.name}',
              ),
              clientMenuItem(
                context,
                _PluginAction.storage,
                Icons.storage_outlined,
                s.pluginStorage,
                key: 'server-plugin-storage-${role.name}',
              ),
              if (available)
                clientMenuItem(
                  context,
                  _PluginAction.permissions,
                  Icons.shield_outlined,
                  s.permission,
                ),
              if (change != s.uninstallPlugin)
                clientMenuItem(
                  context,
                  _PluginAction.uninstall,
                  Icons.delete_outline,
                  s.uninstallPlugin,
                  destructive: true,
                ),
              if (change != null) ...[
                const PopupMenuDivider(height: 8),
                clientMenuItem(
                  context,
                  _PluginAction.plan,
                  change == s.uninstallPlugin
                      ? Icons.delete_outline
                      : Icons.update_outlined,
                  change,
                  destructive: change == s.uninstallPlugin,
                ),
              ],
            ],
            onSelected: (action) {
              switch (action) {
                case _PluginAction.permissions:
                  _managePermissions(role, package);
                  return;
                case _PluginAction.plan:
                  widget.onOpen(ClientPage.serverPluginInstallation);
                  return;
                case _PluginAction.uninstall:
                  showClientNotice(
                    context,
                    kind: NoticeKind.information,
                    title: s.uninstallPlugin,
                    message: s.serverPluginUninstallPlanRequired,
                    dismissLabel: s.close,
                  );
                  return;
                case _PluginAction.settings:
                  widget.onOpen(ClientPage.serverPluginSettings);
                  return;
                case _PluginAction.checkUpdate:
                  _checkPluginUpdate(package, updatePlan);
                  return;
                case _PluginAction.storage:
                  _showPluginStorage(role, package);
                  return;
                case _PluginAction.about:
                  showPluginAbout(
                    context,
                    strings: s,
                    id: package.id,
                    iconLabel: iconLabel,
                    logo: _logoSession == widget.connection.session
                        ? _logos[package.sha256]
                        : null,
                    version: package.version,
                    details: Future.value((
                      publisher: package.publisher,
                      description: package.description,
                      repository: package.repository,
                    )),
                    sha256: package.sha256,
                    accountPlugin: accountPlugin,
                  );
              }
            },
          ),
        ],
      ),
    );
  }

  Future<void> _showPluginStorage(
    ServerPluginRole role,
    ServerPluginPackage package,
  ) async {
    final connection = widget.connection;
    final session = connection.session;
    final status = connection.management?.status;
    final s = widget.strings;
    final generation = status?['generation'];
    if (session == null || generation is! int) return;
    await showDialog<void>(
      context: context,
      builder: (_) => PluginStorageDialog(
        strings: s,
        plugin: displayTitle(package.id),
        target: package.id,
        server: true,
        read: (clear, revision) async {
          if (connection.session != session) {
            throw PlatformException(code: 'management_plugin_changed');
          }
          if (status?['state'] != 'ready') {
            return PluginStorageUsage(
              packageBytes: package.packageBytes,
              dataBytes: null,
              cacheBytes: 0,
              canDeleteData: false,
              canClearCache: false,
            );
          }
          final management = connection.management;
          if (management == null) {
            throw PlatformException(code: 'management_plugin_changed');
          }
          return management.pluginStorage(
            role,
            package,
            generation: generation,
            clear: clear,
            dataRevision: revision,
          );
        },
        errorMessage: (error, clear) => switch (error) {
          PlatformException(code: 'plugin_storage_in_use_or_changed') ||
          PlatformException(
            code: 'storage_revision_conflict',
          ) => s.serverPluginStorageInUse,
          PlatformException(code: 'storage_event_history_retained') =>
            s.serverPluginStorageRetained,
          PlatformException(code: 'management_plugin_changed') ||
          PlatformException(
            code: 'management_service_stopped',
          ) => s.serverPluginStorageChanged,
          _ =>
            clear == null
                ? s.serverPluginStorageUnavailable
                : s.pluginLibraryError('plugin_storage_clear_unknown'),
        },
      ),
    );
  }

  Future<void> _checkPluginUpdate(
    ServerPluginPackage package,
    ServerPluginPackage? updatePlan,
  ) async {
    final s = widget.strings;
    final owner = widget.connection.session;
    final hasPlan =
        updatePlan != null &&
        updatePlan.id == package.id &&
        updatePlan.sha256 != package.sha256;
    final repository = package.repository;
    final progress = ValueNotifier<PluginProgress?>(null);
    var listening = true;
    Future<PluginUpdateCheck?> check() async {
      if (repository == null) return null;
      final reply = await widget.connection.runtime.request(
        'server_plugin_check_update',
        {
          'id': package.id,
          'publisher': package.publisher,
          'sha256': package.sha256,
          'repository': repository,
          'version': package.version,
        },
        onProgress: (value) {
          if (listening) progress.value = value;
        },
      );
      return parseUpdateCheck(reply, package.sha256) ??
          (throw const FormatException('plugin_update_response_invalid'));
    }

    bool? publish;
    try {
      publish = await showPluginUpdateDialog<bool>(
        context,
        strings: s,
        plugin: package.id,
        check: check(),
        progress: progress,
        summary: hasPlan ? s.serverPluginUpdateReady(updatePlan.version) : null,
        failure: (error) => switch (error) {
          CliOperationError(code: 'package_http_rejected') =>
            s.serverPluginSourceRejected,
          null => s.serverPluginNoUpdate,
          _ => s.pluginUpdateCheckFailed,
        },
        unavailable: s.serverPluginNoUpdate,
        candidateHelp: (candidate) => updatePlan?.sha256 == candidate.sha256
            ? null
            : s.serverPluginStageUpdate,
        actionLabel: s.serverPluginCheckUpdate,
        accept: (_) => hasPlan ? true : null,
        dismissLabel: s.close,
      );
    } finally {
      listening = false;
      progress.dispose();
    }
    if (mounted &&
        publish == true &&
        owner != null &&
        widget.connection.session == owner &&
        widget.connection.administrator) {
      widget.onOpen(ClientPage.serverPluginInstallation);
    }
  }

  Widget _pluginPlan(
    BuildContext context,
    Map<String, Object?> management,
    bool busy,
  ) {
    final s = widget.strings;
    final planned = management['packagePublication'] as String?;
    final running = management['state'] == 'ready';
    final digest = _publicationDigest.trim().toLowerCase();
    final matched = planned != null && digest == planned;
    final source = management['packageSelection'];
    final current = source == null ? null : ServerPluginSelection.parse(source);
    final target = planned == null
        ? null
        : ServerPluginSelection.parse(management['packageTarget']);
    final pending = management['maintenancePending'] == true;
    final changes = [
      if (current != null && target != null)
        for (final role in ServerPluginRole.values)
          if (current[role] != target[role])
            (role: role, before: current[role], after: target[role]),
    ];
    final bindingChanged =
        current != null &&
        target != null &&
        current.accountPlugin != target.accountPlugin;
    final single = changes.length == 1 ? changes.single : null;
    List<Widget> changedPackages(BuildContext context) => [
      for (final change in changes)
        _packageChange(context, change.role, change.before, change.after),
      if (bindingChanged)
        ListTile(
          contentPadding: EdgeInsets.zero,
          leading: Icon(
            Icons.link,
            color: Theme.of(context).colorScheme.primary,
          ),
          title: Text(s.serverPluginClientBindingChange),
          subtitle: Column(
            crossAxisAlignment: CrossAxisAlignment.start,
            children: [
              for (final (sign, binding) in [
                ('−', current.accountPlugin),
                ('+', target.accountPlugin),
              ])
                if (binding != null)
                  SelectableText('$sign ${binding.action} · ${binding.sha256}'),
            ],
          ),
        ),
    ];
    return PageSection(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 12,
        children: [
          if (target == null) ...[
            if (_notice == null) Text(s.serverPluginPlanUnavailable),
          ] else ...[
            if (current == null)
              Text(s.serverPluginInventoryUnavailable)
            else
              ...changedPackages(context),
            Text(s.serverPluginPlanHelp),
            TextField(
              key: const ValueKey('server-plugin-plan'),
              enabled: !busy && !pending,
              maxLength: 64,
              autocorrect: false,
              enableSuggestions: false,
              decoration: InputDecoration(labelText: s.serverPluginPlanDigest),
              onChanged: (value) => setState(() => _publicationDigest = value),
            ),
            if (running) Text(s.serverPluginStopRequired),
          ],
          if (pending)
            ListTile(
              contentPadding: EdgeInsets.zero,
              leading: const Icon(Icons.event_available_outlined),
              title: Text(ClientPage.serverMaintenance.label(s)),
              trailing: const Icon(Icons.chevron_right),
              onTap: busy
                  ? null
                  : () => widget.onOpen(ClientPage.serverMaintenance),
            ),
          Wrap(
            spacing: 8,
            runSpacing: 8,
            children: [
              if (planned != null)
                FilledButton(
                  onPressed:
                      busy ||
                          pending ||
                          digest.length != 64 ||
                          (changes.isEmpty && !bindingChanged)
                      ? null
                      : () async {
                          if (!matched) {
                            await showClientError(
                              context,
                              s,
                              s.serverPluginPlanMismatch,
                              title: s.publishServerPlugin,
                            );
                            return;
                          }
                          await _publish(
                            publication: digest,
                            publicationTitle: single != null
                                ? _changeLabel(single.before, single.after)
                                : changes.isEmpty && bindingChanged
                                ? s.serverPluginClientBindingChange
                                : null,
                            publicationDetails: Column(
                              mainAxisSize: MainAxisSize.min,
                              children: changedPackages(context),
                            ),
                            destructive: single != null && single.after == null,
                          );
                        },
                  child: Text(s.publishServerPlugin),
                ),
              OutlinedButton.icon(
                onPressed: busy ? null : () => _service(),
                icon: const Icon(Icons.refresh),
                label: Text(s.refreshServerStatus),
              ),
            ],
          ),
        ],
      ),
    );
  }

  String _changeLabel(ServerPluginPackage? before, ServerPluginPackage? after) {
    final s = widget.strings;
    if (after == null) return s.uninstallPlugin;
    if (before == null) return s.addPlugin;
    return s.serverPluginUpdate;
  }

  Widget _packageChange(
    BuildContext context,
    ServerPluginRole role,
    ServerPluginPackage? before,
    ServerPluginPackage? after,
  ) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final icon = switch ((before, after)) {
      (_, null) => Icons.delete_outline,
      (null, _) => Icons.add_circle_outline,
      _ => Icons.upgrade,
    };
    final label = _changeLabel(before, after);
    return ListTile(
      contentPadding: EdgeInsets.zero,
      leading: Icon(
        icon,
        color: after == null
            ? theme.colorScheme.error
            : theme.colorScheme.primary,
      ),
      title: Text('$label · ${_roleLabel(role)}'),
      subtitle: Column(
        crossAxisAlignment: CrossAxisAlignment.start,
        children: [
          for (final (sign, package) in [('−', before), ('+', after)])
            if (package != null)
              SelectableText(
                '$sign ${package.id} · ${displayVersion(package.version)} · ${package.sha256.substring(0, 12)}',
              ),
          if (after == null) Text(s.serverPluginDataRetained),
        ],
      ),
    );
  }

  Widget _announcements(BuildContext context, bool busy) {
    final s = widget.strings;
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    final rules = _rules;
    return PageSection(
      child: Column(
        crossAxisAlignment: CrossAxisAlignment.stretch,
        spacing: 16,
        children: [
          if (_editing)
            AnnouncementEditor(
              connection: widget.connection,
              strings: s,
              busy: busy,
              onCancel: () => setState(() => _editing = false),
              onSubmit: _announcement,
            )
          else ...[
            Text(s.announcementRules, style: theme.textTheme.titleLarge),
            Wrap(
              spacing: 8,
              runSpacing: 8,
              children: [
                FilledButton.icon(
                  onPressed: busy
                      ? null
                      : () => setState(() => _editing = true),
                  icon: const Icon(Icons.add),
                  label: Text(s.createAnnouncementRule),
                ),
                OutlinedButton.icon(
                  onPressed: busy
                      ? null
                      : () => _announcement({'operation': 'list'}),
                  icon: const Icon(Icons.list_alt_outlined),
                  label: Text(s.listAnnouncementRules),
                ),
              ],
            ),
            if (rules != null && rules.isEmpty) Text(s.announcementRulesEmpty),
            if (rules != null)
              for (final rule in rules)
                Material(
                  color: colors.surfaceContainer,
                  borderRadius: BorderRadius.circular(12),
                  child: ListTile(
                    leading: Icon(announcementIcon(rule.style)),
                    title: Text(
                      rule.title,
                      maxLines: 2,
                      overflow: TextOverflow.ellipsis,
                    ),
                    subtitle: Text(
                      [
                        if (rule.preview.isNotEmpty) rule.preview,
                        announcementStyleLabel(s, rule.style),
                        announcementTriggerLabel(s, rule.trigger),
                        if (rule.recipientCount case final count?)
                          s.announcementRecipientCount(count)
                        else
                          s.announcementAllUsers,
                        if (rule.at case final at?)
                          announcementTimeLabel(
                            context,
                            at,
                            daily: rule.trigger == AnnouncementTrigger.daily,
                          ),
                      ].join(' · '),
                    ),
                    trailing: IconButton(
                      tooltip: s.removeAnnouncementRule,
                      onPressed: busy
                          ? null
                          : () => _announcement({
                              'operation': 'remove',
                              'id': rule.id,
                            }),
                      icon: const Icon(Icons.delete_outline),
                    ),
                  ),
                ),
          ],
        ],
      ),
    );
  }
}

class _ServerMetric extends StatelessWidget {
  const _ServerMetric(this.icon, this.label, this.value);

  final IconData icon;
  final String label;
  final String value;

  @override
  Widget build(BuildContext context) {
    final theme = Theme.of(context);
    final colors = theme.colorScheme;
    return DecoratedBox(
      decoration: BoxDecoration(
        color: colors.surfaceContainer,
        borderRadius: BorderRadius.circular(14),
        border: Border.all(color: colors.outlineVariant),
      ),
      child: Padding(
        padding: const EdgeInsets.all(16),
        child: Column(
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 8,
          children: [
            Icon(icon, size: 20, color: colors.primary),
            Text(label, style: theme.textTheme.labelLarge),
            Text(value, style: theme.textTheme.headlineSmall),
          ],
        ),
      ),
    );
  }
}
