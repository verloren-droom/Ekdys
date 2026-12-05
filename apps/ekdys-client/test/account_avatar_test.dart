import 'dart:io';
import 'dart:typed_data';

import 'package:ekdys_client/account/account_action.dart';
import 'package:ekdys_client/account/account_avatar.dart';
import 'package:ekdys_client/strings.dart';
import 'package:ekdys_client/widgets/account/account_entry.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:material_ui/material_ui.dart';

void main() {
  TestWidgetsFlutterBinding.ensureInitialized();
  setUpAll(loadClientLanguages);

  testWidgets('PNG produces a single round avatar frame', (tester) async {
    final png = File('../../tests/fixtures/client-ui/swatch.png')
        .readAsBytesSync();
    final pixels = (await tester.runAsync(
      () => renderAccountAvatar(png, const AvatarCrop()),
    ))!;
    AccountAvatarImage.validate(pixels);
    expect(pixels.length, 2 + 64 * 64 * 4);
    expect(pixels[5], 0);
    expect(pixels[2 + (32 * 64 + 32) * 4 + 3], greaterThan(0));
  });

  testWidgets('GIF crop is round and replaces the signed-in navigation icon', (
    tester,
  ) async {
    final original = File('../../tests/fixtures/client-ui/avatar.gif')
        .readAsBytesSync();
    final (avatar, bytes) = (await tester.runAsync(() async {
      final cropped = await renderAccountAvatar(
        original,
        const AvatarCrop(zoom: 2, position: Offset(0.5, -0.5)),
      );
      return (await AccountAvatarImage.decode(cropped), cropped);
    }))!;
    addTearDown(avatar.dispose);
    expect(avatar.frames.length, 2);
    expect(avatar.frames.first.duration, const Duration(milliseconds: 200));
    const frameBytes = 2 + 64 * 64 * 4;
    for (var frame = 0; frame < 2; frame++) {
      expect(bytes[frame * frameBytes + 5], 0);
      expect(bytes[frame * frameBytes + 2 + (32 * 64 + 32) * 4 + 3], 255);
    }
    expect(bytes[2 + (32 * 64 + 32) * 4], greaterThan(200));
    expect(bytes[frameBytes + 2 + (32 * 64 + 32) * 4 + 2], greaterThan(200));
    expect(
      () => AccountAvatarImage.validate(Uint8List(frameBytes)),
      throwsFormatException,
    );

    final strings = ClientStrings.resolve(const Locale('en'));
    await tester.pumpWidget(
      MaterialApp(
        home: Scaffold(
          body: AccountEntry(
            strings: strings,
            avatar: avatar,
            accountAction: AccountAction.signOut,
            onAccountAction: () {},
          ),
        ),
      ),
    );
    expect(find.text(strings.account), findsNothing);
    final image = find.byType(RawImage);
    expect(tester.widget<RawImage>(image).image, avatar.frames.first.image);
    await tester.pump(const Duration(milliseconds: 200));
    expect(tester.widget<RawImage>(image).image, avatar.frames.last.image);
    await tester.pumpWidget(const SizedBox());
  });
}
