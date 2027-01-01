// The list of devices on the first screen: favourites (kept until removed) and every other device that was connected to (up to
// kDeviceBookMax, newest first). Only the number and the name the other PC gave itself are stored, in ordinary preferences; a password is never
// in here (see IdentityStore, and only if the person turned "remember password" on).
import 'dart:async';
import 'dart:convert';

import 'package:flutter/foundation.dart';
import 'package:shared_preferences/shared_preferences.dart';

import '../config/defaults.dart';

class DeviceEntry {
  DeviceEntry({
    required this.id,
    required this.name,
    required this.favorite,
    required this.lastAt,
    this.alias = '',
    this.noPassword = false,
  });
  final String id; // 9 digits
  String name; // as the other PC called itself, may be empty (rewritten by every session)
  String alias; // the person's OWN name for it: never written over by a session; empty = none
  bool favorite;
  int lastAt; // milliseconds since epoch of the last session
  bool noPassword; // the person said «do not keep this device's password» (the connect page does not tick the box again)

  /// What the lists show: the person's own name, else the name the PC gave itself (may be empty).
  String get title => alias.isNotEmpty ? alias : name;

  Map<String, Object?> toJson() => {
    'id': id,
    'name': name,
    'alias': alias,
    'fav': favorite,
    'at': lastAt,
    if (noPassword) 'npw': true,
  };
}

class DeviceBook extends ChangeNotifier {
  DeviceBook(this._prefs, {DateTime Function()? now})
    : _now = now ?? DateTime.now {
    _load();
  }

  final SharedPreferences _prefs;
  final DateTime Function() _now;
  static const _key = 'devices';
  final List<DeviceEntry> _all = [];

  void _load() {
    try {
      final raw = _prefs.getString(_key);
      if (raw == null) return;
      final list = jsonDecode(raw);
      if (list is! List) return;
      for (final e in list) {
        if (e is! Map) continue;
        final id = '${e['id']}';
        if (!RegExp(r'^\d{9}$').hasMatch(id) || _all.any((d) => d.id == id))
          { continue; }
        var name = e['name'] is String ? e['name'] as String : '';
        if (name.length > kDeviceNameMax)
          { name = name.substring(0, kDeviceNameMax); }
        var alias = e['alias'] is String ? (e['alias'] as String).trim() : '';
        if (alias.length > kDeviceNameMax)
          { alias = alias.substring(0, kDeviceNameMax); }
        _all.add(
          DeviceEntry(
            id: id,
            name: name,
            alias: alias,
            favorite: e['fav'] == true,
            lastAt: e['at'] is num ? (e['at'] as num).toInt() : 0,
            noPassword: e['npw'] == true,
          ),
        );
      }
    } catch (_) {
      _all.clear(); // a damaged list is an empty list
    }
  }

  void _save() {
    unawaited(
      _prefs.setString(_key, jsonEncode(_all.map((e) => e.toJson()).toList())),
    );
    notifyListeners();
  }

  DeviceEntry? find(String id) => _all.where((d) => d.id == id).firstOrNull;

  /// Favourites, newest session first.
  List<DeviceEntry> get favorites =>
      (_all.where((d) => d.favorite).toList()
        ..sort((a, b) => b.lastAt.compareTo(a.lastAt)));

  /// The latest devices that are not favourites, newest first, at most [kDeviceBookMax] (every device that was connected to stays).
  List<DeviceEntry> get recents =>
      (_all.where((d) => !d.favorite).toList()
            ..sort((a, b) => b.lastAt.compareTo(a.lastAt)))
          .take(kDeviceBookMax)
          .toList();

  bool get isEmpty => favorites.isEmpty && recents.isEmpty;

  /// A session with [id] started (the other PC called itself [name], may be empty).
  void touch(String id, String name) {
    if (!RegExp(r'^\d{9}$').hasMatch(id)) return;
    final n = name.length > kDeviceNameMax
        ? name.substring(0, kDeviceNameMax)
        : name;
    final e = find(id);
    if (e == null) {
      _all.add(
        DeviceEntry(
          id: id,
          name: n,
          favorite: false,
          lastAt: _now().millisecondsSinceEpoch,
        ),
      );
    } else {
      if (n.isNotEmpty) e.name = n;
      e.lastAt = _now().millisecondsSinceEpoch;
    }
    _trim();
    _save();
  }

  /// The person's own name for [id] (trimmed, limited). Empty = back to the name the PC gave itself.
  /// An unknown device is not invented here (a device enters the list by a session).
  void setAlias(String id, String alias) {
    final e = find(id);
    if (e == null) return;
    var a = alias.trim();
    if (a.length > kDeviceNameMax) a = a.substring(0, kDeviceNameMax);
    e.alias = a;
    _save();
  }

  /// «Save the device»: a favourite (kept until removed), with the person's own name when one is given.
  void save(String id, {String? alias}) {
    final e = find(id);
    if (e == null) return;
    e.favorite = true;
    if (alias != null) {
      var a = alias.trim();
      if (a.length > kDeviceNameMax) a = a.substring(0, kDeviceNameMax);
      e.alias = a;
    }
    _trim();
    _save();
  }

  void setFavorite(String id, bool on) {
    final e = find(id);
    if (e == null) return;
    e.favorite = on;
    _trim();
    _save();
  }

  /// The person's choice about keeping this device's password (the connect page ticks its box from it). Unknown device: nothing.
  void setKeepPassword(String id, bool keep) {
    final e = find(id);
    if (e == null || e.noPassword == !keep) return;
    e.noPassword = !keep;
    _save();
  }

  /// Gone from the list (a favourite too).
  void remove(String id) {
    _all.removeWhere((d) => d.id == id);
    _save();
  }

  void clear() {
    _all.clear();
    _save();
  }

  List<String> get ids => _all.map((e) => e.id).toList();

  // the older non-favourites beyond the limit are forgotten, so the stored list cannot grow without end
  void _trim() {
    final keep = recents.map((e) => e.id).toSet();
    _all.removeWhere((d) => !d.favorite && !keep.contains(d.id));
  }
}
