'use strict';
// Who may see / drive the host's secure desktop (lock screen, UAC, Ctrl+Alt+Del screen).
// Pure functions with no DOM access, so they are unit-tested under node (server/test/securegate.js)
// and used as-is by app.js. A viewer is identified by its session's `perms` object.
(function (root) {
  // the secure grant only means something together with control
  function hasSecure(perms) {
    return !!(perms && perms.control && perms.secure);
  }

  // JPEG frames of the secure desktop (passwords, UAC dialogs) go ONLY to viewers holding the grant
  function canSeeSecureFrame(perms) {
    return hasSecure(perms);
  }

  // input to the secure desktop only from a viewer holding the grant (the Rust gate re-checks per event)
  function canDriveSecure(perms) {
    return hasSecure(perms);
  }

  // Ctrl+Alt+Del request
  function canSendSas(perms, helperConnected) {
    return hasSecure(perms) && !!helperConnected;
  }

  // what to tell a viewer about the host's desktop: 'user' (normal), 'secure' (it may see/drive it),
  // 'protected' (the host is on the lock screen / UAC but this viewer is not allowed to see it)
  function deskStateFor(perms, secureDesk) {
    if (!secureDesk) return 'user';
    return hasSecure(perms) ? 'secure' : 'protected';
  }

  // frames from the normal capture or from the helper: which sessions receive this one?
  // `secureFrame` = it came from the helper (so it shows the secure desktop)
  function frameRecipients(sessions, secureFrame) {
    return sessions.filter((s) => !secureFrame || canSeeSecureFrame(s.perms));
  }

  var api = { hasSecure: hasSecure, canSeeSecureFrame: canSeeSecureFrame, canDriveSecure: canDriveSecure, canSendSas: canSendSas, deskStateFor: deskStateFor, frameRecipients: frameRecipients };
  if (typeof module === 'object' && module.exports) module.exports = api;
  else root.SecureGate = api;
})(typeof window !== 'undefined' ? window : globalThis);
