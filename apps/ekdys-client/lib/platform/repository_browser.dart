import 'package:url_launcher/url_launcher.dart';

import '../repository.dart';

Future<bool> openRepository(RepositoryHomepage homepage) async {
  try {
    return await launchUrl(homepage.uri, mode: LaunchMode.externalApplication);
  } on Exception {
    return false;
  }
}
