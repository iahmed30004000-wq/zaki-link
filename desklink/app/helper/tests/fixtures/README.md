A throwaway signing key made only for these tests (`tauri signer generate`, no password; the private half was never kept):
`signed-sample.exe` is 3000 random bytes signed with it (`tauri signer sign`), `signed-sample.exe.sig` is the signature file exactly as the
signer prints it (base64 of a minisign signature, trusted comment `timestamp:1797174581<TAB>file:zakilink-helper.exe`) and `test-pubkey.txt`
the public key in the same base64 form the updater uses (`plugins.updater.pubkey` of tauri.conf.json). Nothing here is the project's key.
