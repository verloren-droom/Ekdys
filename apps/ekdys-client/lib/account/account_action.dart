import '../strings.dart';

/// Supplied by the host account state; menus do not infer or change login state.
enum AccountAction {
  signIn,
  signOut;

  String label(ClientStrings strings) => switch (this) {
    signIn => strings.signIn,
    signOut => strings.signOut,
  };
}
