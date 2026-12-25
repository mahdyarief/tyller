    use super::repo_allowed_by_granted_roots;
    use std::path::PathBuf;

    #[test]
    fn repo_allowed_requires_non_empty_roots_and_confinement() {
        let root = std::env::temp_dir().join("scm-root-test");
        std::fs::create_dir_all(&root).unwrap();
        let canon = std::fs::canonicalize(&root).unwrap();
        let display = canon.to_string_lossy().to_string();
        let roots = vec![(display.clone(), canon.clone())];

        // inside
        let inside = format!("{}/repo", display);
        assert!(repo_allowed_by_granted_roots(&roots, &inside));

        // outside
        assert!(!repo_allowed_by_granted_roots(&roots, "/definitely/outside"));

        // empty list means deny (fail closed)
        let empty: Vec<(String, PathBuf)> = vec![];
        assert!(!repo_allowed_by_granted_roots(&empty, &inside));

        let _ = std::fs::remove_dir_all(&root);
    }
