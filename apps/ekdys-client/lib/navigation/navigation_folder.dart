import 'dart:convert';

import '../bridge/plugin_metadata.dart';
import '../display_text.dart';

/// Member IDs are registered plugin IDs. The first member anchors the folder
/// in the existing navigation order. Folder names never serve as identities.
class NavigationFolder {
  NavigationFolder(String name, Iterable<String> ids)
    : name = validateName(name),
      members = List.unmodifiable(ids) {
    if (members.isEmpty ||
        members.length > 64 ||
        !members.every(isPluginName) ||
        members.toSet().length != members.length) {
      throw const FormatException('navigation_folder_members');
    }
  }

  final String name;
  final List<String> members;

  static String validateName(String text) {
    if (text.length > 256) {
      throw const FormatException('navigation_folder_name');
    }
    return displayTitle(text, maxCharacters: 24);
  }

  NavigationFolder? without(String id) {
    final remaining = members.where((member) => member != id).toList();
    return remaining.isEmpty ? null : NavigationFolder(name, remaining);
  }

  Map<String, Object> toJson() => {'name': name, 'members': members};

  static List<NavigationFolder> decode(String raw) {
    if (raw.length > 49152) throw const FormatException('navigation_folders');
    final value = jsonDecode(raw);
    if (value is! List || value.length > 64) {
      throw const FormatException('navigation_folders');
    }
    final folders = <NavigationFolder>[];
    for (final entry in value) {
      if (entry case {'name': final String name, 'members': final List ids}
          when entry.length == 2 &&
              ids.length <= 64 &&
              ids.every(isPluginName)) {
        folders.add(NavigationFolder(name, ids.cast<String>()));
      } else {
        throw const FormatException('navigation_folder');
      }
    }
    return checked(folders);
  }

  static List<NavigationFolder> checked(List<NavigationFolder> folders) {
    final used = <String>{};
    for (final folder in folders) {
      if (!folder.members.every(used.add) || used.length > 64) {
        throw const FormatException('navigation_folder_members');
      }
    }
    return List.unmodifiable(folders);
  }
}
