# Releasing a new version of TUNR

Installed copies look at one small file, `latest.json`, on TUNR's website. When it announces a
newer version they offer it; on a click they download the installer, check its signature, close,
install and open again.

## Once, before the first version that is sold

1. **Make the signing key** (choose a strong password when asked):

   ```powershell
   npx tauri signer generate -w "$HOME\tunr-update.key"
   ```

   - `tunr-update.key` is **private**. Never commit it, send it or put it on the website.
   - Keep a copy of it, and its password, somewhere safe that is not this computer. **Without
     them, customers who already have TUNR can never be updated again**; anyone else who has
     them could send your customers an "update".

2. **Put the public half and the address in `src-tauri/tauri.conf.json`**, under `plugins.updater`:
   - `pubkey`: the content of `tunr-update.key.pub`
   - `endpoints`: `["https://YOUR-DOMAIN/updates/latest.json"]`

   Copies already installed keep the address they were built with: choose one that will last.
   Leave `requireSignedVersion` on. It stops an old TUNR from being passed off as a new one.

## For every version

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = "$HOME\tunr-update.key"
```
```powershell
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = Read-Host "Key password"
```
```powershell
npm run release -- 0.2.0 "What changed, in words for customers"
```

This sets the version everywhere, builds and signs the installer, and leaves two files in
`release/0.2.0/`. Try the installer, then upload the **installer first** and **`latest.json` last**
to the folder in `endpoints`: customers are offered the version as soon as `latest.json` is up.
Then commit the version change.

To withdraw a bad version, put the previous `latest.json` back. Customers who already took it keep
it: fix it with a higher version number.

The update signature is not Windows code signing. Without a code-signing certificate, a first
download from the website still shows the SmartScreen warning.
