// The on-screen keyboard talks to a hidden text field that always holds a fixed "sentinel" text. What the keyboard
// changes in it (letters added, letters removed, a word replaced) is turned into key presses for the other PC:
// Backspace for what disappeared, typed text for what appeared. The same idea as the phone page's #kb element.

/// Two zero-width spaces: room for a Backspace when the person has typed nothing yet.
const String kSentinel = '​​';

class KeyDelta {
  const KeyDelta(this.deleted, this.inserted);
  final int deleted; // Backspace presses
  final String inserted; // text to type
  bool get isEmpty => deleted == 0 && inserted.isEmpty;
  @override
  String toString() => 'KeyDelta(-$deleted, "$inserted")';
}

/// What changed between the previous value of the field and the new one (by code points, so an emoji or a
/// combined Arabic letter is one Backspace, not two).
KeyDelta diffText(String prev, String next) {
  final a = prev.runes.toList(), b = next.runes.toList();
  var i = 0;
  while (i < a.length && i < b.length && a[i] == b[i]) {
    i++;
  }
  final inserted = String.fromCharCodes(b.sublist(i)).replaceAll('​', '');
  return KeyDelta(a.length - i, inserted);
}
