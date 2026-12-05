import 'dart:async';
import 'dart:typed_data';

import 'package:material_ui/material_ui.dart';

import '../../bridge/https_request.dart';
import '../../strings.dart';

Future<Uint8List?> showHttpsCredential(
  BuildContext context,
  ClientStrings strings,
  HttpsTarget profile,
  String requestRecipient,
  Future<void> cancelled,
) async {
  final navigator = Navigator.of(context, rootNavigator: true);
  final route = DialogRoute<Uint8List>(
    context: context,
    builder: (context) => _CredentialDialog(
      strings: strings,
      profile: profile,
      requestRecipient: requestRecipient,
    ),
  );
  unawaited(
    cancelled.then((_) {
      if (route.isActive) navigator.removeRoute(route);
    }),
  );
  return navigator.push(route);
}

class _CredentialDialog extends StatefulWidget {
  const _CredentialDialog({
    required this.strings,
    required this.profile,
    required this.requestRecipient,
  });
  final ClientStrings strings;
  final HttpsTarget profile;
  final String requestRecipient;
  @override
  State<_CredentialDialog> createState() => _CredentialDialogState();
}

class _CredentialDialogState extends State<_CredentialDialog> {
  final field = TextEditingController();
  bool visible = false;
  bool valid = false;
  void save() {
    if (valid) Navigator.pop(context, Uint8List.fromList(field.text.codeUnits));
  }

  @override
  void dispose() {
    field.dispose();
    super.dispose();
  }

  @override
  Widget build(BuildContext context) {
    final s = widget.strings;
    return AlertDialog(
      scrollable: true,
      title: Text(s.httpsCredential),
      content: ConstrainedBox(
        constraints: const BoxConstraints(maxWidth: 420),
        child: Column(
          mainAxisSize: MainAxisSize.min,
          crossAxisAlignment: CrossAxisAlignment.start,
          spacing: 12,
          children: [
            Text(
              widget.profile.label,
              style: Theme.of(context).textTheme.titleMedium,
            ),
            Text(s.httpsCredentialCheckRecipient),
            SelectableText(widget.profile.recipient),
            Text(s.httpsRequestRecipient),
            SelectableText(widget.requestRecipient),
            Text(s.httpsSessionConsent),
            TextField(
              autofocus: true,
              controller: field,
              obscureText: !visible,
              autocorrect: false,
              enableSuggestions: false,
              enableIMEPersonalizedLearning: false,
              maxLength: 1024,
              decoration: InputDecoration(
                labelText: s.httpsCredential,
                counterText: '',
                suffixIcon: IconButton(
                  tooltip: visible ? s.hideInput : s.showInput,
                  icon: Icon(visible ? Icons.visibility_off : Icons.visibility),
                  onPressed: () => setState(() => visible = !visible),
                ),
              ),
              onChanged: (value) {
                final next =
                    value.isNotEmpty &&
                    value.length <= 1024 &&
                    value.codeUnits.every((v) => v >= 33 && v <= 126);
                if (next != valid) setState(() => valid = next);
              },
              onSubmitted: (_) => save(),
            ),
          ],
        ),
      ),
      actions: [
        TextButton(
          onPressed: () => Navigator.pop(context),
          child: Text(s.cancel),
        ),
        FilledButton(onPressed: valid ? save : null, child: Text(s.save)),
      ],
    );
  }
}
