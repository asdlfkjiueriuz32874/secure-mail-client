// Unter Windows im Release kein zusätzliches Konsolenfenster öffnen.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    // Linux: vor allem anderen (noch einfädig), siehe linux_env (#161).
    #[cfg(target_os = "linux")]
    secure_mail_client_lib::linux_env::apply();
    secure_mail_client_lib::run()
}
