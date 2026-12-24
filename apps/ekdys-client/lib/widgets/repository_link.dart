import 'package:material_ui/material_ui.dart';

import '../platform/repository_browser.dart';
import '../repository.dart';
import '../strings.dart';
import 'client_notice.dart';

Future<void> openRepositoryLink(
  BuildContext context,
  ClientStrings strings,
  RepositoryHomepage homepage,
) async {
  if (await openRepository(homepage) || !context.mounted) return;
  if (ModalRoute.of(context)?.isCurrent == false) return;
  await showClientError(
    context,
    strings,
    strings.sourceRepositoryOpenFailed,
    title: strings.sourceRepository,
    presentation: ErrorPresentation.timedToast,
  );
}
