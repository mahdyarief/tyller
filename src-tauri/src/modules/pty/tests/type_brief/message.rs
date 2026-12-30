//! A message for a program that waits at its prompt after a turn.

use super::*;

#[test]
fn without_mode_2004_it_is_not_ready_and_writes_nothing() {
    let spawned = spawn_script("stty raw -echo; printf READY; cat -uv > {LOG}", 60, 10);
    wait_screen(&spawned.session, "READY");
    let timing = Timing {
        ready_limit: Duration::from_millis(200),
        ..timing()
    };
    let rx = run_brief(spawned.session.clone(), TEXT, || true, timing);
    assert_eq!(result(rx), TypeBrief::Timeout);
    thread::sleep(Duration::from_millis(50));
    let log = log_text(&spawned.log);
    assert!(!log.contains("^[[200~") && !log.contains("^M"), "{log:?}");
    stop(&spawned);
}

#[test]
fn keys_from_an_earlier_turn_and_words_on_the_screen_do_not_stop_a_message() {
    let script = "stty raw -echo; printf '\\033[?2004h'; printf 'Login done. READY'; \
         cat -uv | tee {LOG}";
    let spawned = spawn_script(script, 60, 10);
    wait_screen(&spawned.session, "READY");
    block_on(spawned.session.write(vec![b'x'])).unwrap();
    assert!(spawned.session.typed());
    let session = spawned.session.clone();
    let brief = run_brief(session.clone(), TEXT, || true, timing());
    assert_eq!(result(brief), TypeBrief::Typed);
    assert_eq!(session.type_message(TEXT, || true), TypeBrief::Sent);
    wait_log(&spawned.log, "^M");
    let log = log_text(&spawned.log);
    assert_eq!(log.matches("^[[200~").count(), 1, "{log:?}");
    stop(&spawned);
}
