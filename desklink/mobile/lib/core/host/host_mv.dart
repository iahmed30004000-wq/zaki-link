// «More than one person on this phone»: who may touch it. Pure logic; the same decisions as the Windows app's mv-gate.js
// (app/ui/mv-gate.js), so a viewer talks to a phone exactly as it talks to a PC.
//
// - OFF by default: one viewer at a time, exactly as before. Nothing here changes what is sent or injected while it is off.
// - ON: up to `max` viewers (2..8). Everybody sees everybody's pointer, but a phone has ONE set of fingers, so touches belong to one
//   person at a time (the «holder»). The holder changes only by an explicit act:
//     mode 'ask'  -> a viewer who presses «take the control» gets it at once;
//     mode 'host' -> the request goes to the person holding the phone, who gives it.
//   The person can also take it back for themselves, make one viewer watch-only, or end one viewer's session.
import 'dart:ui' show Color;

const int kMvMin = 2;
const int kMvMax = 8;
const int kMvDefaultMax = 4;
const String kMvDefaultMode = 'ask';

/// the colours handed to the viewers (the same eight the Windows app uses), the first one nobody holds is taken
const List<String> kMvPalette = ['#e8590c', '#1c7ed6', '#2f9e44', '#ae3ec9', '#f08c00', '#0ca678', '#d6336c', '#4263eb'];

int mvMaxClamp(Object? v) {
  final n = v is num ? v.round() : kMvDefaultMax;
  return n.clamp(kMvMin, kMvMax);
}

String mvModeOf(Object? m) => m == 'host' ? 'host' : 'ask';

/// how many people may be in at once
int mvCapacity({required bool on, required int max}) => on ? mvMaxClamp(max) : 1;

String mvColorFor(Iterable<String> used, int count) {
  final u = used.toSet();
  for (final c in kMvPalette) {
    if (!u.contains(c)) return c;
  }
  return kMvPalette[count % kMvPalette.length];
}

Color mvColorValue(String hex) => Color(0xFF000000 | int.parse(hex.substring(1), radix: 16));

/// 'ok' (this viewer's touches are made) | 'drop' (pointer only: it is shown, nothing is touched)
String mvInputDecision({required int? holder, required int id, required bool control}) => control && holder != null && holder == id ? 'ok' : 'drop';

/// a lone viewer needs nobody's permission: it holds the control until a second person joins
bool mvAutoHolder({required int? holder, required bool hostHeld, required int count, required bool control}) => holder == null && !hostHeld && count == 1 && control;

/// what a press on «take the control» does: 'same' | 'grant' | 'ask' | 'deny:view_only'
String mvTakeDecision({required String mode, required bool control, required int? holder, required int id}) {
  if (!control) return 'deny:view_only';
  if (holder != null && holder == id) return 'same';
  return mvModeOf(mode) == 'host' ? 'ask' : 'grant';
}

bool mvMayRelease({required int? holder, required int id}) => holder != null && holder == id;
