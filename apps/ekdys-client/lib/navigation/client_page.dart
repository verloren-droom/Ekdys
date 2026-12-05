import '../strings.dart';

enum ClientPage {
  plugins,
  settings,
  workspace,
  account,
  accountAnnouncements(account),
  serverManagement(account),
  serverUsers(serverManagement),
  serverLogs(serverManagement),
  serverRegistration(serverUsers),
  registrationMailTemplate(serverRegistration),
  registrationApplications(serverRegistration),
  serverPlugins(serverManagement),
  serverPluginInstallation(serverPlugins),
  serverPluginSettings(serverPlugins),
  serverPluginDetails(serverPluginSettings),
  serverMaintenance(serverManagement),
  serverAnnouncements(serverManagement);

  const ClientPage([this.parent]);

  final ClientPage? parent;

  ClientPage get panelPage => switch (this) {
    serverPluginDetails ||
    registrationMailTemplate ||
    registrationApplications => parent!,
    _ => this,
  };

  bool get requiresAdministrator =>
      this == serverManagement || parent?.requiresAdministrator == true;

  Iterable<ClientPage> get ancestors sync* {
    if (parent case final page?) {
      yield* page.ancestors;
      yield page;
    }
  }

  String label(ClientStrings strings) => switch (this) {
    plugins => strings.pluginManagement,
    settings => strings.settings,
    workspace => strings.workspace,
    account => strings.user,
    accountAnnouncements => strings.serverAnnouncement,
    serverManagement => strings.serverManagement,
    serverLogs => strings.serverLogs,
    serverUsers => strings.serverUserManagement,
    serverRegistration => strings.registrationApprovals,
    registrationMailTemplate => strings.registrationMailTemplate,
    registrationApplications => strings.registrationApplications,
    serverPlugins => strings.serverPluginManagement,
    serverPluginSettings => strings.pluginSettings,
    serverPluginDetails => strings.details,
    serverPluginInstallation => strings.serverPluginChanges,
    serverMaintenance => strings.operationPlans,
    serverAnnouncements => strings.announcementConfiguration,
  };
}
