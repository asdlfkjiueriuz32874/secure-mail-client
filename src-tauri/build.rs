// Eigene Tauri-Befehle werden ausdrücklich freigegeben (Konzept, Kap. 2):
// Nur hier aufgeführte Befehle erhalten eine Berechtigung, und nur die in
// `capabilities/default.json` genannten sind für das Hauptfenster erlaubt.
const COMMANDS: &[&str] = &[
    "status",
    "setup",
    "unlock",
    "lock",
    "report_activity",
    "set_auto_lock_minutes",
    "change_password",
    "list_accounts",
    "add_account",
    "delete_account",
    "test_account",
    "sync_account",
    "list_folders",
    "list_messages",
    "read_message",
    "send_message",
    "list_outbox",
    "resend_outbox",
    "discard_outbox",
    "reply_info",
    "check_recipients",
    "ui_preferences_get",
    "ui_preferences_set",
    "ui_selection_get",
    "ui_selection_set",
    "update_account",
    "account_deletion_summary",
    "lookup_keys",
    "import_found_key",
    "publish_key",
    "set_key_drop",
    "delete_messages",
    "search_messages",
    "list_drafts",
    "open_draft",
    "save_draft",
    "delete_draft",
    "export_attachment",
    "list_keys",
    "import_keys_text",
    "import_keys_file",
    "import_keys_pending",
    "cancel_key_import",
    "delete_key",
];

fn main() {
    tauri_build::try_build(
        tauri_build::Attributes::new()
            .app_manifest(tauri_build::AppManifest::new().commands(COMMANDS)),
    )
    .expect("Tauri-Build fehlgeschlagen");
}
