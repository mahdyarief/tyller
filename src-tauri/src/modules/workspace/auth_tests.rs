    use super::*;
    use std::env;
    use std::fs;

    fn loc(path: &Path) -> Location {
        Location::of_host(path).expect("a Unicode path")
    }

    fn tempdir(label: &str) -> PathBuf {
        let mut p = env::temp_dir();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        p.push(format!("tyller-auth-{label}-{nanos}-{}", std::process::id()));
        fs::create_dir_all(&p).expect("create tempdir");
        fs::canonicalize(&p).expect("canonicalize tempdir")
    }

    /// A name that is not valid Unicode: `repo` plus an invalid byte on Unix,
    /// plus an unpaired surrogate on Windows. Its lossy spelling is `repo\u{FFFD}`.
    fn non_unicode_name() -> std::ffi::OsString {
        #[cfg(unix)]
        {
            use std::os::unix::ffi::OsStrExt;
            std::ffi::OsStr::from_bytes(b"repo\xff").to_os_string()
        }
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStringExt;
            std::ffi::OsString::from_wide(&[0x72, 0x65, 0x70, 0x6f, 0xD800])
        }
    }

    /// A root named `repo\u{FFFD}` must not cover a sibling whose real name only
    /// *displays* the same: grants compare names exactly, as `PathBuf` did.
    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "APFS refuses a name that is not valid UTF-8"
    )]
    fn a_non_unicode_sibling_cannot_alias_an_authorized_root() {
        let parent = tempdir("alias");
        let root = parent.join("repo\u{FFFD}");
        let outside = parent.join(non_unicode_name());
        fs::create_dir(&root).unwrap();
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("secret.txt"), b"x").unwrap();
        assert_eq!(
            outside.to_string_lossy(),
            root.to_string_lossy(),
            "the fixture's two names display alike"
        );

        let reg = WorkspaceRegistry::default();
        reg.authorize(&root).unwrap();
        assert!(reg.is_authorized(&root.join("file.txt")));
        assert!(!reg.is_authorized(&outside), "a look-alike sibling is not the root");
        assert!(!reg.is_authorized(&outside.join("secret.txt")));
        assert!(
            reg.authorize(&outside).is_err(),
            "a root that cannot be spelled exactly is refused"
        );
    }

    /// A look-alike never reaches an authorization check as a string.
    #[test]
    #[cfg_attr(
        target_os = "macos",
        ignore = "APFS refuses a name that is not valid UTF-8"
    )]
    fn a_path_that_cannot_be_spelled_exactly_is_never_covered() {
        let parent = tempdir("alias-canon");
        let outside = parent.join(non_unicode_name());
        fs::create_dir(&outside).unwrap();
        let link_free = outside.join("secret.txt");
        fs::write(&link_free, b"x").unwrap();
        let ws = backend_for(&WorkspaceEnv::Local);
        // The frontend can only send the lossy spelling, which names another
        // (missing) directory; the backend must not resolve it to this one.
        let lossy = link_free.to_string_lossy().into_owned();
        assert!(ws.canonicalize(&lossy).is_err());
        // Even inside an authorized root, a path that cannot be spelled exactly
        // is not covered (it could only be compared by its lossy spelling).
        let reg = WorkspaceRegistry::default();
        reg.authorize(&parent).unwrap();
        for host in [outside.clone(), link_free.clone()] {
            assert!(
                !reg.is_authorized(&host),
                "{host:?} cannot be represented exactly, so it is not covered"
            );
        }
    }

    #[test]
    fn host_paths_name_a_location_in_their_workspace() {
        let wsl = |distro: &str, path: &str| Location {
            env: WorkspaceEnv::Wsl {
                distro: distro.into(),
            },
            path: path.into(),
        };
        let local = |path: &str| Location {
            env: WorkspaceEnv::Local,
            path: path.into(),
        };
        assert_eq!(location_of_canon("//wsl.localhost/Ubuntu/home/u", true), wsl("Ubuntu", "/home/u"));
        assert_eq!(location_of_canon("//WSL$/Ubuntu/home/u", true), wsl("Ubuntu", "/home/u"));
        assert_eq!(location_of_canon("//wsl.localhost/Ubuntu", true), wsl("Ubuntu", "/"));
        assert_eq!(location_of_canon("C:/Users/u", true), local("C:/Users/u"));
        assert_eq!(location_of_canon("//server/share/x", true), local("//server/share/x"));
        // Elsewhere there is no WSL; the same text is a local path.
        assert_eq!(
            location_of_canon("//wsl.localhost/Ubuntu/home/u", false),
            local("//wsl.localhost/Ubuntu/home/u")
        );
        assert_eq!(
            Location::of_host(Path::new(r"\\?\C:\Users\u")).unwrap().path,
            if cfg!(windows) { "C:/Users/u" } else { r"\\?\C:\Users\u" }
        );
    }

    #[test]
    fn containment_is_by_component_and_never_crosses_workspaces() {
        let at = |env: WorkspaceEnv, path: &str| Location {
            env,
            path: path.into(),
        };
        let ubuntu = || WorkspaceEnv::Wsl {
            distro: "Ubuntu".into(),
        };
        let root = at(ubuntu(), "/home/u");
        assert!(root.contains(&at(ubuntu(), "/home/u")));
        assert!(root.contains(&at(ubuntu(), "/home/u/src/a.rs")));
        assert!(root.contains(&at(ubuntu(), "/home/u/")));
        assert!(!root.contains(&at(ubuntu(), "/home/user")));
        assert!(!root.contains(&at(ubuntu(), "/home")));
        assert!(
            root.contains(&at(WorkspaceEnv::Wsl { distro: "ubuntu".into() }, "/home/u/x")),
            "distro names are case-insensitive"
        );
        assert!(!root.contains(&at(WorkspaceEnv::Wsl { distro: "Debian".into() }, "/home/u")));
        assert!(
            !root.contains(&at(WorkspaceEnv::Local, "/home/u")),
            "a WSL root does not cover the identical local path"
        );
        assert!(!at(WorkspaceEnv::Local, "/home/u").contains(&root));
        assert!(at(WorkspaceEnv::Local, "/").contains(&at(WorkspaceEnv::Local, "/etc")));
        assert!(at(WorkspaceEnv::Local, "C:/").contains(&at(WorkspaceEnv::Local, "C:/Users")));

        let roots: HashSet<Location> = [root.clone()].into();
        assert!(covered(&at(ubuntu(), "/home/u/x"), &roots, &HashMap::new(), 0));
        assert!(!covered(&at(WorkspaceEnv::Local, "/home/u/x"), &roots, &HashMap::new(), 0));
    }

    #[test]
    fn drvfs_paths_inside_a_distro_are_the_local_drive() {
        let ubuntu = WorkspaceEnv::Wsl {
            distro: "Ubuntu".into(),
        };
        let local = |path: &str| Location {
            env: WorkspaceEnv::Local,
            path: path.into(),
        };
        assert_eq!(location_in_workspace(&ubuntu, "/mnt/c/proj", true), local("C:/proj"));
        assert_eq!(location_in_workspace(&ubuntu, "/mnt/d", true), local("D:/"));
        for not_a_drive in ["/mnt/cd/x", "/mnt/", "/mnt", "/home/u", "/mnt/1/x"] {
            assert_eq!(
                location_in_workspace(&ubuntu, not_a_drive, true).env,
                ubuntu,
                "{not_a_drive}"
            );
        }
        assert_eq!(
            location_in_workspace(&ubuntu, "/mnt/c/proj", false).env,
            ubuntu,
            "there is no drvfs off Windows"
        );
        assert_eq!(
            location_in_workspace(&WorkspaceEnv::Local, "/mnt/c/proj", true),
            local("/mnt/c/proj")
        );
    }

    /// Grants made through the host-path adapters and checks made through the
    /// backend's canonical workspace paths must name the same location, or a
    /// root would stop covering itself while callers move over.
    #[cfg(windows)]
    #[test]
    fn host_and_workspace_spellings_name_the_same_location() {
        use tyller_workspace_core::paths::canonical_wsl_path;
        for host in [
            "//wsl.localhost/Ubuntu/home/u/repo",
            "//wsl$/Ubuntu/home/u",
            "//wsl.localhost/Ubuntu",
            "C:/Users/u/proj",
            "C:/",
        ] {
            let workspace = canonical_wsl_path(host, "Ubuntu").unwrap();
            let env = WorkspaceEnv::Wsl {
                distro: "Ubuntu".into(),
            };
            assert_eq!(
                Location::in_workspace(&env, &workspace),
                location_of_canon(host, true),
                "{host} -> {workspace}"
            );
        }
    }

    #[test]
    fn workspace_paths_are_covered_by_component_within_their_workspace() {
        let reg = WorkspaceRegistry::default();
        let root = tempdir("covers-root");
        reg.authorize(&root).unwrap();
        let ws = backend_for(&WorkspaceEnv::Local);
        let canonical = reg.canonicalize_in(&*ws, &root.to_string_lossy()).unwrap();
        assert!(reg.covers(&WorkspaceEnv::Local, &canonical));
        assert!(reg.covers(&WorkspaceEnv::Local, &format!("{canonical}/src/a.rs")));
        assert!(!reg.covers(&WorkspaceEnv::Local, &format!("{canonical}-sibling")));
        assert!(within(&WorkspaceEnv::Local, &format!("{canonical}/a"), &canonical));
        assert!(!within(&WorkspaceEnv::Local, &canonical, &format!("{canonical}/a")));
    }

    #[test]
    fn derived_root_is_authorized_while_its_parent_is_and_after_revoke_is_not() {
        let reg = WorkspaceRegistry::default();
        let parent = tempdir("derived-parent");
        let child = tempdir("derived-child");
        reg.authorize(&parent).unwrap();
        assert!(!reg.is_authorized(&child));

        reg.authorize_derived(&child, &parent).unwrap();
        assert!(reg.is_authorized(&child));
        assert!(reg.is_authorized(&child.join("nested/file.txt")));
        assert!(!reg.is_authorized(child.parent().unwrap()));

        assert!(reg.revoke_derived(&child));
        assert!(!reg.is_authorized(&child));
        assert!(!reg.revoke_derived(&child), "second revoke is a no-op");
    }

    #[test]
    fn locations_compare_equal_across_windows_spellings_only_on_windows() {
        let verbatim = normalize_location(r"\\?\C:\Users\Runner\Temp\wt", true);
        for spelling in [
            "C:/Users/Runner/Temp/wt",
            r"C:\Users\Runner\Temp\wt",
            r"c:\users\runner\temp\WT",
            "C:/Users/Runner/Temp/wt/",
        ] {
            assert_eq!(normalize_location(spelling, true), verbatim, "{spelling}");
        }
        assert_eq!(
            normalize_location(r"\\?\UNC\server\share\wt", true),
            normalize_location("//server/share/wt", true)
        );
        assert_ne!(
            normalize_location(r"C:\Users\a", true),
            normalize_location(r"C:\Users\b", true)
        );
        // Elsewhere a backslash is a name character and case matters.
        assert_ne!(
            normalize_location(r"/tmp/a\b", false),
            normalize_location("/tmp/a/b", false)
        );
        assert_ne!(
            normalize_location("/tmp/Wt", false),
            normalize_location("/tmp/wt", false)
        );
        assert_eq!(
            normalize_location("/tmp/wt/", false),
            normalize_location("/tmp/wt", false)
        );
    }

    #[test]
    fn a_grant_on_a_deleted_directory_is_revoked_whatever_the_spelling() {
        let reg = WorkspaceRegistry::default();
        let parent = tempdir("revoke-parent");
        reg.authorize(&parent).unwrap();
        // Deliberately not canonical (on macOS /var/folders is /private/var/...).
        let spelled = env::temp_dir().join(format!(
            "tyller-revoke-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        fs::create_dir_all(&spelled).unwrap();
        let canonical = fs::canonicalize(&spelled).unwrap();
        reg.authorize_derived(&spelled, &parent).unwrap();
        assert!(reg.is_authorized(&canonical));

        fs::remove_dir_all(&spelled).unwrap();
        assert!(
            reg.revoke_derived(&spelled),
            "the grant is found although the directory is gone"
        );
        assert!(!reg.is_authorized(&canonical));
        assert!(reg.derived.lock().unwrap().is_empty());
        assert!(!reg.revoke_derived(&spelled), "nothing is left to revoke");
    }

    #[test]
    fn revoking_one_grant_leaves_the_others() {
        let reg = WorkspaceRegistry::default();
        let parent = tempdir("revoke-keep-parent");
        let a = tempdir("revoke-keep-a");
        let b = tempdir("revoke-keep-b");
        reg.authorize(&parent).unwrap();
        reg.authorize_derived(&a, &parent).unwrap();
        reg.authorize_derived(&b, &parent).unwrap();
        assert!(reg.revoke_derived(&a));
        assert!(!reg.is_authorized(&a));
        assert!(reg.is_authorized(&b));
    }

    #[test]
    fn a_child_that_is_already_authorized_keeps_its_grant() {
        let reg = WorkspaceRegistry::default();
        let main = tempdir("keep-main");
        let task = tempdir("keep-task");
        reg.authorize(&main).unwrap();
        reg.authorize_derived(&task, &main).unwrap();

        // Listing the worktrees from inside the task itself derives the task
        // from the task; that must not replace `task -> main`.
        reg.authorize_derived(&task, &task).unwrap();
        assert!(reg.is_authorized(&task), "the grant still reaches a root");
        assert_eq!(reg.derived.lock().unwrap().get(&loc(&task)), Some(&loc(&main)));
        assert!(reg.revoke_derived(&task));
        assert!(!reg.is_authorized(&task));

        // Neither does a second grant through another authorized parent.
        let other = tempdir("keep-other");
        reg.authorize(&other).unwrap();
        reg.authorize_derived(&task, &main).unwrap();
        reg.authorize_derived(&task, &other).unwrap();
        assert_eq!(reg.derived.lock().unwrap().get(&loc(&task)), Some(&loc(&main)));
    }

    #[test]
    fn a_child_inside_a_root_needs_no_grant_of_its_own() {
        let reg = WorkspaceRegistry::default();
        let main = tempdir("inside-main");
        reg.authorize(&main).unwrap();
        let nested = main.join("worktrees/task");
        fs::create_dir_all(&nested).unwrap();
        let nested = fs::canonicalize(&nested).unwrap();
        reg.authorize_derived(&nested, &main).unwrap();
        assert!(reg.is_authorized(&nested));
        assert!(reg.derived.lock().unwrap().is_empty());
    }

    #[test]
    fn concurrent_authorizations_never_leave_a_self_parented_grant() {
        let reg = std::sync::Arc::new(WorkspaceRegistry::default());
        let main = tempdir("race-main");
        reg.authorize(&main).unwrap();
        let tasks: Vec<PathBuf> = (0..8).map(|i| tempdir(&format!("race-task-{i}"))).collect();
        let threads: Vec<_> = tasks
            .iter()
            .map(|task| {
                let (reg, task, main) = (reg.clone(), task.clone(), main.clone());
                std::thread::spawn(move || {
                    for _ in 0..50 {
                        reg.authorize_derived(&task, &main).unwrap();
                        reg.authorize_derived(&task, &task).unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        for task in &tasks {
            assert!(reg.is_authorized(task), "{task:?}");
            assert_eq!(reg.derived.lock().unwrap().get(&loc(task)), Some(&loc(&main)));
        }
    }

    #[test]
    fn derived_root_requires_an_authorized_parent() {
        let reg = WorkspaceRegistry::default();
        let parent = tempdir("derived-orphan-parent");
        let child = tempdir("derived-orphan-child");
        let err = reg.authorize_derived(&child, &parent).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(!reg.is_authorized(&child));
    }

    #[test]
    fn derived_roots_chain_but_a_dangling_chain_grants_nothing() {
        let reg = WorkspaceRegistry::default();
        let root = tempdir("derived-chain-root");
        let mid = tempdir("derived-chain-mid");
        let leaf = tempdir("derived-chain-leaf");
        reg.authorize(&root).unwrap();
        reg.authorize_derived(&mid, &root).unwrap();
        reg.authorize_derived(&leaf, &mid).unwrap();
        assert!(reg.is_authorized(&leaf));

        reg.revoke_derived(&mid);
        assert!(
            !reg.is_authorized(&leaf),
            "a leaf whose parent lost its grant is no longer covered"
        );
    }

    #[test]
    fn derived_cycles_terminate() {
        let reg = WorkspaceRegistry::default();
        let root = tempdir("derived-cycle-root");
        let a = tempdir("derived-cycle-a");
        let b = tempdir("derived-cycle-b");
        reg.authorize(&root).unwrap();
        reg.authorize_derived(&a, &root).unwrap();
        reg.authorize_derived(&b, &a).unwrap();
        reg.derived.lock().unwrap().insert(loc(&a), loc(&b));
        assert!(!reg.is_authorized(&a));
        assert!(!reg.is_authorized(&b));
    }

    #[test]
    fn authorize_spawn_cwd_accepts_none() {
        let reg = WorkspaceRegistry::default();
        assert!(authorize_spawn_cwd(&reg, None, &WorkspaceEnv::Local)
            .unwrap()
            .is_none());
    }

    #[test]
    fn authorize_spawn_cwd_accepts_empty_string() {
        let reg = WorkspaceRegistry::default();
        assert!(authorize_spawn_cwd(&reg, Some("   "), &WorkspaceEnv::Local)
            .unwrap()
            .is_none());
    }

    #[test]
    fn authorize_spawn_cwd_accepts_authorized_path() {
        let dir = tempdir("ok");
        let reg = WorkspaceRegistry::default();
        reg.authorize(&dir).expect("authorize root");
        let s = dir.to_string_lossy().into_owned();
        let resolved = authorize_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect("authorized")
            .expect("returned canonical");
        assert_eq!(resolved, dir);
    }

    #[test]
    fn authorize_spawn_cwd_accepts_subdir_of_authorized_root() {
        let root = tempdir("subroot");
        let sub = root.join("inside");
        fs::create_dir_all(&sub).expect("subdir");
        let canonical_sub = fs::canonicalize(&sub).expect("canon sub");
        let reg = WorkspaceRegistry::default();
        reg.authorize(&root).expect("authorize root");
        let s = canonical_sub.to_string_lossy().into_owned();
        let resolved = authorize_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect("subdir authorized")
            .expect("returned canonical");
        assert_eq!(resolved, canonical_sub);
    }

    #[test]
    fn authorize_spawn_cwd_rejects_unauthorized_path() {
        let allowed = tempdir("allowed");
        let foreign = tempdir("foreign");
        let reg = WorkspaceRegistry::default();
        reg.authorize(&allowed).expect("authorize root");
        let s = foreign.to_string_lossy().into_owned();
        let err = authorize_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect_err("should reject unauthorized cwd");
        assert!(err.contains("outside"), "got: {err}");
    }

    #[test]
    fn authorize_spawn_cwd_rejects_missing_path() {
        let mut missing = env::temp_dir();
        missing.push(format!(
            "tyller-missing-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let reg = WorkspaceRegistry::default();
        let s = missing.to_string_lossy().into_owned();
        let err = authorize_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect_err("should reject missing path");
        assert!(err.contains("cwd not accessible"), "got: {err}");
    }

    #[test]
    fn authorize_user_spawn_cwd_registers_unauthorized_path() {
        let dir = tempdir("userspawn");
        let reg = WorkspaceRegistry::default();
        let s = dir.to_string_lossy().into_owned();
        assert!(!reg.is_authorized(&dir));
        let resolved = authorize_user_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect("user spawn allowed anywhere")
            .expect("returned canonical");
        assert_eq!(resolved, dir);
        assert!(reg.is_authorized(&dir));
    }

    #[test]
    fn authorize_user_spawn_cwd_rejects_missing_path() {
        let mut missing = env::temp_dir();
        missing.push(format!("tyller-user-missing-{}", std::process::id()));
        let reg = WorkspaceRegistry::default();
        let s = missing.to_string_lossy().into_owned();
        let err = authorize_user_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect_err("missing path must fail");
        assert!(err.contains("cwd not accessible"), "got: {err}");
    }

    #[test]
    fn user_spawn_cwd_or_home_keeps_accessible_dir() {
        let dir = tempdir("orhome-ok");
        let reg = WorkspaceRegistry::default();
        let s = dir.to_string_lossy().into_owned();
        assert_eq!(
            user_spawn_cwd_or_home(&reg, Some(&s), &WorkspaceEnv::Local),
            Some(s)
        );
        assert!(reg.is_authorized(&dir));
    }

    #[test]
    fn user_spawn_cwd_or_home_falls_back_when_inaccessible() {
        let mut missing = env::temp_dir();
        missing.push(format!("tyller-orhome-missing-{}", std::process::id()));
        let reg = WorkspaceRegistry::default();
        let s = missing.to_string_lossy().into_owned();
        assert_eq!(
            user_spawn_cwd_or_home(&reg, Some(&s), &WorkspaceEnv::Local),
            None
        );
    }

    #[test]
    fn user_spawn_cwd_or_home_passes_through_empty() {
        let reg = WorkspaceRegistry::default();
        assert_eq!(
            user_spawn_cwd_or_home(&reg, None, &WorkspaceEnv::Local),
            None
        );
        assert_eq!(
            user_spawn_cwd_or_home(&reg, Some("  "), &WorkspaceEnv::Local),
            None
        );
    }

    #[test]
    fn authorize_spawn_cwd_blocks_symlink_escape() {
        let allowed = tempdir("symroot");
        let outside = tempdir("symtarget");
        let link = allowed.join("escape");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).expect("symlink");
        #[cfg(windows)]
        std::os::windows::fs::symlink_dir(&outside, &link).expect("symlink");
        let reg = WorkspaceRegistry::default();
        reg.authorize(&allowed).expect("authorize root");
        let s = link.to_string_lossy().into_owned();
        let err = authorize_spawn_cwd(&reg, Some(&s), &WorkspaceEnv::Local)
            .expect_err("symlink-escape must be rejected");
        assert!(err.contains("outside"), "got: {err}");
    }

    #[test]
    fn resolve_launch_cwd_prefers_cli_dir_over_env() {
        let cli = tempdir("cli");
        let env = tempdir("env");
        let s = cli.to_string_lossy().into_owned();
        let resolved = resolve_launch_cwd(Some(&s), Some(env.clone()));
        assert_eq!(resolved.as_deref(), Some(cli.as_path()));
    }

    #[test]
    fn resolve_launch_cwd_falls_back_to_env_when_cli_missing() {
        let env = tempdir("envonly");
        assert_eq!(resolve_launch_cwd(None, Some(env.clone())), Some(env));
    }

    #[test]
    fn resolve_launch_cwd_ignores_nonexistent_cli_dir() {
        let env = tempdir("envfb");
        let resolved = resolve_launch_cwd(Some("/no/such/tyller/dir"), Some(env.clone()));
        assert_eq!(resolved, Some(env));
    }
