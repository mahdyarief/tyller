# Private recovery before removing the built-in assistant

Only for an install of the old application that still had the built-in AI
assistant. Tyller has none: it stores no conversations and no provider keys.

Use the old application to review unsaved work before closing any window.
The offline exporter cannot recover data held only in memory.

1. Save dirty editor buffers as separate private copies. Copy unsent chat text,
   attachments and paths. Save the original and proposed text of each pending
   AI diff separately with its status. Leave the proposal unapplied.
2. Reopen each copy and verify the contents. Stop the migration if any copy
   is missing, incomplete or inaccessible.
3. Record the old executable version and app identifier. Preserve that
   executable. After a clean shutdown, take a private snapshot of the
   conversation files listed below. Keep newer work separate.
4. Use an isolated directory with trusted parents and no concurrent writers.
   Copy only the following files if present. Skip links and special files.

- `terax-ai-sessions.json` and `terax-ai-sessions.before-message-files.json`
- `terax-ai-agents.json`, `terax-ai-snippets.json` and `terax-ai-todos.json`
- The `conversations` directory including backups and quarantined files

Never copy settings, secrets, provider credentials or OS keyring values.
Even ordinary messages may contain sensitive information. Keep all copies
local and private. Exclude them from source control and cloud sync.

## Offline export on Unix

From `src-tauri`, set `SOURCE` to the isolated snapshot and `OUTPUT` to a
new sibling directory. Record the source file hashes before running the tool.

```sh
umask 077
cargo run --offline --locked --example export_legacy -- "${SOURCE:?}" "${OUTPUT:?}"
```

The tool requires a fresh destination and creates directories with mode
0700 and files with mode 0600. It refuses to run on unsupported platforms.
On failure keep the snapshot and retry with a fresh destination.

Compare counts and unique IDs against `manifest.json`. Inspect samples from
`sessions/` and `legacy/`, including personas and snippets. Check both copies
of conflicting messages in `conflicts/`. Review every skipped entry. Invalid
store IDs are preserved together in `damaged/invalid-ids.json`. Inspect
`damaged/`, `future/` and `backups/` separately. Keep quarantined files
and deleted conversations out of the active history. Verify source hashes
again. Resolve any discrepancy before proceeding.

## Rollback

Close the new application after saving newer changes separately. Start the
preserved old executable with a fresh isolated profile and a working copy
of the pre-migration snapshot in the corresponding app-data location.
Verify IDs, sample messages, drafts and proposals against the snapshot.
Changes since the snapshot require separate reconciliation. Preserve newer
files and leave unknown versions untouched.

Keep the original snapshot until recovery has been verified. The exporter
leaves OS keyring entries untouched. If retiring the old setup, use the OS
credential manager to identify only obsolete custom endpoint and voice
credentials by app identifier and account name. Leave shared SSH, Git and
pairing entries intact. Never display or export secret values.
