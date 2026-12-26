use super::*;

#[test]
fn openssh_versions_parse_on_every_platform() {
    assert_eq!(
        parse_openssh_version("OpenSSH_for_Windows_9.5p2, LibreSSL 3.8.2"),
        Some((9, 5))
    );
    assert_eq!(
        parse_openssh_version("OpenSSH_9.9p1, OpenSSL 3.2.3 3 Sep 2024"),
        Some((9, 9))
    );
    assert_eq!(
        parse_openssh_version("OpenSSH_8.4p1 Debian-5, OpenSSL 1.1.1n"),
        Some((8, 4))
    );
    assert_eq!(parse_openssh_version("OpenSSH_10.0p2"), Some((10, 0)));
    assert_eq!(parse_openssh_version("PuTTY Release 0.81"), None);
    assert_eq!(parse_openssh_version("OpenSSH_x"), None);
}

#[test]
fn clients_older_than_8_4_are_refused() {
    assert_eq!(check_openssh_version("OpenSSH_8.4p1"), Ok((8, 4)));
    assert_eq!(check_openssh_version("OpenSSH_10.0p1"), Ok((10, 0)));
    let old = check_openssh_version("OpenSSH_for_Windows_8.1p1, LibreSSL 3.0.2").unwrap_err();
    assert!(
        old.contains("8.1") && old.contains("key authentication"),
        "{old}"
    );
    assert!(check_openssh_version("OpenSSH_7.9p1").is_err());
    assert!(check_openssh_version("plink: unknown option").is_err());
}

#[test]
fn the_ssh_command_ends_options_before_the_host() {
    let host = SshHost::try_from("me@box:2222").unwrap();
    let transport = Transport::ssh("ssh", &host);
    let args: Vec<_> = transport.args.iter().map(|a| a.to_str().unwrap()).collect();
    assert_eq!(args[0], "-T");
    assert_eq!(&args[args.len() - 2..], ["--", "me@box:2222"]);
    assert!(args.contains(&"ServerAliveInterval=15"));
    assert!(!args.iter().any(|a| a.contains("StrictHostKeyChecking")));
}

#[test]
fn the_log_keeps_the_last_lines() {
    let log = Log::new(2);
    log.push("stderr: one");
    log.push("server: two");
    log.push("stderr: three");
    assert_eq!(log.lines(), ["server: two", "stderr: three"]);
    assert_eq!(log.last_stderr().as_deref(), Some("three"));
}
