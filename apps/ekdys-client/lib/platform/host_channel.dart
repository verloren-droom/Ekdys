import 'package:flutter/services.dart';

const clientChannel = MethodChannel('app.ekdys/client');

/// Capability checks can fail closed. Commands and user selections must keep
/// cancellation, missing methods and failures distinguishable.
extension HostCapabilities on MethodChannel {
  Future<T?> probe<T extends Object>(String method, [Object? argument]) async {
    try {
      final result = await invokeMethod<Object>(method, argument);
      return result is T ? result : null;
    } on MissingPluginException {
      return null;
    } on PlatformException {
      return null;
    }
  }
}

/// A method channel has one inbound handler per engine. An old view can finish
/// tearing down after its replacement has already installed a new handler.
final class HostCallbacks<T extends Object> {
  HostCallbacks(this.channel);

  final MethodChannel channel;
  T? _owner;

  bool owns(T owner) => identical(_owner, owner);

  T? bind(T owner, Future<dynamic> Function(MethodCall) handle) {
    final previous = _owner;
    _owner = owner;
    channel.setMethodCallHandler((call) async {
      if (!owns(owner)) return null;
      return handle(call);
    });
    return previous;
  }

  bool release(T owner) {
    if (!owns(owner)) return false;
    _owner = null;
    channel.setMethodCallHandler(null);
    return true;
  }
}
